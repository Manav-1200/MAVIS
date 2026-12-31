// mavis_core/src/memory/working.rs
// Working memory: transient, fast-access context for the current session.

#![allow(dead_code)]

use crate::context_snapshot::{CalendarEvent, ProjectInfo, WindowInfo};
use crate::models::event::Event;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

const MAX_EVENTS: usize = 50;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct WorkingMemory {
    pub events: VecDeque<Event>,
    pub current_intent: Option<String>,
    pub active_plan: Option<serde_json::Value>,
    pub ui_state: Option<String>,
    pub active_window: Option<WindowInfo>,
    #[serde(default)]
    pub open_windows: Vec<WindowInfo>,
    #[serde(default)]
    pub active_workspace: Option<u64>,
    #[serde(default)]
    pub project: Option<ProjectInfo>,
    #[serde(default)]
    pub next_event: Option<CalendarEvent>,
    pub context_timestamp: Option<u64>,
    pub user_name: Option<String>,
    /// Set when the name was learned by the current rules. A stored name
    /// without it isn't trusted and is dropped on load; the user says it
    /// once more.
    #[serde(default)]
    pub user_name_verified: bool,
    /// Lines of this session's conversation that have left the event ring
    /// and are waiting to be folded into `summary`.
    #[serde(default)]
    pub earlier: VecDeque<String>,
    /// This session's conversation beyond the recent turns, summarised by
    /// the model so it is carried on rather than dropped.
    #[serde(default)]
    pub summary: String,
    /// What the last conversation was about, kept when a new one starts.
    #[serde(default)]
    pub last_time: Option<LastTime>,
}

/// The last conversation in a few words, and when it ended.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct LastTime {
    pub about: String,
    pub at: chrono::DateTime<chrono::Utc>,
}

/// How much of the last conversation is kept: its summary, or the user's
/// last few lines.
const LAST_LINES: usize = 4;
const LAST_BYTES: usize = 400;

/// Earlier lines kept until summarised, and how long each may be.
const EARLIER_KEPT: usize = 40;
const EARLIER_BYTES: usize = 200;

/// A name is one word of letters (apostrophes and hyphens allowed, as in
/// O'Neil or Anne-Marie) under 30 bytes. Whether a word is being given as
/// a name is the model's judgement (`user_name`), not a list of words.
pub fn is_plausible_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() < 30
        && name.chars().next().is_some_and(|c| c.is_alphabetic())
        && name.chars().all(|c| c.is_alphabetic() || c == '\'' || c == '-')
}

impl WorkingMemory {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push_event(&mut self, event: Event) {
        self.events.push_back(event);
        if self.events.len() > MAX_EVENTS {
            if let Some(old) = self.events.pop_front() {
                self.remember_earlier(&old);
            }
        }
    }

    /// Keep a short form of a turn leaving the ring, for the summary.
    fn remember_earlier(&mut self, event: &Event) {
        use crate::models::event::EventType;
        // "One moment" isn't part of the conversation.
        if event.payload["aside"] == true {
            return;
        }
        let (who, text) = match event.event_type {
            EventType::UserIntent => ("User", event.payload.get("text").and_then(|t| t.as_str()).unwrap_or_default().to_string()),
            EventType::PlanReady => ("MAVIS", event.payload.get("plan").map(crate::planner::plan_says).unwrap_or_default()),
            _ => return,
        };
        let text = crate::util::truncate_bytes(text.trim(), EARLIER_BYTES);
        if text.is_empty() {
            return;
        }
        let line = format!("{}: {}", who, text);
        if self.earlier.back() == Some(&line) {
            return;
        }
        self.earlier.push_back(line);
        if self.earlier.len() > EARLIER_KEPT {
            self.earlier.pop_front();
        }
    }

    pub fn set_intent(&mut self, intent: String) {
        self.current_intent = Some(intent);
    }

    pub fn clear_intent(&mut self) {
        self.current_intent = None;
    }

    /// Stores the name only if it could plausibly be one — see
    /// `is_plausible_name`. Returns whether it was stored.
    pub fn set_user_name(&mut self, name: String) -> bool {
        if !is_plausible_name(&name) {
            return false;
        }
        self.user_name = Some(name);
        self.user_name_verified = true;
        true
    }

