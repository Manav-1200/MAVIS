// mavis_core/src/listen.rs
// How MAVIS listens: always, or only after you ask it to (push to talk).
// In push mode the microphone is ignored until a hotkey or an orb tap
// opens a short window; one utterance is heard, then it closes again.

use log::info;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How long an opened window waits for you to start speaking.
pub const OPEN_FOR: Duration = Duration::from_secs(8);

/// Said this soon after MAVIS finished speaking, or after it was last
/// called by name, speech without its name is a reply to it: long enough
/// to think over a long reply before following up. Later on,
/// its name is needed: small models couldn't tell reliably who speech
/// was meant for, so no model is asked.
pub const REPLY_FOR: Duration = Duration::from_secs(15);

/// Called by name and not answered yet: MAVIS is still on it, and what's
/// said meanwhile is about it ("I asked you what the window was"), up to
/// this long.
pub const WORKING_FOR: Duration = Duration::from_secs(45);

/// Whether speech without MAVIS's name counts as said to it: while its
/// question waits for an answer, just after it answered or was called, or
/// while it hasn't answered since it was called. Talking over an answer
/// needs its name, unless the user was talking to it just before. Asides
/// ("one sec") are neither answers nor talking. Calls are ruled out before
/// this.
pub fn without_name(
    answering: bool,
    answering_now: bool,
    since_spoke: Option<Duration>,
    since_named: Option<Duration>,
    since_addressed: Option<Duration>,
) -> bool {
    let within = |d: Option<Duration>| d.is_some_and(|d| d < REPLY_FOR);
    let working = since_named.is_some_and(|named| named < WORKING_FOR && since_spoke.is_none_or(|spoke| spoke > named));
    if answering {
        return true;
    }
    if answering_now {
        return within(since_addressed);
    }
    within(since_spoke) || within(since_named) || working
}

/// The program recording from a microphone, if another one is: on a call,
/// most likely. Read from PipeWire (or PulseAudio) through pactl; None when
/// that can't be told.
pub async fn other_app_recording() -> Option<String> {
    async fn read(what: &str) -> Option<serde_json::Value> {
        // A sound server that doesn't answer mustn't hold up what was heard.
        let run = tokio::process::Command::new("pactl").args(["-f", "json", "list", what]).kill_on_drop(true).output();
        let out = tokio::time::timeout(std::time::Duration::from_secs(3), run).await.ok()?.ok()?;
        serde_json::from_slice(&out.stdout).ok()
    }
    let (streams, sources) = (read("source-outputs").await?, read("sources").await?);
    let own_binary = std::env::current_exe().ok()?.file_name()?.to_string_lossy().into_owned();
    recording_elsewhere(&streams, &sources, std::process::id(), &own_binary)
}

/// A stream that's running, isn't MAVIS, and records a real input rather
/// than a monitor of the speakers (a visualiser, say). Its program's name,
/// for the log. MAVIS's own capture goes through PipeWire's ALSA plugin,
/// which doesn't always carry the process id, so its binary counts too.
fn recording_elsewhere(
    streams: &serde_json::Value,
    sources: &serde_json::Value,
    own_pid: u32,
    own_binary: &str,
) -> Option<String> {
    let monitors: Vec<u64> = sources
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| s["name"].as_str().is_some_and(|n| n.ends_with(".monitor")))
        .filter_map(|s| s["index"].as_u64())
        .collect();
    streams
        .as_array()
        .into_iter()
        .flatten()
        .find(|s| {
            let props = &s["properties"];
            let pid = props["application.process.id"].as_str().and_then(|p| p.parse::<u32>().ok());
            let binary = props["application.process.binary"].as_str();
            let name = props["application.name"].as_str().unwrap_or_default();
            let mine = pid == Some(own_pid) || binary == Some(own_binary) || name.contains(&format!("[{}]", own_binary));
            let corked = s["corked"].as_bool().unwrap_or(false);
            let monitor = s["source"].as_u64().is_some_and(|i| monitors.contains(&i));
            !corked && !monitor && !mine
        })
        .map(|s| s["properties"]["application.name"].as_str().unwrap_or("another program").to_string())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListenMode {
    /// Always listening — the default.
    Always,
    /// Listening only after a hotkey press or an orb tap.
    Push,
}

