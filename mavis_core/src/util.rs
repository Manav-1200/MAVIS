// mavis_core/src/util.rs
// Small shared helpers that several subsystems need.

use crate::event_bus::EventBus;
use log::{error, info, warn};
use std::path::PathBuf;
use std::sync::Arc;

/// A directory only this user can write to, for short-lived files. In
/// shared /tmp another local user can plant a link where a fixed
/// filename is about to be written.
pub fn runtime_dir() -> PathBuf {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
    if let Some(dir) = runtime.filter(|d| d.is_dir()) {
        return dir;
    }
    if let Some(home) = std::env::var_os("HOME") {
        let dir = PathBuf::from(home).join(".cache/mavis");
        if std::fs::create_dir_all(&dir).is_ok() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
            }
            return dir;
        }
    }
    std::env::temp_dir()
}

/// How many times a subsystem may panic before MAVIS stops restarting it.
/// A deterministic panic would otherwise spin forever; five attempts is
/// enough to ride out something transient without hiding a real bug.
pub const MAX_SUBSYSTEM_RESTARTS: u32 = 5;

/// Pause between restarts, so a panic that recurs immediately can't burn
/// a core.
pub const RESTART_BACKOFF: std::time::Duration = std::time::Duration::from_millis(500);

/// Run a long-lived subsystem under supervision.
///
/// A panic inside a `tokio::spawn`ed task does not stop the process and
/// does not stop any other task — it just ends *that* task. Nothing logs
/// it at the application level and nothing restarts it. The visible
/// result is a MAVIS that still listens, still transcribes, still
/// animates the orb, and never answers again. That is precisely the
/// "it doesn't respond" failure: a single unlucky transcription panicked
/// the planner on a UTF-8 boundary and the subsystem was simply gone for
/// the rest of the session.
///
/// The individual panics are fixed, but "one bug silently amputates a
/// subsystem" is the structural problem, so every event-loop subsystem
/// runs through here. `factory` rebuilds the subsystem from its inputs —
/// all of which are cheap `Arc`/`Clone` handles — so a restart gets a
/// fresh, consistent object rather than resuming from whatever
/// half-updated state the panic left behind.
///
/// Clean exits (the bus closing at shutdown) are not restarts.
pub fn supervise<F, Fut>(
    name: &'static str,
    bus: Arc<EventBus>,
    factory: F,
) -> tokio::task::JoinHandle<()>
where
    F: Fn() -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    tokio::spawn(async move {
        let mut restarts: u32 = 0;
        loop {
            match tokio::spawn(factory()).await {
                // Normal return: the subsystem saw the bus close.
                Ok(()) => return,
                Err(join_err) if join_err.is_panic() => {
                    // Shutting down anyway — a panic on the way out is not
                    // worth restarting for.
                    if !bus.is_open() {
                        warn!("{}: panicked during shutdown, not restarting", name);
                        return;
                    }
                    restarts += 1;
                    error!(
                        "{}: PANICKED — restarting ({}/{}). This is a bug; the \
                         panic message above is the one worth reporting.",
                        name, restarts, MAX_SUBSYSTEM_RESTARTS
                    );
                    if restarts >= MAX_SUBSYSTEM_RESTARTS {
                        error!(
                            "{}: panicked {} times, giving up. MAVIS keeps running \
                             without it — restart MAVIS to bring it back.",
                            name, restarts
                        );
                        return;
                    }
                    tokio::time::sleep(RESTART_BACKOFF).await;
                }
                // Cancelled (runtime shutting down).
                Err(_) => {
                    info!("{}: cancelled", name);
                    return;
                }
            }
        }
    })
}

/// Truncate a string to at most `max_bytes`, never splitting a character.
///
/// `&s[..n]` panics when byte `n` lands inside a multi-byte character, and
/// every string MAVIS handles is external input: Whisper transcriptions,
/// clipboard contents, window titles. Whisper emits curly apostrophes
/// (U+2019 — the STT engine already normalises them), em-dashes, ellipses
/// and accented loanwords, any of which can straddle a truncation point.
///
/// Three separate call sites were slicing by raw byte index. A panic in a
/// spawned task ends that task silently, so the visible symptom was not a
/// crash but a subsystem that stopped responding for the rest of the run.
///
/// Returns whole characters, so the result is always <= `max_bytes`.
pub fn truncate_bytes(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    // is_char_boundary(0) is always true, so this terminates.
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// Split a launcher command line into program and arguments, the way
/// `.desktop` Exec lines and our Windows/macOS launch strings are quoted:
/// double quotes group words, and a backslash inside them escapes the next
/// character. `""` is kept as an empty argument (`start ""` needs it).
pub fn split_command_line(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let mut quoted = false;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                quoted = !quoted;
                in_word = true;
            }
            '\\' if quoted => {
                if let Some(next) = chars.next() {
                    word.push(next);
                }
            }
            c if c.is_whitespace() && !quoted => {
                if in_word {
                    words.push(std::mem::take(&mut word));
                    in_word = false;
                }
            }
            c => {
                word.push(c);
                in_word = true;
            }
        }
    }
    if in_word {
        words.push(word);
    }
    words
}

