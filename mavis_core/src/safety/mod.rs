// mavis_core/src/safety/mod.rs
// Permission gate: sits between the planner and the executor.
//
// The planner publishes PlanReady; this subscribes, scores the plan, records
// it, and republishes as PlanApproved — which is what the executor now
// listens for. Nothing reaches the executor without passing through here.

pub mod audit;
pub mod files;
pub mod risk;
pub mod rollback;
pub mod seal;

use crate::event_bus::EventBus;
use crate::models::event::{Event, EventType};
use audit::AuditLog;
use log::{info, warn};
use risk::{assess_plan, Verdict};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

/// An action held back, waiting for the user to say yes.
struct Pending {
    plan: serde_json::Value,
    detail: String,
    score: u8,
    /// Root or not undoable: a tap on the orb isn't enough, it has to be said.
    requires_explicit: bool,
    asked_at: Instant,
    /// What was asked, e.g. "close Webby".
    what: String,
    /// MAVIS has finished saying the question.
    spoken: bool,
    /// Shown in the bubble: only a click there is the yes.
    needs_click: bool,
    /// The bubble's yes button, to name it.
    yes: String,
}

/// How long a held action stays answerable, from when the question was
/// said. Shorter ran out while people were still thinking it over; much
/// longer and a "yes" may answer something else.
pub const CONFIRMATION_WINDOW: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 45 });

/// How long an answer heard in time may take to be worked out. A "yes"
/// said within the window once lapsed while the model was still on it.
pub const ANSWER_GRACE: Duration = Duration::from_secs(if cfg!(test) { 4 } else { 60 });

/// Whether a question is open, shared with the planner. The utterance
/// that answers "Shall I?" belongs to the gate; without this the planner
/// answered it too, as if "yes" were a question.
#[derive(Default)]
pub struct Awaiting {
    asked_at: Option<Instant>,
    /// The question as MAVIS asked it, for the model to see.
    question: Option<String>,
    /// When something was said while it was open, until that's dealt with.
    heard_at: Option<Instant>,
    /// The last question that lapsed unanswered, and when.
    lapsed: Option<(Instant, String)>,
}

/// How long a lapsed question is remembered, so a late "yes" is told it
/// timed out instead of being taken for something else.
pub const LAPSED_FOR: Duration = Duration::from_secs(120);

pub type SharedAwaiting = Arc<std::sync::Mutex<Awaiting>>;

impl Awaiting {
    /// A question is open and still answerable.
    pub fn is_open(&self) -> bool {
        self.deadline().is_some_and(|lapses| Instant::now() <= lapses)
    }

    /// When the question lapses: the window, or longer while an answer
    /// heard in time is being worked out.
    fn deadline(&self) -> Option<Instant> {
        let asked = self.asked_at? + CONFIRMATION_WINDOW;
        Some(self.heard_at.map_or(asked, |heard| asked.max(heard + ANSWER_GRACE)))
    }

    /// Something was said while the question is open: it may be the answer.
    pub fn heard(&mut self) {
        if self.is_open() {
            self.heard_at = Some(Instant::now());
        }
    }

    /// What was heard turned out not to be the answer.
    pub fn settled(&mut self) {
        self.heard_at = None;
    }

    /// A question that lapsed unanswered a moment ago, if none is open.
    pub fn lapsed(&self) -> Option<String> {
        match &self.lapsed {
            Some((at, question)) if !self.is_open() && at.elapsed() < LAPSED_FOR => Some(question.clone()),
            _ => None,
        }
    }

    /// The open question, while it can still be answered.
    pub fn question(&self) -> Option<String> {
        if self.is_open() { self.question.clone() } else { None }
    }
}


