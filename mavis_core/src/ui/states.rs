// mavis_core/src/ui/states.rs

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrbState {
    Idle,
    Listening,
    Thinking,
    Speaking,
    Working,
    Error,
    Asleep,
    /// Brief celebratory state after successful plan completion.
    Celebrating,
    /// The permission gate asked "Shall I?" and is waiting for an answer.
    Asking,
}

impl OrbState {
    /// The state to show for a UiStateChange. While a question is open,
    /// "idle" would be a lie — MAVIS is waiting on the user — so the orb
    /// stays on Asking between the question being spoken and the answer.
    pub fn from_event(state: &str, asking: &mut bool) -> Self {
        match state {
            "asking" => *asking = true,
            "answered" => *asking = false,
            _ => {}
        }
        match state {
            "listening" => OrbState::Listening,
            "thinking" => OrbState::Thinking,
            "speaking" => OrbState::Speaking,
            "working" => OrbState::Working,
            "error" => OrbState::Error,
            "asleep" => OrbState::Asleep,
            _ if *asking => OrbState::Asking,
            "celebrating" => OrbState::Celebrating,
            _ => OrbState::Idle,
        }
    }
}

/// What the orb shows, worked out from what's going on rather than from
/// the last state anyone sent: the voice decides when it's speaking, and a
/// request being worked out keeps it thinking between the steps.
#[derive(Debug, Default)]
pub struct Mood {
    asking: bool,
    speaking: bool,
    /// When the planner took up a request that isn't answered yet.
    busy_since: Option<std::time::Instant>,
}

/// How long a request keeps the orb thinking at most, if its end is missed.
const BUSY_FOR: std::time::Duration = std::time::Duration::from_secs(60);

impl Mood {
    /// The orb's state after a UiStateChange from `source` (`voice`: the
    /// voice's own, as the executor marks them; `flourish`: it ends after
    /// something was done).
    pub fn on(&mut self, state: &str, source: &str, voice: bool, flourish: bool) -> OrbState {
        let now = std::time::Instant::now();
        match (state, source) {
            ("thinking", "planner") => self.busy_since = Some(now),
            ("idle", "planner") | ("asking" | "error", _) => self.busy_since = None,
            _ => {}
        }
        if state == "speaking" {
            self.speaking = true;
        } else if voice {
            self.speaking = false;
            // The answer has been said; after "one moment" it's still coming.
            if state != "thinking" {
                self.busy_since = None;
            }
        }
        let shown = OrbState::from_event(state, &mut self.asking);
        if self.speaking || shown == OrbState::Speaking {
            // Nothing heard or worked out meanwhile shows over the voice;
            // a question or a failure still does.
            return match shown {
                OrbState::Error | OrbState::Asking => shown,
                _ => OrbState::Speaking,
            };
        }
        let busy = self.busy_since.is_some_and(|at| at.elapsed() < BUSY_FOR);
        match shown {
            // The voice's end: the flourish only after something was done.
            OrbState::Celebrating if !flourish => {
                if busy {
                    OrbState::Thinking
                } else {
                    OrbState::Idle
                }
            }
            OrbState::Idle if busy => OrbState::Thinking,
            other => other,
        }
    }

    /// The voice was cut off or paused: what's heard next shows.
    pub fn voice_stopped(&mut self) {
        self.speaking = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Between one sentence and the next, and while its own voice is heard
    /// by the microphone, the orb keeps speaking.
    #[test]
    fn speaking_lasts_until_the_voice_is_done() {
        let mut mood = Mood::default();
        assert_eq!(mood.on("thinking", "planner", false, false), OrbState::Thinking);
        assert_eq!(mood.on("speaking", "executor", true, false), OrbState::Speaking);
        assert_eq!(mood.on("listening", "stt", false, false), OrbState::Speaking);
        assert_eq!(mood.on("idle", "stt", false, false), OrbState::Speaking);
        assert_eq!(mood.on("thinking", "stt", false, false), OrbState::Speaking);
        assert_eq!(mood.on("celebrating", "executor", true, false), OrbState::Idle);
        assert_eq!(mood.on("listening", "stt", false, false), OrbState::Listening);
    }

    /// Orange only after something was done; a plain reply just ends.
    #[test]
    fn the_flourish_is_for_work_done() {
        let mut mood = Mood::default();
        mood.on("speaking", "executor", true, false);
        assert_eq!(mood.on("celebrating", "executor", true, true), OrbState::Celebrating);
        mood.on("speaking", "executor", true, false);
        assert_eq!(mood.on("celebrating", "executor", true, false), OrbState::Idle);
    }

    /// A request being worked out stays thinking through noise heard,
    /// steps finishing and "one moment", until its answer is said.
    #[test]
    fn a_request_thinks_until_answered() {
        let mut mood = Mood::default();
        mood.on("thinking", "planner", false, false);
        assert_eq!(mood.on("listening", "stt", false, false), OrbState::Listening);
        assert_eq!(mood.on("idle", "stt", false, false), OrbState::Thinking);
        assert_eq!(mood.on("working", "executor", false, false), OrbState::Working);
        assert_eq!(mood.on("idle", "executor", false, false), OrbState::Thinking);
        mood.on("speaking", "executor", true, false);
        assert_eq!(mood.on("thinking", "executor", true, false), OrbState::Thinking);
        mood.on("speaking", "executor", true, false);
        assert_eq!(mood.on("celebrating", "executor", true, false), OrbState::Idle);
        assert_eq!(mood.on("idle", "executor", true, false), OrbState::Idle);
    }

    /// Talking over MAVIS pauses it: the user's speech shows, and the
    /// voice coming back shows again.
    #[test]
    fn a_paused_voice_gives_way() {
        let mut mood = Mood::default();
        mood.on("speaking", "executor", true, false);
        mood.voice_stopped();
        assert_eq!(mood.on("listening", "stt", false, false), OrbState::Listening);
        assert_eq!(mood.on("speaking", "stt", false, false), OrbState::Speaking);
        assert_eq!(mood.on("error", "executor", false, false), OrbState::Error);
    }

    #[test]
    fn states_map_as_before_when_nothing_is_being_asked() {
        let mut asking = false;
        assert_eq!(OrbState::from_event("speaking", &mut asking), OrbState::Speaking);
        assert_eq!(OrbState::from_event("celebrating", &mut asking), OrbState::Celebrating);
        assert_eq!(OrbState::from_event("idle", &mut asking), OrbState::Idle);
        assert_eq!(OrbState::from_event("something new", &mut asking), OrbState::Idle);
    }

    /// The question is spoken, then playback ends with "idle" — the orb
    /// must keep showing that an answer is wanted until there is one.
    #[test]
    fn the_orb_keeps_asking_until_answered() {
        let mut asking = false;
        assert_eq!(OrbState::from_event("asking", &mut asking), OrbState::Asking);
        assert_eq!(OrbState::from_event("speaking", &mut asking), OrbState::Speaking);
        assert_eq!(OrbState::from_event("celebrating", &mut asking), OrbState::Asking);
        assert_eq!(OrbState::from_event("idle", &mut asking), OrbState::Asking);
        assert_eq!(OrbState::from_event("listening", &mut asking), OrbState::Listening);
        assert_eq!(OrbState::from_event("answered", &mut asking), OrbState::Idle);
        assert_eq!(OrbState::from_event("idle", &mut asking), OrbState::Idle);
    }
}