// mavis_core/src/power.rs
//! MAVIS's power key: one key starts MAVIS when it's off and closes it when
//! it's on, like a power button. `mavis-key` (src/bin/mavis-key.rs) runs
//! from login and listens for it; this is the key itself and what a press
//! does. The Copilot key on Linux and Windows, which few people use
//! otherwise and no window manager binds; Control+Option+Q on macOS.
//! `[keys] power` in settings.toml changes it.

use anyhow::{bail, Result};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[cfg(target_os = "macos")]
pub const DEFAULT: &str = "Control+Option+Q";
#[cfg(not(target_os = "macos"))]
pub const DEFAULT: &str = "Copilot";

/// The Copilot key has no key of its own: it sends Super+Shift+F23 as one
/// tap. Its evdev code is F23's (193); X11 adds 8.
const COPILOT_X11_KEYCODE: u8 = 201;

/// A key with its modifiers.
#[derive(Debug, Clone, PartialEq)]
pub struct Key {
    pub super_key: bool,
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    /// A letter or digit in upper case, F1 to F24, or COPILOT.
    pub key: String,
}

impl Key {
    pub fn parse(text: &str) -> Result<Key> {
        let mut key = Key { super_key: false, shift: false, ctrl: false, alt: false, key: String::new() };
        for part in text.split('+').map(str::trim) {
            match part.to_lowercase().as_str() {
                "super" | "logo" | "win" | "windows" | "meta" | "mod" | "cmd" | "command" => key.super_key = true,
                "shift" => key.shift = true,
                "ctrl" | "control" => key.ctrl = true,
                "alt" | "option" | "opt" => key.alt = true,
                _ if !key.key.is_empty() => bail!("\"{}\" has two keys; one key and its modifiers", text),
                name => key.key = name.to_uppercase(),
            }
        }
        // A tap, so nothing can be held with it: the key alone.
        if key.key == "COPILOT" {
            if key.super_key || key.shift || key.ctrl || key.alt {
                bail!("\"{}\": the Copilot key is a single tap, so it can't be combined", text);
            }
            return Ok(Key { super_key: true, shift: true, ctrl: false, alt: false, key: key.key });
        }
        let fine = match key.key.as_str() {
            k if k.len() == 1 => k.chars().all(|c| c.is_ascii_alphanumeric()),
            k => k.strip_prefix('F').and_then(|n| n.parse::<u8>().ok()).is_some_and(|n| (1..=24).contains(&n)),
        };
        if !fine {
            bail!("\"{}\" needs a letter, a digit or F1 to F24", text);
        }
        if !(key.super_key || key.ctrl || key.alt) {
            bail!("\"{}\" needs Super, Ctrl or Alt, or it would be pressed while typing", text);
        }
        Ok(key)
    }

    /// The configured key, or the default when it's unset or mistyped.
    pub fn configured() -> (Key, Option<String>) {
        match crate::listen::setting("keys", "power") {
            Some(text) => match Key::parse(&text) {
                Ok(key) => (key, None),
                Err(e) => (Key::parse(DEFAULT).expect("default key"), Some(format!("{}; using {}", e, DEFAULT))),
            },
            None => (Key::parse(DEFAULT).expect("default key"), None),
        }
    }

    pub fn is_copilot(&self) -> bool {
        self.key == "COPILOT"
    }

    /// As `[keys] power` takes it, so it reads back the same.
    pub fn setting(&self) -> String {
        if self.is_copilot() {
            "Copilot".into()
        } else {
            self.to_string()
        }
    }

    /// As the desktop's shortcuts portal writes it: `SHIFT+LOGO+q`. The
    /// Copilot key's F23 reads as XF86Assistant (xkeyboard-config 2.44 on).
    pub fn portal_trigger(&self) -> String {
        if self.is_copilot() {
            return "SHIFT+LOGO+XF86Assistant".into();
        }
        let mut parts = Vec::new();
        for (on, name) in [(self.ctrl, "CTRL"), (self.alt, "ALT"), (self.shift, "SHIFT"), (self.super_key, "LOGO")] {
            if on {
                parts.push(name.to_string());
            }
        }
        parts.push(if self.key.len() == 1 { self.key.to_lowercase() } else { self.key.clone() });
        parts.join("+")
    }