/// Percent-encode a search query. Hand-rolled to avoid pulling in a URL
/// crate for one use; encodes everything outside the unreserved set.
pub fn urlencode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

/// Claims the name for this program while it runs, so a second copy
/// doesn't start beside it (two cores would both listen and answer). A
/// socket is the claim: it can't be taken while the first copy listens, and
/// one left by a crash is taken over. Keep what's returned for as long as
/// the claim should hold. None when another copy is running.
#[cfg(unix)]
pub fn claim(name: &str) -> std::io::Result<Option<std::os::unix::net::UnixListener>> {
    use std::os::unix::net::{UnixListener, UnixStream};
    let path = socket_dir().join(format!("{}.lock", name));
    if UnixStream::connect(&path).is_ok() {
        return Ok(None);
    }
    let _ = std::fs::remove_file(&path);
    match UnixListener::bind(&path) {
        Ok(held) => Ok(Some(held)),
        // Two starting at once: the other one bound first.
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => Ok(None),
        Err(e) => Err(e),
    }
}

/// Closing asked for from outside (the power key): MAVIS shuts down as on
/// Ctrl+C, memory saved.
static QUIT: std::sync::OnceLock<tokio::sync::Notify> = std::sync::OnceLock::new();

pub fn request_quit() {
    QUIT.get_or_init(tokio::sync::Notify::new).notify_one();
}

pub async fn quit_requested() {
    QUIT.get_or_init(tokio::sync::Notify::new).notified().await;
}

/// MAVIS's own folder for its sockets, in the private runtime folder,
/// never the shared /tmp: there another user could put a socket first and
/// answer in the worker's place.
pub fn socket_dir() -> PathBuf {
    let dir = runtime_dir().join("mavis");
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        let _ = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir);
    }
    dir
}

/// Where the worker listens.
pub fn worker_socket() -> PathBuf {
    socket_dir().join("worker.sock")
}

/// Where hotkeys (scripts/toggle_listen.sh) are heard.
pub fn hotkey_socket() -> PathBuf {
    socket_dir().join("hotkey.sock")
}

#[cfg(test)]
mod tests {
    /// A second claim on the same name fails while the first is held, and
    /// succeeds once it's let go, or after a crash left it behind.
    #[cfg(unix)]
    #[test]
    fn only_one_copy_runs_at_a_time() {
        let name = format!("test-claim-{}", std::process::id());
        let first = claim(&name).unwrap();
        assert!(first.is_some());
        assert!(claim(&name).unwrap().is_none(), "a second copy leaves");
        drop(first);
        // The socket file is still there, as after a crash: taken over.
        assert!(claim(&name).unwrap().is_some());
        let _ = std::fs::remove_file(socket_dir().join(format!("{}.lock", name)));
    }