/// Whether bubblewrap can sandbox commands here, network cut included.
/// Checked once.
pub fn sandbox_available() -> bool {
    static READY: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *READY.get_or_init(|| {
        std::process::Command::new("bwrap")
            .args(["--ro-bind", "/", "/", "--dev-bind", "/dev", "/dev", "--unshare-net", "true"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    })
}

/// Without the sandbox, the safety check is the only guard: a command that
/// changes anything is asked with at least a code-worded question, never
/// taken as yes from the same request said again.
fn unsandboxed(assessment: risk::Assessment, plan: &serde_json::Value) -> risk::Assessment {
    let changes = risk::actions(plan).iter().any(|a| a["type"] == "shell" && !risk::reads_only(a["command"].as_str().unwrap_or_default()));
    match assessment.verdict {
        risk::Verdict::Allow | risk::Verdict::Confirm if changes && assessment.score < 6 => risk::Assessment {
            score: assessment.score.max(6),
            verdict: risk::Verdict::Confirm,
            reason: format!("{}. Commands can't be sandboxed here (bubblewrap isn't installed), so it's asked", assessment.reason),
            what: assessment.what,
        },
        _ => assessment,
    }
}

pub struct PermissionGate {
    bus: Arc<EventBus>,
    audit: Arc<Mutex<AuditLog>>,
    pending: Option<Pending>,
    awaiting: SharedAwaiting,
    /// Whether the bubble beside the orb can show a question.
    bubble: Arc<AtomicBool>,
    /// What's been approved, for the executor to check before running.
    seals: Arc<seal::Seals>,
    /// Commands can't be sandboxed here (no bubblewrap): every command that
    /// changes anything is asked.
    unsandboxed: bool,
}

impl PermissionGate {
    pub fn new(bus: Arc<EventBus>, audit: Arc<Mutex<AuditLog>>, awaiting: SharedAwaiting) -> Self {
        Self { bus, audit, pending: None, awaiting, bubble: Arc::default(), seals: Arc::default(), unsandboxed: false }
    }

    /// Whether commands run in the sandbox here; without it, changes are asked.
    pub fn with_sandbox(mut self, sandboxed: bool) -> Self {
        self.unsandboxed = !sandboxed;
        self
    }

    /// Approvals are sealed here and checked by the executor holding the same.
    pub fn with_seals(mut self, seals: Arc<seal::Seals>) -> Self {
        self.seals = seals;
        self
    }

    /// Risky questions go to the bubble while `ready` is set.
    pub fn with_bubble(mut self, ready: Arc<AtomicBool>) -> Self {
        self.bubble = ready;
        self
    }

    pub async fn run(&mut self) {
        let mut rx = self.bus.subscribe();
        info!("PermissionGate: listening for plans");
        if self.unsandboxed {
            warn!("PermissionGate: no sandbox here, so every command that changes something is asked");
        }
        loop {
            // A held action lapses on time, not whenever the user next speaks.
            let lapse = match self.pending {
                Some(_) => self.awaiting.lock().unwrap_or_else(|p| p.into_inner()).deadline(),
                None => None,
            };
            let event = match lapse {
                Some(deadline) => {
                    match tokio::time::timeout_at(tokio::time::Instant::from_std(deadline), rx.recv()).await {
                        Ok(event) => event,
                        Err(_) => {
                            self.expire().await;
                            continue;
                        }
                    }
                }
                None => rx.recv().await,
            };
            match event {
                Ok(event) => match event.event_type {
                    EventType::PlanReady => self.review(event).await,
                    // The answer, as the model understood what was said.
                    EventType::Confirmation => {
                        let approved = event.payload.get("approved").and_then(|v| v.as_bool()).unwrap_or(false);
                        // "Stop" lets the question go without a word about it.
                        if event.payload["quiet"] == true && !approved {
                            self.dropped().await
                        } else {
                            // A click carries the question it was on.
                            let click = (event.payload["via"] == "bubble").then(|| event.payload["question"].as_str().unwrap_or_default().to_string());
                            self.answer(approved, click.as_deref()).await
                        }
                    }
                    EventType::OrbTap => self.tapped(&event).await,
                    // The voice finished: the question has been heard.
                    EventType::UiStateChange if event.source == "executor" && event.payload["state"] == "celebrating" => {
                        self.question_said()
                    }
                    _ => {}
                },
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                    warn!("PermissionGate lagged by {} events", n);
                }
            }
        }
        info!("PermissionGate: shutting down");
    }

    async fn review(&mut self, event: Event) {
        let plan = match event.payload.get("plan") {
            Some(p) => p.clone(),
            None => return,
        };

        let mut assessment = assess_plan(&plan);
        if self.unsandboxed {
            assessment = unsandboxed(assessment, &plan);
        }
        let detail = summarise(&plan);
        let said = event.payload["said"].as_str().unwrap_or_default().to_string();
        let action_type = risk::actions(&plan)
            .first()
            .and_then(|a| a.get("type"))
            .and_then(|t| t.as_str())
            .unwrap_or("unknown")
            .to_string();

        // Asked for again while MAVIS waits for the answer: that's the yes
        // (taken as a new request, it asked the same question in a loop).
        // Only for the plainest things, score 4 or less: a repeated request
        // never stands in for a yes to anything risky.
        if matches!(assessment.verdict, Verdict::Confirm) && assessment.score <= 4 {
            let open = self.awaiting.lock().unwrap_or_else(|p| p.into_inner()).is_open();
            let again = self.pending.as_ref().is_some_and(|p| p.what == assessment.what && !p.requires_explicit);
            if open && again {
                info!("PermissionGate: the same action asked for again — taken as yes");
                self.answered(true).await;
                return;
            }
        }

        // The audit log is the record of what actually happened, so these
        // strings have to say what actually happened. "held_for_confirmation"
        // is followed by a second entry from `record()` — "confirmed",
        // "declined", "expired" or "superseded" — which closes the story
        // for that action.
        let outcome = match &assessment.verdict {
            Verdict::Allow => "allowed",
            Verdict::Confirm => "held_for_confirmation",
            Verdict::Deny(_) => "denied",
        };

        {
            let log = self.audit.lock().await;
            if let Err(e) = log.record(
                &action_type,
                &detail,
                assessment.score,
                outcome,
                &assessment.reason,
            ) {
                warn!("PermissionGate: failed to write audit entry: {}", e);
            }
        }

        match assessment.verdict {
            // Passed on whole: "aside" ("one moment") was dropped here, so
            // the speech queue took every aside for an answer.
            Verdict::Allow => {
                let mut payload = event.payload.clone();
                payload["seal"] = self.seals.seal(&plan, assessment.score).into();
                payload["plan"] = plan;
                self.bus.publish(Event {
                    id: uuid::Uuid::new_v4(),
                    timestamp: chrono::Utc::now(),
                    source: "permission_gate".to_string(),
                    event_type: EventType::PlanApproved,
                    payload,
                });
            }
            Verdict::Confirm => {
                // Only one question can be open: a "yes" has to mean the
                // thing MAVIS asked last. The older one is closed on record.
                if let Some(old) = self.pending.take() {
                    self.record(&old, "superseded", "a newer action asked for confirmation").await;
                }
                let requires_explicit = assessment.score >= 8;
                info!(
                    "PermissionGate: holding action (risk {}, {})",
                    assessment.score, assessment.reason
                );
                // What would run, not only why it needs asking. "Runs a
                // shell command" says nothing: it was said as "it might do
                // something", so then only what runs is named.
                let question = if assessment.reason == "runs a shell command" {
                    format!("whether you should {}", assessment.what)
                } else {
                    format!("whether you should {}, since it {}", assessment.what, assessment.reason)
                };
                let asked_at = Instant::now();
                let ask = ask_for(&assessment, &plan, &said);
                let needs_click = assessment.score >= 6 && self.bubble.load(Ordering::Relaxed);
                self.pending = Some(Pending {
                    plan,
                    detail,
                    score: assessment.score,
                    requires_explicit,
                    asked_at,
                    what: assessment.what.clone(),
                    spoken: false,
                    needs_click,
                    yes: ask.yes.clone(),
                });
                self.set_awaiting(Some(asked_at), Some(&question));
                self.show("asking");
                let fact = format!(
                    "Ask the user {}. Say in plain words what it will do. It hasn't run, so don't say it has.",
                    question
                );
                // Anything that overwrites, deletes, needs root or ends the
                // session is asked in code's words, naming exactly what would
                // run: the model asked "wipe the old backup?" about a command
                // that would have wiped the drive.
                // With the bubble up, what would go is shown there, and the
                // yes is a click: an unclear voice once got a yes to a
                // description that wasn't what the command did.
                let said_back = self.pending.as_ref().and_then(|p| plan_text(&p.plan));
                if let Some(text) = said_back {
                    // The plan for a job, said back word for word.
                    let text = format!("{}.", text.trim_end_matches(['.', ' ']));
                    let say = format!("Here's what I'll do: {} Shall I go ahead?", text);
                    let ready = self.bubble.load(Ordering::Relaxed);
                    self.tell_exact(fact, say, text, ready.then(|| ask.to_json()));
                } else if assessment.score >= 6 || runs_a_command(&self.pending.as_ref().map(|p| p.plan.clone()).unwrap_or_default()) {
                    // Every command is asked about in code's words, shown
                    // whole: a model's description of one hid what it did.
                    // Below 6 a spoken yes still does, the bubble only shows it.
                    let plan = self.pending.as_ref().map(|p| p.plan.clone()).unwrap_or_default();
                    let show = commands_in(&plan).unwrap_or_else(|| self.pending.as_ref().map(|p| p.detail.clone()).unwrap_or_default());
                    let mut say = exact_question(&assessment);
                    if needs_click {
                        say = format!("{} It's all in the bubble: click {} if it's right.", say, ask.yes);
                    }
                    let shown = needs_click || self.bubble.load(Ordering::Relaxed);
                    self.tell_exact(fact, say, show, shown.then(|| ask.to_json()));
                } else {
                    self.tell(fact);
                }
            }
            Verdict::Deny(why) => {
                warn!("PermissionGate: denied — {}", why);
                self.tell(format!("You won't do that, and nothing ran: {}.", why));
            }
        }
    }

    /// Nobody answered in time.
    async fn expire(&mut self) {
        // An answer heard in time is still being worked out.
        if self.awaiting.lock().unwrap_or_else(|p| p.into_inner()).is_open() {
            return;
        }
        if let Some(pending) = self.pending.take() {
            info!("PermissionGate: confirmation window expired, discarding");
            self.record(&pending, "expired", "no answer in time").await;
            let question = self.awaiting.lock().unwrap_or_else(|p| p.into_inner()).question.take();
            self.set_awaiting(None, None);
            if let Some(question) = question {
                self.awaiting.lock().unwrap_or_else(|p| p.into_inner()).lapsed = Some((Instant::now(), question));
            }
            self.show("answered");
        }
    }

    /// The user answered the open question; the model judged yes or no.
    async fn answered(&mut self, approved: bool) {
        self.answer(approved, None).await
    }

    /// One yes is enough, even for root: the owner is asked once. A question
    /// in the bubble takes its yes only as a click there; a no counts however
    /// it's given.
    async fn answer(&mut self, approved: bool, click: Option<&str>) {
        if !self.awaiting.lock().unwrap_or_else(|p| p.into_inner()).is_open() {
            self.expire().await;
            return;
        }
        // A click counts only for the question it was on: one on a bubble
        // that a newer question replaced does nothing.
        if let (Some(on), Some(pending)) = (click, self.pending.as_ref()) {
            if on != seal::fingerprint(&pending.plan) {
                info!("PermissionGate: a click on a question that's no longer open — ignored");
                return;
            }
        }
        let clicked = click.is_some();
        if let Some(pending) = self.pending.as_ref().filter(|p| approved && p.needs_click && !clicked) {
            info!("PermissionGate: a spoken yes to a question in the bubble — waiting for the click");
            let say = format!("Have a look in the bubble first, and click {} if it's right. Or say no.", pending.yes);
            self.tell_exact("Nothing ran yet: they have to click in the bubble.".into(), say, String::new(), None);
            return;
        }
        let Some(pending) = self.pending.take() else { return };
        if !approved {
            info!("PermissionGate: not confirmed, discarding held action");
            self.set_awaiting(None, None);
            self.show("answered");
            self.record(&pending, "declined", "user did not confirm").await;
            // What was cancelled is named: "it was cancelled" came out as
            // "I'll keep it open", from an example about closing Firefox.
            self.tell(format!("They said no, so you didn't {}. Nothing ran.", pending.what));
            return;
        }
        info!("PermissionGate: confirmed by user, executing");
        self.set_awaiting(None, None);
        self.show("answered");
        self.record(&pending, "confirmed", "user approved").await;
        // An agreed plan goes back to the job as the go-ahead.
        let plan = match plan_text(&pending.plan) {
            Some(text) => serde_json::json!([{ "type": "tell", "fact": format!("{}{}", crate::planner::AGREED, text) }]),
            None => pending.plan,
        };
        let seal = self.seals.seal(&plan, pending.score);
        self.bus.publish(Event {
            id: uuid::Uuid::new_v4(),
            timestamp: chrono::Utc::now(),
            source: "permission_gate".to_string(),
            event_type: EventType::PlanApproved,
            payload: serde_json::json!({ "plan": plan, "seal": seal }),
        });
    }

    /// The question let go ("stop"): nothing runs, nothing is said.
    async fn dropped(&mut self) {
        if let Some(pending) = self.pending.take() {
            info!("PermissionGate: question dropped by \"stop\"");
            self.set_awaiting(None, None);
            self.show("answered");
            self.record(&pending, "declined", "user said stop").await;
        }
    }

    /// The answer window runs from when the question was heard, not from
    /// when the action was held: worded and said after other speech, 15 of
    /// most of its window was gone before the user could answer.
    fn question_said(&mut self) {
        let Some(pending) = self.pending.as_mut().filter(|p| !p.spoken) else { return };
        pending.spoken = true;
        pending.asked_at = Instant::now();
        let mut awaiting = self.awaiting.lock().unwrap_or_else(|p| p.into_inner());
        if awaiting.asked_at.is_some() {
            awaiting.asked_at = Some(pending.asked_at);
        }
    }

    /// Hold a plan as `review` would. For tests in other modules.
    #[cfg(test)]
    pub async fn ask_for_test(&mut self, plan: serde_json::Value) {
        let event = Event {
            id: uuid::Uuid::new_v4(),
            timestamp: chrono::Utc::now(),
            source: "test".into(),
            event_type: EventType::PlanReady,
            payload: serde_json::json!({ "plan": plan }),
        };
        self.review(event).await;
    }

    #[cfg(test)]
    pub async fn answer_for_test(&mut self, approved: bool) {
        self.answered(approved).await;
    }

    /// A tap on the orb is a yes, except for what can't be undone: a stray
    /// click must not run that.
    async fn tapped(&mut self, _tap: &Event) {
        match &self.pending {
            Some(p) if p.needs_click => {
                let say = format!("Click {} in the bubble, if it's right.", p.yes);
                self.tell_exact("Nothing ran yet: they have to click in the bubble.".into(), say, String::new(), None)
            }
            Some(p) if p.requires_explicit => self.tell("A tap isn't enough for this one. Ask them to answer out loud.".to_string()),
            Some(_) => {
                info!("PermissionGate: answered by a tap on the orb");
                self.answered(true).await;
            }
            None => {}
        }
    }

    async fn record(&self, pending: &Pending, outcome: &str, reason: &str) {
        let log = self.audit.lock().await;
        if let Err(e) = log.record("confirmation", &pending.detail, pending.score, outcome, reason)
        {
            warn!("PermissionGate: failed to write audit entry: {}", e);
        }
    }

    fn set_awaiting(&self, asked_at: Option<Instant>, question: Option<&str>) {
        let mut awaiting = self.awaiting.lock().unwrap_or_else(|p| p.into_inner());
        awaiting.asked_at = asked_at;
        awaiting.question = question.map(String::from);
        awaiting.heard_at = None;
        awaiting.lapsed = None;
    }

    /// Tell the orb a question is open ("asking") or closed ("answered").
    fn show(&self, state: &str) {
        self.bus.publish(Event {
            id: uuid::Uuid::new_v4(),
            timestamp: chrono::Utc::now(),
            source: "permission_gate".to_string(),
            event_type: EventType::UiStateChange,
            payload: serde_json::json!({ "state": state }),
        });
    }

    /// Questions and refusals are told by the model, in its own words.
    /// A question to be said exactly as written (`say`), with what would run
    /// shown in a notification (`show`).
    /// `ask` opens the bubble beside the orb.
    fn tell_exact(&self, fact: String, say: String, show: String, ask: Option<serde_json::Value>) {
        let mut payload = serde_json::json!({ "fact": fact, "say": say, "show": show });
        if let Some(ask) = ask {
            payload["ask"] = ask;
        }
        self.bus.publish(Event {
            id: uuid::Uuid::new_v4(),
            timestamp: chrono::Utc::now(),
            source: "permission_gate".to_string(),
            event_type: EventType::Tell,
            payload,
        });
    }

    fn tell(&self, fact: String) {
        self.bus.publish(Event {
            id: uuid::Uuid::new_v4(),
            timestamp: chrono::Utc::now(),
            source: "permission_gate".to_string(),
            event_type: EventType::Tell,
            payload: serde_json::json!({ "fact": fact }),
        });
    }
}

/// The question for a risky action, word for word: what would run, and why
/// it's asked. Never the model's paraphrase.
pub fn exact_question(a: &risk::Assessment) -> String {
    match a.what.strip_prefix("run ") {
        Some(command) => match ["pkexec ", "sudo "].iter().find_map(|p| command.strip_prefix(p)) {
            Some(command) => format!("Shall I run this as root: {}? It needs your password.", command),
            // "It runs a shell command" says nothing: the command itself does.
            None if a.reason == "runs a shell command" => format!("Shall I run {}?", command),
            None => format!("Shall I run this: {}? It {}.", command, a.reason),
        },
        None => format!("Shall I {}? It {}.", a.what, a.reason),
    }
}

/// The bubble for a risky plan, built from its riskiest step: the files
/// that would go with their sizes, or the command itself.
pub fn ask_for(a: &risk::Assessment, plan: &serde_json::Value, said: &str) -> crate::ui::bubble::Question {
    let step = risk::actions(plan).into_iter().max_by_key(|s| risk::assess(s).score).unwrap_or_default();
    let mut note = a.reason.clone();
    if let Some(first) = note.get_mut(0..1) {
        first.make_ascii_uppercase();
    }
    note.push('.');
    let (title, items, yes, no) = match step["type"].as_str() {
        Some("plan") => {
            note = "Nothing has changed yet.".into();
            let text = step["text"].as_str().unwrap_or_default().to_string();
            ("Here's the plan", vec![(text, String::new())], "Go ahead", "Stop")
        }
        Some("trash") => {
            let home = std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_default();
            let path = step["path"].as_str().unwrap_or_default();
            let items = match files::target(path, &home) {
                Ok(target) => files::listing(&target, &home, 200),
                Err(_) => vec![(path.to_string(), String::new())],
            };
            ("Move to the Trash?", items, "Move to Trash", "Keep")
        }
        Some("shell") => {
            let command = step["command"].as_str().unwrap_or_default();
            let root = ["pkexec ", "sudo "].iter().any(|p| command.starts_with(p));
            let title = match a.reason.as_str() {
                _ if root => "Run this as root?",
                r if r.starts_with("sends data") => "Send this online?",
                r if r.contains("internet") => "Go online for this?",
                _ => "Run this?",
            };
            let yes = if title == "Send this online?" { "Send" } else { "Run" };
            // A command that changes files lists exactly which, with sizes,
            // and says whether it can be undone.
            let mut items = vec![(command.to_string(), String::new())];
            if a.reason == "destructive or irreversible" && !root {
                let home = std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_default();
                match rollback::reach(command, &home) {
                    Some((paths, fits)) if !paths.is_empty() => {
                        items.extend(paths.iter().map(|p| (shown_path(p, &home), files::describe(p))));
                        note = if fits {
                            "It changes or replaces what's listed. It can be undone for five minutes."
                        } else {
                            "It changes or replaces what's listed, too much to keep a copy of: it can't be undone."
                        }
                        .into();
                    }
                    Some(_) => note = "It changes files, but nothing it names exists yet.".into(),
                    None => {
                        note = "It changes files, and which ones can't be told from the command, so it can't be undone.".into()
                    }
                }
            }
            (title, items, yes, "Cancel")
        }
        _ => ("Go ahead?", vec![(a.what.clone(), String::new())], "Go ahead", "Cancel"),
    };
    crate::ui::bubble::Question {
        title: title.into(),
        said: said.to_string(),
        items,
        note,
        yes: yes.into(),
        no: no.into(),
        // Which question a click on it answers.
        id: seal::fingerprint(plan),
    }
}

/// A path as they'd say it: under the home folder as "~/…".
fn shown_path(path: &std::path::Path, home: &std::path::Path) -> String {
    match path.strip_prefix(home) {
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}

/// Whether a plan runs a shell command.
fn runs_a_command(plan: &serde_json::Value) -> bool {
    risk::actions(plan).iter().any(|a| a["type"] == "shell")
}

/// Every command a plan would run, whole, one per line: what's shown when
/// there's no bubble, where the spoken question cuts a long one short.
fn commands_in(plan: &serde_json::Value) -> Option<String> {
    let commands: Vec<String> = risk::actions(plan).iter().filter_map(|a| a["command"].as_str().map(String::from)).collect();
    (!commands.is_empty()).then(|| commands.join("\n"))
}

/// The plan said back, if this is one.
fn plan_text(plan: &serde_json::Value) -> Option<String> {
    risk::actions(plan).iter().find(|a| a["type"] == "plan").and_then(|a| a["text"].as_str()).map(String::from)
}

/// One-line description of a plan, for the audit log.
pub fn summarise(plan: &serde_json::Value) -> String {
    risk::actions(plan)
        .iter()
        .map(|a| {
            let kind = a.get("type").and_then(|v| v.as_str()).unwrap_or("?");
            let what = a
                .get("command")
                .or_else(|| a.get("target"))
                .or_else(|| a.get("op"))
                .or_else(|| a.get("text"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            // truncate_bytes, not `&what[..120]`: `what` can be spoken text
            // (a `say` action), and slicing mid-character panicked inside
            // the permission gate — which is the one subsystem that must
            // never stop running.
            format!("{}:{}", kind, crate::util::truncate_bytes(what, 120))
        })
        .collect::<Vec<_>>()
        .join(" | ")
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---------------------------------------------------------------
    // summarise — regression tests for the UTF-8 panic
    // ---------------------------------------------------------------

    /// `&what[..120]` panicked whenever byte 120 landed inside a
    /// multi-byte character. A panic here took out the permission gate,
    /// after which nothing reached the executor at all.
    #[test]
    fn summarise_survives_long_non_ascii_text() {
        let long = "日本語".repeat(200);
        let plan = serde_json::json!([{ "type": "say", "text": long }]);
        let out = summarise(&plan);
        assert!(out.starts_with("say:"));
    }

    #[test]
    fn summarise_survives_every_length_of_multibyte_text() {
        for n in 1..80 {
            let text = "é".repeat(n) + &"x".repeat(n);
            let plan = serde_json::json!([{ "type": "say", "text": text }]);
            let _ = summarise(&plan);
        }
    }

    #[test]
    fn summarise_handles_plans_and_bare_actions() {
        let bare = serde_json::json!({ "type": "system", "op": "volume_up" });
        assert_eq!(summarise(&bare), "system:volume_up");

        let multi = serde_json::json!([
            { "type": "say", "text": "Volume up." },
            { "type": "system", "op": "volume_up" },
        ]);
        assert_eq!(summarise(&multi), "say:Volume up. | system:volume_up");
    }

    #[test]
    fn summarise_handles_missing_fields() {
        let plan = serde_json::json!([{ "nothing": "useful" }]);
        assert_eq!(summarise(&plan), "?:");
    }

    // ---------------------------------------------------------------
    // Gate wiring
    // ---------------------------------------------------------------

    struct Rig {
        gate: PermissionGate,
        rx: tokio::sync::broadcast::Receiver<Event>,
        audit: Arc<Mutex<AuditLog>>,
        awaiting: SharedAwaiting,
    }

    fn rig(tag: &str) -> Rig {
        let path = std::env::temp_dir().join(format!(
            "mavis_gate_{}_{}_{}.db",
            tag,
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        let bus = Arc::new(EventBus::new());
        let rx = bus.subscribe();
        let audit = Arc::new(Mutex::new(AuditLog::new(&path).unwrap()));
        let awaiting = SharedAwaiting::default();
        let gate = PermissionGate::new(bus, audit.clone(), awaiting.clone());
        Rig { gate, rx, audit, awaiting }
    }

    fn event(event_type: EventType, payload: serde_json::Value) -> Event {
        Event {
            id: uuid::Uuid::new_v4(),
            timestamp: chrono::Utc::now(),
            source: "test".into(),
            event_type,
            payload,
        }
    }

    fn plan_ready(command: &str) -> Event {
        event(EventType::PlanReady, serde_json::json!({ "plan": [{ "type": "shell", "command": command }] }))
    }

    fn answer(approved: bool) -> Event {
        event(EventType::Confirmation, serde_json::json!({ "approved": approved }))
    }

    /// Everything the gate published since the last call: (facts handed to
    /// the model to tell, shell commands approved to run, orb states).
    fn published(rx: &mut tokio::sync::broadcast::Receiver<Event>) -> (Vec<String>, Vec<String>, Vec<String>) {
        let (mut spoken, mut approved, mut shown) = (Vec::new(), Vec::new(), Vec::new());
        while let Ok(e) = rx.try_recv() {
            match e.event_type {
                EventType::PlanApproved => {
                    for action in risk::actions(&e.payload["plan"]) {
                        if let Some(text) = action["text"].as_str() {
                            spoken.push(text.to_string());
                        }
                        if let Some(command) = action["command"].as_str() {
                            approved.push(command.to_string());
                        }
                    }
                }
                // Said word for word when the gate wrote it, else the note.
                EventType::Tell => {
                    let said = e.payload["say"].as_str().or(e.payload["fact"].as_str()).unwrap_or("");
                    spoken.push(said.to_string())
                }
                EventType::UiStateChange => shown.push(e.payload["state"].as_str().unwrap_or("").to_string()),
                _ => {}
            }
        }
        (spoken, approved, shown)
    }

    async fn outcomes(audit: &Arc<Mutex<AuditLog>>) -> Vec<String> {
        let mut all: Vec<String> = audit.lock().await.recent(20).unwrap().into_iter().map(|e| e.outcome).collect();
        all.reverse();
        all
    }

    /// Dry run: the question says what would run, not only why it's asking.
    #[tokio::test]
    async fn an_aside_stays_an_aside() {
        let mut r = rig("aside");
        let plan = serde_json::json!({ "plan": [{ "type": "say", "text": "One sec." }], "aside": true });
        r.gate.review(event(EventType::PlanReady, plan)).await;
        let approved = std::iter::from_fn(|| r.rx.try_recv().ok()).find(|e| e.event_type == EventType::PlanApproved).unwrap();
        assert_eq!(approved.payload["aside"], true);
    }

    #[tokio::test]
    async fn a_held_action_is_read_out_before_it_runs() {
        let mut r = rig("echo");
        r.gate.review(plan_ready("mv notes.txt old.txt")).await;

        let (spoken, approved, shown) = published(&mut r.rx);
        assert_eq!(spoken.len(), 1);
        // In code's words, naming the command: not the model's paraphrase.
        assert_eq!(spoken[0], "Shall I run this: mv notes.txt old.txt? It modifies or deletes data.");
        assert!(approved.is_empty(), "nothing runs before the answer");
        assert_eq!(shown, ["asking"]);
    }

    #[tokio::test]
    async fn a_clear_yes_runs_it_and_closes_the_question() {
        let mut r = rig("yes");
        r.gate.review(plan_ready("mv notes.txt old.txt")).await;
        published(&mut r.rx);

        assert!(r.awaiting.lock().unwrap().question().unwrap().contains("run mv notes.txt old.txt"));
        r.gate.answered(true).await;

        let (_, approved, shown) = published(&mut r.rx);
        assert_eq!(approved, ["mv notes.txt old.txt"]);
        assert_eq!(shown, ["answered"]);
        assert_eq!(outcomes(&r.audit).await, ["held_for_confirmation", "confirmed"]);
        assert!(r.awaiting.lock().unwrap().question().is_none(), "closed");
    }

    /// The window starts once the question has been said.
    #[tokio::test]
    async fn the_answer_window_starts_when_the_question_is_heard() {
        let mut r = rig("heard");
        r.gate.review(plan_ready("mv notes.txt old.txt")).await;
        let held_at = r.awaiting.lock().unwrap().asked_at.unwrap();
        tokio::time::sleep(Duration::from_millis(30)).await;
        r.gate.question_said();
        let heard_at = r.awaiting.lock().unwrap().asked_at.unwrap();
        assert!(heard_at > held_at, "timed from when it was held");
        r.gate.question_said();
        assert_eq!(r.awaiting.lock().unwrap().asked_at.unwrap(), heard_at, "only the first time");
    }

    #[tokio::test]
    async fn a_no_cancels() {
        let mut r = rig("no");
        r.gate.review(plan_ready("mv notes.txt old.txt")).await;
        published(&mut r.rx);
        r.gate.answered(false).await;

        let (spoken, approved, _) = published(&mut r.rx);
        assert!(approved.is_empty());
        assert_eq!(spoken.len(), 1);
        assert!(spoken[0].contains("you didn't run mv notes.txt old.txt"), "what was cancelled is named: {}", spoken[0]);
        assert_eq!(outcomes(&r.audit).await, ["held_for_confirmation", "declined"]);
    }

    /// Even root is asked once: one yes runs it. The question says what
    /// would run, and asks for it in plain words.
    #[tokio::test]
    async fn high_risk_actions_are_asked_once() {
        let mut r = rig("admin");
        r.gate.review(plan_ready("pkexec pacman -Syu")).await;
        let (spoken, _, _) = published(&mut r.rx);
        assert_eq!(spoken[0], "Shall I run this as root: pacman -Syu? It needs your password.");
        r.gate.answered(true).await;
        assert_eq!(published(&mut r.rx).1, ["pkexec pacman -Syu"], "one yes");
    }

    /// "Runs a shell command" isn't given as the reason: it says nothing.
    #[tokio::test]
    async fn a_vague_reason_isnt_given() {
        let mut r = rig("vague");
        r.gate.review(plan_ready("alpha --tidy")).await;
        let (spoken, _, _) = published(&mut r.rx);
        assert!(spoken[0].contains("run alpha --tidy") && !spoken[0].contains("shell command"), "{}", spoken[0]);
    }

    /// Asking for the same thing again while it's being asked about is the
    /// yes: asking once more looped.
    #[tokio::test]
    async fn the_same_thing_asked_for_again_is_the_yes() {
        let mut r = rig("again");
        r.gate.review(plan_ready("alpha --tidy")).await;
        published(&mut r.rx);
        r.gate.review(plan_ready("alpha --tidy")).await;
        let (spoken, approved, _) = published(&mut r.rx);
        assert_eq!(approved, ["alpha --tidy"]);
        assert!(spoken.is_empty(), "not asked again");
        assert_eq!(outcomes(&r.audit).await, ["held_for_confirmation", "confirmed"]);

        // Root still needs the yes itself.
        r.gate.review(plan_ready("pkexec pacman -Syu")).await;
        published(&mut r.rx);
        r.gate.review(plan_ready("pkexec pacman -Syu")).await;
        assert!(published(&mut r.rx).1.is_empty(), "asked again, not run");
    }

    /// Asking again is never the yes for what overwrites, deletes or needs
    /// root: it's asked again, word for word.
    #[tokio::test]
    async fn asking_again_isnt_a_yes_to_anything_risky() {
        let mut r = rig("again-risky");
        r.gate.review(plan_ready("mv notes.txt old.txt")).await;
        published(&mut r.rx);
        r.gate.review(plan_ready("mv notes.txt old.txt")).await;
        let (spoken, approved, _) = published(&mut r.rx);
        assert!(approved.is_empty(), "not run");
        assert_eq!(spoken, ["Shall I run this: mv notes.txt old.txt? It modifies or deletes data."]);
    }

    /// With the bubble up, a risky question is shown there with what they
    /// said, and only a click runs it: a spoken yes once agreed to a
    /// description nobody could check. A no counts however it's given.
    #[tokio::test]
    async fn a_question_in_the_bubble_runs_only_on_a_click() {
        let mut r = rig("bubble");
        r.gate.bubble = Arc::new(AtomicBool::new(true));
        let plan = serde_json::json!({ "plan": [{ "type": "shell", "command": "mv notes.txt old.txt" }], "said": "rename my notes" });
        r.gate.review(event(EventType::PlanReady, plan)).await;
        let asked = std::iter::from_fn(|| r.rx.try_recv().ok()).find(|e| e.event_type == EventType::Tell).unwrap();
        let ask = crate::ui::bubble::Question::from_json(&asked.payload["ask"]).unwrap();
        assert_eq!((ask.title.as_str(), ask.said.as_str(), ask.yes.as_str()), ("Run this?", "rename my notes", "Run"));
        assert_eq!(ask.items, [("mv notes.txt old.txt".to_string(), String::new())]);
        assert!(asked.payload["say"].as_str().unwrap().contains("click Run"));

        r.gate.answered(true).await;
        let (spoken, approved, _) = published(&mut r.rx);
        assert!(approved.is_empty(), "a spoken yes isn't the click");
        assert!(spoken[0].contains("click Run"), "{:?}", spoken);
        r.gate.tapped(&event(EventType::OrbTap, serde_json::json!({}))).await;
        assert!(published(&mut r.rx).1.is_empty(), "nor is a tap on the orb");

        let on = seal::fingerprint(&r.gate.pending.as_ref().unwrap().plan);
        r.gate.answer(true, Some("an older question")).await;
        assert!(published(&mut r.rx).1.is_empty(), "a click on a bubble that was replaced does nothing");
        r.gate.answer(true, Some(&on)).await;
        assert_eq!(published(&mut r.rx).1, ["mv notes.txt old.txt"]);

        r.gate.review(plan_ready("mv a.txt b.txt")).await;
        published(&mut r.rx);
        r.gate.answered(false).await;
        assert!(!r.awaiting.lock().unwrap().is_open(), "a spoken no closes it");
    }

    /// Every command is asked about in code's words and shown whole, even
    /// one a spoken yes is enough for; never in the model's own words.
    #[tokio::test]
    async fn every_command_is_asked_in_its_own_words() {
        let mut r = rig("plain");
        r.gate.bubble = Arc::new(AtomicBool::new(true));
        let long = format!("alpha --tidy {}", "--beta ".repeat(30));
        r.gate.review(plan_ready(&long)).await;
        let asked = std::iter::from_fn(|| r.rx.try_recv().ok()).find(|e| e.event_type == EventType::Tell).unwrap();
        assert!(asked.payload["say"].as_str().unwrap().starts_with("Shall I run alpha --tidy"), "code's words, not the model's");
        assert_eq!(asked.payload["show"].as_str().unwrap(), long, "shown whole");
        let ask = crate::ui::bubble::Question::from_json(&asked.payload["ask"]).unwrap();
        assert_eq!(ask.items, [(long.clone(), String::new())]);
        r.gate.answered(true).await;
        assert_eq!(published(&mut r.rx).1, [long], "a spoken yes is enough below 6");
    }

    /// A command that changes files lists exactly which, with their sizes,
    /// and says whether it can be undone.
    #[test]
    fn a_file_command_lists_what_it_changes() {
        let home = std::env::temp_dir().join(format!("mavis_reach_{}", std::process::id()));
        std::fs::create_dir_all(home.join("alpha")).unwrap();
        std::fs::write(home.join("alpha/notes.txt"), "beta").unwrap();
        let reach = rollback::reach("chmod -R 700 alpha", &home).unwrap();
        assert_eq!(reach, (vec![home.join("alpha")], true), "the mode isn't a file; the folder fits a copy");
        assert_eq!(files::describe(&reach.0[0]), "holds 1 file, 4 bytes");
        assert_eq!(rollback::reach("mv alpha/*.txt beta/", &home), None, "a glob: which files can't be told");
        let _ = std::fs::remove_dir_all(&home);
    }

    /// The bubble names what kind of risk it is, and lists what would go.
    #[test]
    fn the_bubble_says_what_kind_of_question_it_is() {
        let titled = |command: &str| {
            let plan = serde_json::json!([{ "type": "shell", "command": command }]);
            let q = ask_for(&assess_plan(&plan), &plan, "");
            (q.title, q.yes)
        };
        assert_eq!(titled("pkexec pacman -Syu"), ("Run this as root?".to_string(), "Run".to_string()));
        assert_eq!(titled("git push"), ("Send this online?".to_string(), "Send".to_string()));
        assert_eq!(titled("curl -s https://x.test"), ("Go online for this?".to_string(), "Run".to_string()));
        assert_eq!(titled("mv a b"), ("Run this?".to_string(), "Run".to_string()));
    }

    /// A job's plan is said back word for word; a yes (said or clicked)
    /// sends the go-ahead back to the job, and nothing runs from it itself.
    #[tokio::test]
    async fn a_plan_is_said_back_and_agreed_to() {
        let mut r = rig("plan");
        let text = "delete the snapshot 2026-01-02_03-04-05 with timeshift, then make a new one";
        r.gate.review(event(EventType::PlanReady, serde_json::json!({ "plan": [{ "type": "plan", "text": text }] }))).await;
        let (spoken, approved, _) = published(&mut r.rx);
        assert_eq!(spoken, [format!("Here's what I'll do: {}. Shall I go ahead?", text)]);
        assert!(approved.is_empty());
        r.gate.answered(true).await;
        let go = std::iter::from_fn(|| r.rx.try_recv().ok()).find(|e| e.event_type == EventType::PlanApproved).unwrap();
        assert_eq!(go.payload["plan"][0]["type"], "tell");
        assert_eq!(go.payload["plan"][0]["fact"], format!("{}{}", crate::planner::AGREED, text));
    }

    /// "Stop" lets a question go: nothing runs, and nothing is said.
    #[tokio::test]
    async fn stop_drops_a_question_quietly() {
        let mut r = rig("dropped");
        r.gate.review(plan_ready("alpha --tidy")).await;
        published(&mut r.rx);
        r.gate.dropped().await;
        let (spoken, approved, _) = published(&mut r.rx);
        assert!(spoken.is_empty() && approved.is_empty());
        assert!(!r.awaiting.lock().unwrap().is_open());
        assert_eq!(outcomes(&r.audit).await, ["held_for_confirmation", "declined"]);
    }

    /// A second held plan must not replace the first without a trace.
    #[tokio::test]
    async fn a_replaced_question_is_closed_on_record() {
        let mut r = rig("superseded");
        r.gate.review(plan_ready("mv a.txt c.txt")).await;
        r.gate.review(plan_ready("mv b.txt c.txt")).await;
        assert_eq!(
            outcomes(&r.audit).await,
            ["held_for_confirmation", "held_for_confirmation", "superseded"]
        );
        published(&mut r.rx);
        r.gate.answered(true).await;
        assert_eq!(published(&mut r.rx).1, ["mv b.txt c.txt"], "yes means the question asked last");
    }

    /// A question nobody answers lapses on time, not whenever the user
    /// next happens to speak.
    #[tokio::test]
    async fn an_unanswered_question_lapses_by_itself() {
        let Rig { mut gate, mut rx, audit, awaiting } = rig("lapse");
        let bus = Arc::clone(&gate.bus);
        let running = tokio::spawn(async move { gate.run().await });
        tokio::time::sleep(Duration::from_millis(100)).await;
        bus.publish(plan_ready("mv notes.txt old.txt"));

        tokio::time::sleep(CONFIRMATION_WINDOW + Duration::from_millis(700)).await;
        let (_, approved, shown) = published(&mut rx);
        assert!(approved.is_empty());
        assert_eq!(shown, ["asking", "answered"]);
        assert_eq!(outcomes(&audit).await, ["held_for_confirmation", "expired"]);
        assert!(awaiting.lock().unwrap().question().is_none(), "no question left open");
        assert!(awaiting.lock().unwrap().lapsed().unwrap().contains("run mv notes.txt old.txt"), "remembered as lapsed");
        running.abort();
    }

    /// A yes heard in time still counts after the window, while it's
    /// worked out; once settled as something else, the question lapses.
    #[tokio::test]
    async fn an_answer_heard_in_time_is_still_taken() {
        let mut r = rig("heard");
        r.gate.review(plan_ready("mv notes.txt old.txt")).await;
        published(&mut r.rx);
        tokio::time::sleep(CONFIRMATION_WINDOW - Duration::from_millis(500)).await;
        r.awaiting.lock().unwrap().heard();
        tokio::time::sleep(Duration::from_millis(1000)).await;
        assert!(r.awaiting.lock().unwrap().is_open(), "past the window, still being answered");
        r.gate.answered(true).await;
        assert_eq!(published(&mut r.rx).1, ["mv notes.txt old.txt"]);

        r.gate.review(plan_ready("mv other.txt old.txt")).await;
        published(&mut r.rx);
        r.awaiting.lock().unwrap().heard();
        tokio::time::sleep(CONFIRMATION_WINDOW + Duration::from_millis(300)).await;
        r.awaiting.lock().unwrap().settled();
        assert!(!r.awaiting.lock().unwrap().is_open(), "settled: the window alone counts");
        r.gate.answered(true).await;
        assert!(published(&mut r.rx).1.is_empty(), "lapsed");
    }

    /// The whole path on one bus: ask, wait, run on a yes, undo.
    /// Nothing touches the file until the answer arrives.
    #[tokio::test]
    async fn ask_confirm_run_and_undo_end_to_end() {
        async fn until(what: &str, done: impl Fn() -> bool) {
            for _ in 0..100 {
                if done() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            panic!("timed out waiting until {}", what);
        }

        let dir = std::env::temp_dir().join(format!(
            "mavis_gate_e2e_{}_{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("notes.txt");
        std::fs::write(&file, "important").unwrap();

        let Rig { mut gate, audit, .. } = rig("e2e");
        let bus = Arc::clone(&gate.bus);
        // The executor holds the gate's seals, and records what ran.
        let mut executor = crate::executor::Executor::new(
            Arc::clone(&bus),
            Arc::new(std::sync::atomic::AtomicBool::new(false)),
            dir.join(".mavis-backup"),
        )
        .with_seals(Arc::clone(&gate.seals))
        .with_audit(Arc::clone(&audit));
        let gate_task = tokio::spawn(async move { gate.run().await });
        let executor_task = tokio::spawn(async move { executor.run().await });
        tokio::time::sleep(Duration::from_millis(100)).await;

        bus.publish(plan_ready(&format!("mv '{}' '{}'", file.display(), dir.join("moved.txt").display())));
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(file.exists(), "held: nothing runs before the answer");

        bus.publish(answer(true));
        until("the file is moved", || !file.exists()).await;
        // The move is recorded just after it's made: undo only once it is.
        until("the move is recorded", || audit.try_lock().is_ok_and(|a| a.count().unwrap_or(0) >= 3)).await;

        bus.publish(event(EventType::PlanReady, serde_json::json!({ "plan": { "type": "undo" } })));
        until("the file is back", || file.exists()).await;
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "important");

        until("both are recorded", || audit.try_lock().is_ok_and(|a| a.count().unwrap_or(0) >= 5)).await;
        assert_eq!(outcomes(&audit).await, ["held_for_confirmation", "confirmed", "ran", "allowed", "ran"]);
        gate_task.abort();
        executor_task.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_tap_on_the_orb_answers_yes() {
        let mut r = rig("tap");
        r.gate.review(plan_ready("touch notes.txt")).await;
        published(&mut r.rx);
        let tap = event(EventType::OrbTap, serde_json::json!({}));
        r.gate.tapped(&tap).await;
        assert_eq!(published(&mut r.rx).1, ["touch notes.txt"]);
        assert_eq!(outcomes(&r.audit).await, ["held_for_confirmation", "confirmed"]);
    }

    /// A stray click must not run an administrator-level command.
    #[tokio::test]
    async fn a_tap_is_not_enough_for_high_risk_actions() {
        let mut r = rig("tap_admin");
        r.gate.review(plan_ready("sudo pacman -Syu")).await;
        published(&mut r.rx);
        r.gate.tapped(&event(EventType::OrbTap, serde_json::json!({}))).await;
        let (spoken, approved, _) = published(&mut r.rx);
        assert!(approved.is_empty());
        assert_eq!(spoken.len(), 1);
        assert!(spoken[0].contains("out loud"), "{}", spoken[0]);
        assert!(r.awaiting.lock().unwrap().question().is_some(), "still open for a spoken answer");
    }

    #[tokio::test]
    async fn a_tap_with_no_question_open_does_nothing() {
        let mut r = rig("tap_idle");
        r.gate.tapped(&event(EventType::OrbTap, serde_json::json!({}))).await;
        let (spoken, approved, shown) = published(&mut r.rx);
        assert!(spoken.is_empty() && approved.is_empty() && shown.is_empty());
    }

    /// A refused command stays refused however the plan is wrapped.
    #[tokio::test]
    async fn a_wrapped_plan_cannot_slip_past_a_refusal() {
        let mut r = rig("wrapped");
        let plan = serde_json::json!({ "actions": [{ "type": "shell", "command": "rm -rf /" }] });
        r.gate.review(event(EventType::PlanReady, serde_json::json!({ "plan": plan }))).await;
        let (spoken, approved, _) = published(&mut r.rx);
        assert_eq!(spoken, ["You won't do that, and nothing ran: recursive deletion rooted at /."]);
        assert!(approved.is_empty());
        r.gate.answered(true).await;
        assert!(published(&mut r.rx).1.is_empty(), "there is nothing to say yes to");
    }

    #[test]
    fn low_risk_plans_are_allowed_without_asking() {
        let plan = serde_json::json!([
            { "type": "say", "text": "Volume up." },
            { "type": "system", "op": "volume_up" },
        ]);
        assert_eq!(risk::assess_plan(&plan).verdict, risk::Verdict::Allow);
    }

    /// Without the sandbox, a command that changes something is asked;
    /// reading still isn't.
    #[test]
    fn without_a_sandbox_changes_are_asked() {
        let plan = |c: &str| serde_json::json!([{"type": "shell", "command": c}]);
        let changes = unsandboxed(risk::assess_plan(&plan("mkdir ~/alpha")), &plan("mkdir ~/alpha"));
        assert!(matches!(changes.verdict, risk::Verdict::Confirm) && changes.score >= 6 && changes.reason.contains("bubblewrap"));
        let reads = unsandboxed(risk::assess_plan(&plan("ls ~/alpha")), &plan("ls ~/alpha"));
        assert!(matches!(reads.verdict, risk::Verdict::Allow));
    }
}