    /// The Copilot key's X11 key code; other keys are found by their symbol.
    pub fn x11_keycode(&self) -> Option<u8> {
        self.is_copilot().then_some(COPILOT_X11_KEYCODE)
    }

    /// The X11 key symbol for the key.
    pub fn keysym(&self) -> u32 {
        match self.key.strip_prefix('F').and_then(|n| n.parse::<u32>().ok()) {
            Some(n) if self.key.len() > 1 => 0xffbe + n - 1,
            _ => self.key.to_lowercase().chars().next().map_or(0, |c| c as u32),
        }
    }
}

impl std::fmt::Display for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.is_copilot() {
            return write!(f, "the Copilot key");
        }
        let mut parts = Vec::new();
        for (on, name) in [(self.super_key, "Super"), (self.ctrl, "Ctrl"), (self.alt, "Alt"), (self.shift, "Shift")] {
            if on {
                parts.push(name);
            }
        }
        parts.push(&self.key);
        write!(f, "{}", parts.join("+"))
    }
}

/// The copy of MAVIS this program was built in (it lives in
/// `mavis_core/target/release`).
pub fn repository(exe: &Path) -> Option<PathBuf> {
    exe.ancestors().find(|dir| dir.join("mavis_core/Cargo.toml").is_file() && dir.join("scripts").is_dir()).map(Path::to_path_buf)
}

/// Whether MAVIS's core is running for this user.
#[cfg(target_os = "linux")]
pub fn running() -> bool {
    use std::os::unix::fs::MetadataExt;
    let me = std::fs::metadata("/proc/self").map(|m| m.uid()).ok();
    std::fs::read_dir("/proc").into_iter().flatten().flatten().any(|entry| {
        let path = entry.path();
        std::fs::read_to_string(path.join("comm")).is_ok_and(|c| c.trim_end() == "mavis_core")
            && std::fs::metadata(&path).ok().map(|m| m.uid()) == me
    })
}

#[cfg(not(target_os = "linux"))]
pub fn running() -> bool {
    false
}

/// One press: close MAVIS if it's running, start it if not. Says what happened.
#[cfg(unix)]
pub fn press(repo: Option<&Path>) -> String {
    if running() {
        close(repo)
    } else {
        start(repo)
    }
}