    /// The sockets are in MAVIS's own folder, which only this user can
    /// open, never loose in the shared /tmp.
    #[test]
    fn sockets_are_in_a_private_folder() {
        use std::os::unix::fs::PermissionsExt;
        let (worker, hotkey) = (worker_socket(), hotkey_socket());
        assert_eq!(worker.parent(), hotkey.parent());
        assert_ne!(worker.parent(), Some(std::path::Path::new("/tmp")));
        let mode = std::fs::metadata(socket_dir()).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700, "{:o}", mode);
    }
    use super::*;

    #[test]
    fn launcher_lines_keep_quoted_words_together() {
        assert_eq!(split_command_line("webby --new-window"), ["webby", "--new-window"]);
        assert_eq!(
            split_command_line(r#"sh -c "echo hi >> /tmp/x""#),
            ["sh", "-c", "echo hi >> /tmp/x"]
        );
        assert_eq!(
            split_command_line(r#""/opt/My App/run" --flag"#),
            ["/opt/My App/run", "--flag"]
        );
        assert_eq!(split_command_line(r#"open -a "Visual Studio Code""#), ["open", "-a", "Visual Studio Code"]);
        assert_eq!(
            split_command_line(r#"cmd /c start "" "C:\\Apps\\x.lnk""#),
            ["cmd", "/c", "start", "", r"C:\Apps\x.lnk"]
        );
        assert_eq!(split_command_line(r#"env WINEPREFIX="/home/u/.wine" wine"#), ["env", "WINEPREFIX=/home/u/.wine", "wine"]);
        assert!(split_command_line("   ").is_empty());
    }

    #[test]
    fn ascii_shorter_than_limit_is_unchanged() {
        assert_eq!(truncate_bytes("hello", 20), "hello");
    }

    #[test]
    fn ascii_longer_than_limit_is_cut() {
        assert_eq!(truncate_bytes("hello world", 5), "hello");
    }

    #[test]
    fn exact_length_is_unchanged() {
        assert_eq!(truncate_bytes("hello", 5), "hello");
    }

    #[test]
    fn the_runtime_dir_exists_and_is_not_shared_tmp_when_a_private_one_is_available() {
        let dir = runtime_dir();
        assert!(dir.is_dir(), "{}", dir.display());
        if std::env::var_os("XDG_RUNTIME_DIR").is_some() || std::env::var_os("HOME").is_some() {
            assert_ne!(dir, std::env::temp_dir());
        }
    }

    #[test]
    fn empty_string() {
        assert_eq!(truncate_bytes("", 10), "");
        assert_eq!(truncate_bytes("", 0), "");
    }

    /// The case that panicked: byte 20 falls inside a 3-byte character.
    #[test]
    fn does_not_split_multibyte_character() {
        let s = "aaaaaaaaaaaaaaaaaaa日本語more";
        let out = truncate_bytes(s, 20);
        assert_eq!(out, "aaaaaaaaaaaaaaaaaaa");
        assert!(out.len() <= 20);
    }

    /// Whisper's curly apostrophe is 3 bytes and shows up constantly.
    #[test]
    fn handles_curly_apostrophe_at_boundary() {
        let s = "that\u{2019}s the clipboard contents here";
        for limit in 0..s.len() + 4 {
            let out = truncate_bytes(s, limit);
            assert!(out.len() <= limit.min(s.len()));
            assert!(s.starts_with(out));
        }
    }

    /// Every limit over a string that is entirely multi-byte.
    #[test]
    fn every_limit_is_safe_for_multibyte_text() {
        for s in ["日本語", "ééé", "café — naïve…", "🙂🙂🙂"] {
            for limit in 0..s.len() + 4 {
                let out = truncate_bytes(s, limit);
                assert!(s.starts_with(out), "{:?} limit {}", s, limit);
            }
        }
    }

    #[test]
    fn zero_limit_yields_empty() {
        assert_eq!(truncate_bytes("日本語", 0), "");
    }

    // -----------------------------------------------------------------
    // supervise
    // -----------------------------------------------------------------

    use crate::event_bus::EventBus;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::Arc;

    /// The core guarantee: a panicking subsystem comes back.
    #[tokio::test]
    async fn supervise_restarts_a_panicking_subsystem() {
        let bus = Arc::new(EventBus::new());
        let attempts = Arc::new(AtomicU32::new(0));
        let attempts_for_factory = Arc::clone(&attempts);

        let handle = supervise("TestSubsystem", Arc::clone(&bus), move || {
            let attempts = Arc::clone(&attempts_for_factory);
            async move {
                let n = attempts.fetch_add(1, Ordering::SeqCst);
                if n < 2 {
                    panic!("simulated subsystem panic #{}", n);
                }
                // Third attempt succeeds and returns cleanly.
            }
        });

        handle.await.expect("supervisor itself must never panic");
        assert_eq!(
            attempts.load(Ordering::SeqCst),
            3,
            "should have run 3 times: two panics plus one clean run"
        );
    }

    /// A subsystem that panics every time must eventually be given up on,
    /// rather than spinning forever.
    #[tokio::test]
    async fn supervise_gives_up_after_the_restart_limit() {
        let bus = Arc::new(EventBus::new());
        let attempts = Arc::new(AtomicU32::new(0));
        let attempts_for_factory = Arc::clone(&attempts);

        let handle = supervise("AlwaysPanics", Arc::clone(&bus), move || {
            let attempts = Arc::clone(&attempts_for_factory);
            async move {
                attempts.fetch_add(1, Ordering::SeqCst);
                panic!("always fails");
            }
        });

        handle.await.expect("supervisor itself must never panic");
        assert_eq!(attempts.load(Ordering::SeqCst), MAX_SUBSYSTEM_RESTARTS);
    }

    /// A clean return (the bus closing at shutdown) is not a restart.
    #[tokio::test]
    async fn supervise_does_not_restart_a_clean_exit() {
        let bus = Arc::new(EventBus::new());
        let attempts = Arc::new(AtomicU32::new(0));
        let attempts_for_factory = Arc::clone(&attempts);

        let handle = supervise("CleanExit", Arc::clone(&bus), move || {
            let attempts = Arc::clone(&attempts_for_factory);
            async move {
                attempts.fetch_add(1, Ordering::SeqCst);
            }
        });

        handle.await.expect("supervisor itself must never panic");
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
    }

    /// Panicking while the bus is already closed must not trigger a
    /// restart loop during shutdown.
    #[tokio::test]
    async fn supervise_does_not_restart_once_the_bus_is_closed() {
        let bus = Arc::new(EventBus::new());
        bus.close();
        let attempts = Arc::new(AtomicU32::new(0));
        let attempts_for_factory = Arc::clone(&attempts);

        let handle = supervise("ShuttingDown", Arc::clone(&bus), move || {
            let attempts = Arc::clone(&attempts_for_factory);
            async move {
                attempts.fetch_add(1, Ordering::SeqCst);
                panic!("panic on the way out");
            }
        });

        handle.await.expect("supervisor itself must never panic");
        assert_eq!(attempts.load(Ordering::SeqCst), 1, "must not restart");
    }
}