    /// Begin a fresh conversation, keeping what MAVIS knows about the user.
    ///
    /// The event ring isn't restored from disk: a restored ring starts a
    /// new run mid-conversation, answering the first question as if it
    /// followed the last one from before.
    /// Facts survive a restart — the name here, recall and the entity
    /// graph in their own stores — but the thread of talk does not.
    pub fn start_new_session(&mut self) -> usize {
        let dropped = self.events.len();
        if let Some(last) = self.what_this_was_about() {
            self.last_time = Some(last);
        }
        self.events.clear();
        self.earlier.clear();
        self.summary.clear();
        self.current_intent = None;
        self.active_plan = None;
        self.ui_state = None;
        // The screen as it was is not the screen now: restored, it would
        // tell the model about windows nothing is tracking.
        self.active_window = None;
        self.open_windows.clear();
        self.active_workspace = None;
        self.project = None;
        self.next_event = None;
        self.context_timestamp = None;
        dropped
    }

    /// This conversation in a few words: its summary, else what the user
    /// said last. None when nothing was said, so a quiet run keeps the one
    /// before.
    fn what_this_was_about(&self) -> Option<LastTime> {
        use crate::models::event::EventType;
        let said: Vec<&Event> = self
            .events
            .iter()
            .filter(|e| e.event_type == EventType::UserIntent && e.payload["aside"] != true)
            .collect();
        let at = said.last()?.timestamp;
        let about = if self.summary.trim().is_empty() {
            let lines: Vec<&str> = said[said.len().saturating_sub(LAST_LINES)..]
                .iter()
                .filter_map(|e| e.payload.get("text").and_then(|t| t.as_str()))
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .collect();
            format!("They said: {}", lines.join(" / "))
        } else {
            self.summary.trim().to_string()
        };
        Some(LastTime { about: crate::util::truncate_bytes(&about, LAST_BYTES).to_string(), at })
    }

    /// Drop a restored name that wasn't learned by the current rules.
    /// A bad name is persisted in working_memory.json, so without this it
    /// would come back on every run.
    pub fn sanitize(&mut self) -> Option<String> {
        if self.user_name.is_some() && !self.user_name_verified {
            return self.user_name.take();
        }
        None
    }

    pub fn set_active_plan(&mut self, plan: serde_json::Value) {
        self.active_plan = Some(plan);
    }

    pub fn clear_active_plan(&mut self) {
        self.active_plan = None;
    }

    pub fn recent_events(&self, n: usize) -> Vec<&Event> {
        let skip = self.events.len().saturating_sub(n);
        self.events.iter().skip(skip).collect()
    }

    pub fn recent_context(&self, n: usize) -> Vec<Event> {
        let skip = self.events.len().saturating_sub(n);
        self.events.iter().skip(skip).cloned().collect()
    }

    pub fn is_busy(&self) -> bool {
        self.active_plan.is_some()
    }

    // -----------------------------------------------------------------
    // Phase 5 — session state recovery
    // -----------------------------------------------------------------
    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }

    pub fn from_json(json: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(json)
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    /// A new run keeps the name, not the last run's screen.
    #[test]
    fn a_new_session_forgets_the_old_screen() {
        let mut wm = WorkingMemory::new();
        wm.set_user_name("Sam".into());
        wm.active_workspace = Some(2);
        wm.open_windows.push(WindowInfo {
            app_name: "alpha".into(),
            window_title: String::new(),
            pid: None,
            workspace_id: Some(2),
            is_focused: true,
            id: Some(1),
        });
        wm.start_new_session();
        assert_eq!(wm.user_name.as_deref(), Some("Sam"));
        assert!(wm.active_workspace.is_none() && wm.open_windows.is_empty() && wm.active_window.is_none());
    }

    /// The thread of talk is set aside, but what it was about is kept,
    /// and a run where nothing was said doesn't lose it.
    #[test]
    fn a_new_session_keeps_what_the_last_was_about() {
        use crate::models::event::EventType;
        let said = |text: &str| Event {
            id: uuid::Uuid::new_v4(),
            timestamp: chrono::Utc::now(),
            source: "stt".into(),
            event_type: EventType::UserIntent,
            payload: serde_json::json!({ "text": text }),
        };
        let mut wm = WorkingMemory::new();
        wm.push_event(said("open alpha"));
        wm.push_event(said("why won't beta build"));
        wm.start_new_session();
        let last = wm.last_time.clone().expect("kept");
        assert_eq!(last.about, "They said: open alpha / why won't beta build");
        assert!(wm.events.is_empty());

        wm.start_new_session();
        assert_eq!(wm.last_time.as_ref().map(|l| l.about.as_str()), Some(last.about.as_str()));

        wm.summary = "They were fixing beta's build.".into();
        wm.push_event(said("thanks"));
        wm.start_new_session();
        assert_eq!(wm.last_time.unwrap().about, "They were fixing beta's build.");
    }
}