/// Closed as on Ctrl+C, memory saved; ended at once if it hasn't closed in 15 seconds.
#[cfg(unix)]
fn close(repo: Option<&Path>) -> String {
    use std::io::Write;
    if let Ok(mut socket) = std::os::unix::net::UnixStream::connect(crate::util::hotkey_socket()) {
        let _ = socket.write_all(b"quit\n");
    }
    let until = Instant::now() + Duration::from_secs(15);
    while Instant::now() < until {
        if !running() {
            return "Closed".into();
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    if let Some(stop) = repo.map(|r| r.join("scripts/stop_mavis.sh")).filter(|s| s.is_file()) {
        let _ = std::process::Command::new("bash").arg(stop).stdout(std::process::Stdio::null()).status();
    }
    "Closed (it wasn't responding)".into()
}

/// Started the way it was installed: the login service, the `mavis`
/// command, or else straight from this copy. Each in its own session, so it
/// outlives this program.
#[cfg(unix)]
fn start(repo: Option<&Path>) -> String {
    use std::process::{Command, Stdio};
    let home = dirs::home_dir().unwrap_or_default();
    let quiet = |mut c: Command| c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
    let started = if home.join(".config/systemd/user/mavis.service").is_file() {
        let mut c = Command::new("systemctl");
        c.args(["--user", "start", "mavis.service"]);
        quiet(c)
    } else if home.join(".local/bin/mavis").is_file() {
        let mut c = Command::new("setsid");
        c.arg("-f").arg(home.join(".local/bin/mavis"));
        quiet(c)
    } else if let Some(repo) = repo.filter(|r| r.join("mavis_core/target/release/mavis_core").is_file()) {
        let _ = std::fs::create_dir_all(repo.join("logs"));
        let mut c = Command::new("setsid");
        c.args(["-f", "sh", "-c", "cd \"$1/mavis_core\" && exec ./target/release/mavis_core >>\"$1/logs/mavis.log\" 2>&1", "mavis"]).arg(repo);
        let venv = repo.join(".venv/bin");
        if venv.join("python").is_file() {
            c.env("MAVIS_PYTHON_PATH", venv.join("python"));
            c.env("PATH", format!("{}:{}", venv.display(), std::env::var("PATH").unwrap_or_default()));
        }
        c.env("RUST_LOG", std::env::var("RUST_LOG").unwrap_or_else(|_| "info".into()));
        quiet(c)
    } else {
        return "Not built yet: run scripts/install.sh".into();
    };
    if started { "Starting".into() } else { "Couldn't start; the log says why".into() }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The key is read as written, in any case, and a key that would be
    /// pressed while typing is refused.
    #[test]
    fn the_power_key_is_read_as_written() {
        let key = Key::parse("Super+Shift+Q").unwrap();
        assert!(key.super_key && key.shift && !key.ctrl && !key.alt && key.key == "Q");
        assert_eq!(key.portal_trigger(), "SHIFT+LOGO+q");
        assert_eq!(key.keysym(), 'q' as u32);
        assert_eq!(key.to_string(), "Super+Shift+Q");
        let mac = Key::parse("control+option+q").unwrap();
        assert!(mac.ctrl && mac.alt && !mac.super_key);
        assert_eq!(Key::parse("Ctrl+Alt+F23").unwrap().keysym(), 0xffbe + 22);
        assert!(Key::parse("Shift+Q").is_err(), "typed all the time");
        assert!(Key::parse("Super+Q+W").is_err());
        assert!(Key::parse("Super+F25").is_err());
        assert!(Key::parse("Super+Shift").is_err());
    }

    /// The Copilot key is Super+Shift+F23 in one tap: taken alone, never
    /// with another key.
    #[test]
    fn the_copilot_key_is_taken_alone() {
        let key = Key::parse("copilot").unwrap();
        assert!(key.is_copilot() && key.super_key && key.shift);
        assert_eq!(key.portal_trigger(), "SHIFT+LOGO+XF86Assistant");
        assert_eq!(key.x11_keycode(), Some(201));
        assert_eq!(key.to_string(), "the Copilot key");
        assert!(Key::parse("Copilot+Q").is_err());
        assert_eq!(Key::parse(&key.setting()).unwrap(), key);
        let typed = Key::parse("alt+ctrl+m").unwrap();
        assert_eq!(Key::parse(&typed.setting()).unwrap(), typed);
        assert_eq!(Key::parse("Super+Shift+Q").unwrap().x11_keycode(), None);
        #[cfg(not(target_os = "macos"))]
        assert!(Key::parse(DEFAULT).unwrap().is_copilot());
    }

    /// The copy of MAVIS is found from where the program was built.
    #[test]
    fn the_repository_is_found_from_the_program() {
        let dir = std::env::temp_dir().join(format!("mavis_power_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("alpha/mavis_core/target/release")).unwrap();
        std::fs::create_dir_all(dir.join("alpha/scripts")).unwrap();
        std::fs::write(dir.join("alpha/mavis_core/Cargo.toml"), "").unwrap();
        let exe = dir.join("alpha/mavis_core/target/release/mavis-key");
        assert_eq!(repository(&exe), Some(dir.join("alpha")));
        assert_eq!(repository(&dir.join("beta/mavis-key")), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}