impl ListenMode {
    /// `MAVIS_LISTEN_MODE`, else `listen_mode` under `[voice]` in
    /// `config/config.toml`, else Always.
    pub fn configured() -> Self {
        let from_env = std::env::var("MAVIS_LISTEN_MODE").ok();
        let from_file = config_text().and_then(|text| read_setting(&text, "voice", "listen_mode"));
        Self::parse(from_env.or(from_file).as_deref())
    }

    fn parse(value: Option<&str>) -> Self {
        match value.map(|v| v.trim().to_lowercase()).as_deref() {
            Some("push") | Some("push_to_talk") | Some("push-to-talk") => ListenMode::Push,
            _ => ListenMode::Always,
        }
    }
}

/// config/config.toml: relative to mavis_core/ when run with cargo, else
/// the source tree.
pub fn config_text() -> Option<String> {
    std::fs::read_to_string("../config/config.toml")
        .or_else(|_| std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../config/config.toml")))
        .ok()
}

fn user_config(name: &str) -> Option<String> {
    let root = std::env::var_os("MAVIS_CONFIG_DIR")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config/mavis")))?;
    std::fs::read_to_string(root.join("config").join(name)).ok()
}

/// `key` under `[section]`: this computer's model choice
/// (`chosen.toml`, written by `python -m mavis.choose`), then the user's own
/// settings (`settings.toml`, written by the installer), then config.toml.
/// Both are in ~/.config/mavis/config, or under MAVIS_CONFIG_DIR, so they
/// outlast a reinstall.
pub fn setting(section: &str, key: &str) -> Option<String> {
    ["chosen.toml", "settings.toml"]
        .iter()
        .find_map(|name| user_config(name).and_then(|t| read_setting(&t, section, key)))
        .or_else(|| config_text().and_then(|t| read_setting(&t, section, key)))
}

/// A switch: the environment variable when it's set ("1"/"true" or
/// "0"/"false"), otherwise `key` under `[section]` in config.toml.
pub fn switched_on(env_var: &str, section: &str, key: &str) -> bool {
    match std::env::var(env_var).as_deref() {
        Ok("1") | Ok("true") => return true,
        Ok("0") | Ok("false") => return false,
        _ => {}
    }
    config_text().and_then(|t| read_setting(&t, section, key)).is_some_and(|v| v == "true")
}

/// `key = "value"` inside `[section]` of a TOML file. Just enough to read
/// one setting without a TOML dependency; anything unusual reads as absent.
pub fn read_setting(text: &str, section: &str, key: &str) -> Option<String> {
    let mut current = String::new();
    for line in text.lines() {
        let line = line.trim();
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.split(']').next()) {
            current = name.trim().to_string();
        } else if current == section {
            if let Some((k, v)) = line.split_once('=') {
                if k.trim() == key {
                    return Some(value_of(v.trim()));
                }
            }
        }
    }
    None
}

/// A TOML value: 'literal' as written, "basic" with \" unescaped, bare up
/// to a comment. A '#' inside quotes is kept.
fn value_of(v: &str) -> String {
    if let Some(rest) = v.strip_prefix('\'') {
        return rest.split('\'').next().unwrap_or("").to_string();
    }
    if let Some(rest) = v.strip_prefix('"') {
        let mut out = String::new();
        let mut chars = rest.chars();
        while let Some(c) = chars.next() {
            match c {
                '\\' => out.extend(chars.next()),
                '"' => break,
                c => out.push(c),
            }
        }
        return out;
    }
    v.split('#').next().unwrap_or("").trim().to_string()
}

/// Shared between the audio thread, the hotkey handler and the orb.
pub struct ListenGate {
    mode: ListenMode,
    opened_at: Mutex<Option<Instant>>,
    /// The utterance just shipped was asked for, so the worker shouldn't
    /// second-guess it as noise.
    explicit: AtomicBool,
    /// Always mode, switched off with the hotkey: nothing is heard.
    paused: AtomicBool,
}

impl ListenGate {
    pub fn new(mode: ListenMode) -> Self {
        Self {
            mode,
            opened_at: Mutex::new(None),
            explicit: AtomicBool::new(false),
            paused: AtomicBool::new(false),
        }
    }

    pub fn mode(&self) -> ListenMode {
        self.mode
    }

    /// The hotkey. In push mode it opens a window, or closes one that's
    /// open; in always mode it switches listening off, or back on. Returns
    /// whether MAVIS is now listening.
    pub fn toggle(&self) -> bool {
        if self.mode == ListenMode::Always {
            let was_paused = self.paused.fetch_xor(true, Ordering::SeqCst);
            info!("Listen: {}", if was_paused { "listening again" } else { "switched off — hearing nothing" });
            return was_paused;
        }
        let mut opened = self.opened_at.lock().unwrap_or_else(|p| p.into_inner());
        let open = opened.is_some_and(|at| at.elapsed() < OPEN_FOR);
        *opened = if open { None } else { Some(Instant::now()) };
        info!("Listen: {}", if open { "closed" } else { "listening for one utterance" });
        !open
    }

    /// Whether the microphone should be heard right now.
    pub fn hearing(&self) -> bool {
        match self.mode {
            ListenMode::Always => !self.paused.load(Ordering::SeqCst),
            ListenMode::Push => self
                .opened_at
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .is_some_and(|at| at.elapsed() < OPEN_FOR),
        }
    }

    /// An utterance was heard and sent on. In push mode that uses up the window.
    pub fn shipped(&self) {
        if self.mode == ListenMode::Push {
            *self.opened_at.lock().unwrap_or_else(|p| p.into_inner()) = None;
            self.explicit.store(true, Ordering::SeqCst);
        }
    }

    /// Whether the utterance being transcribed was asked for. Read once.
    pub fn take_explicit(&self) -> bool {
        self.explicit.swap(false, Ordering::SeqCst)
    }

    /// Always mode, switched off with the hotkey.
    pub fn paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn right_after_mavis_speaks_or_is_called_it_is_a_reply() {
        let secs = |n| Some(Duration::from_secs(n));
        assert!(without_name(false, false, secs(12), None, None));
        assert!(without_name(false, false, None, secs(12), None));
        assert!(!without_name(false, false, secs(20), secs(20), None), "later on, its name is needed");
        assert!(!without_name(false, false, None, None, None));
    }

    #[test]
    fn while_mavis_is_still_on_a_request_it_is_a_reply() {
        let secs = |n| Some(Duration::from_secs(n));
        assert!(without_name(false, false, secs(30), secs(20), None), "called, not answered yet");
        assert!(without_name(false, false, None, secs(20), None));
        assert!(!without_name(false, false, secs(18), secs(20), None), "answered since: its name again");
        assert!(!without_name(false, false, None, secs(50), None), "not forever");
    }

    #[test]
    fn talking_over_mavis_needs_its_name() {
        assert!(!without_name(false, true, Some(Duration::from_secs(2)), None, None));
        assert!(!without_name(false, true, None, None, Some(Duration::from_secs(20))));
    }

    /// Carrying on talking to it over its answer, or over its "one sec"
    /// while it works, is still talking to it.
    #[test]
    fn a_conversation_carries_on_over_its_voice() {
        let secs = |n| Some(Duration::from_secs(n));
        assert!(without_name(false, true, None, None, secs(3)), "over its answer, just after talking to it");
        assert!(without_name(false, false, None, secs(4), None), "over an aside: still working on the request");
    }

    #[test]
    fn an_open_question_takes_an_answer_without_its_name() {
        assert!(without_name(true, false, None, None, None));
        assert!(without_name(true, true, None, None, None));
    }

    /// A call app recording the microphone counts; MAVIS itself, a paused
    /// stream and a visualiser on the speakers don't.
    #[test]
    fn another_program_on_the_microphone_is_a_call() {
        let sources = serde_json::json!([{"index": 1, "name": "alsa_input.mic"}, {"index": 2, "name": "alsa_output.speakers.monitor"}]);
        let stream = |pid: &str, source: u64, corked: bool| {
            serde_json::json!({"source": source, "corked": corked, "properties": {"application.process.id": pid}})
        };
        let mut call = serde_json::json!([stream("100", 1, false), stream("200", 1, false)]);
        call[1]["properties"]["application.name"] = serde_json::json!("alpha");
        assert_eq!(recording_elsewhere(&call, &sources, 100, "mavis_core").as_deref(), Some("alpha"));
        let quiet = serde_json::json!([stream("100", 1, false), stream("200", 1, true), stream("300", 2, false)]);
        assert_eq!(recording_elsewhere(&quiet, &sources, 100, "mavis_core"), None);
        assert_eq!(recording_elsewhere(&serde_json::json!(null), &sources, 100, "mavis_core"), None);
        // MAVIS through the ALSA plugin, with another process id or none.
        let own = serde_json::json!([
            {"source": 1, "corked": false, "properties": {"application.name": "PipeWire ALSA [mavis_core]"}},
            {"source": 1, "corked": false, "properties": {"application.process.id": "999", "application.process.binary": "mavis_core"}},
        ]);
        assert_eq!(recording_elsewhere(&own, &sources, 100, "mavis_core"), None);
    }

    /// A switch comes from config.toml, and its variable overrides it.
    #[test]
    fn switches_come_from_the_config_and_the_variable_overrides() {
        assert!(switched_on("MAVIS_TEST_UNSET_SWITCH", "sentinel", "enabled"), "shipped on");
        assert!(!switched_on("MAVIS_TEST_UNSET_SWITCH", "context", "calendar"), "shipped off");
        std::env::set_var("MAVIS_TEST_SWITCH_OFF", "0");
        assert!(!switched_on("MAVIS_TEST_SWITCH_OFF", "sentinel", "enabled"));
        std::env::set_var("MAVIS_TEST_SWITCH_ON", "1");
        assert!(switched_on("MAVIS_TEST_SWITCH_ON", "context", "calendar"));
    }

    #[test]
    fn quoted_values_keep_their_symbols() {
        let text = "[media]\nmarker = '\"id\":\"' # note\nurl = \"https://x.test/#{q}\"\nbare = on # c\n";
        assert_eq!(read_setting(text, "media", "marker").as_deref(), Some("\"id\":\""));
        assert_eq!(read_setting(text, "media", "url").as_deref(), Some("https://x.test/#{q}"));
        assert_eq!(read_setting(text, "media", "bare").as_deref(), Some("on"));
    }

    #[test]
    fn the_setting_is_read_from_its_section_only() {
        let text = "[ui]\nlisten_mode = \"push\"\n\n[voice]\nenabled = true\nlisten_mode = \"push\"  # set by hand\n";
        assert_eq!(read_setting(text, "voice", "listen_mode").as_deref(), Some("push"));
        assert_eq!(read_setting("[voice]\nenabled = true\n", "voice", "listen_mode"), None);
        assert_eq!(read_setting("listen_mode = \"push\"\n", "voice", "listen_mode"), None, "outside any section");
    }

    #[test]
    fn unknown_values_mean_always() {
        assert_eq!(ListenMode::parse(Some("push")), ListenMode::Push);
        assert_eq!(ListenMode::parse(Some(" Push-To-Talk ")), ListenMode::Push);
        assert_eq!(ListenMode::parse(Some("always")), ListenMode::Always);
        assert_eq!(ListenMode::parse(Some("sometimes")), ListenMode::Always);
        assert_eq!(ListenMode::parse(None), ListenMode::Always);
    }

    /// The hotkey switches always-listening off, and on again.
    #[test]
    fn the_hotkey_switches_always_listening_off_and_on() {
        let gate = ListenGate::new(ListenMode::Always);
        assert!(gate.hearing() && !gate.paused());
        assert!(!gate.toggle(), "switched off");
        assert!(!gate.hearing() && gate.paused());
        assert!(gate.toggle(), "on again");
        assert!(gate.hearing());
        gate.shipped();
        assert!(!gate.take_explicit(), "nothing in always mode is asked for");
    }

    #[test]
    fn push_mode_hears_one_utterance_per_press() {
        let gate = ListenGate::new(ListenMode::Push);
        assert!(!gate.hearing(), "deaf until asked");
        assert!(gate.toggle());
        assert!(gate.hearing());
        gate.shipped();
        assert!(!gate.hearing(), "one utterance, then closed");
        assert!(gate.take_explicit());
        assert!(!gate.take_explicit(), "read once");
    }

    #[test]
    fn a_second_press_closes_the_window() {
        let gate = ListenGate::new(ListenMode::Push);
        assert!(gate.toggle());
        assert!(!gate.toggle());
        assert!(!gate.hearing());
    }

    #[test]
    fn an_unused_window_lapses() {
        let gate = ListenGate::new(ListenMode::Push);
        *gate.opened_at.lock().unwrap() = Some(Instant::now() - OPEN_FOR - Duration::from_millis(10));
        assert!(!gate.hearing());
        assert!(gate.toggle(), "a lapsed window reopens on the next press");
    }
}