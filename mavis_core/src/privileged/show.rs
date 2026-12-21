// mavis_core/src/privileged/show.rs
//! Changes to packages and snapshots are shown in a terminal as they run:
//! the exact command and everything it prints, so it's plain what was
//! installed, removed or updated. MAVIS writes the output to a file only
//! the user can read; `mavis-root --show <file>` prints it as it grows.

use std::io::{BufRead, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Where the installer puts mavis-root, which also shows the output.
pub const PROGRAM: &str = "/usr/local/lib/mavis/mavis-root";

/// How long the terminal has to open before nothing runs.
pub const OPEN_WAIT: Duration = Duration::from_secs(15);

/// A terminal's own command (from its desktop entry), made to run `run`.
/// Terminals differ only in how they take a command to run.
pub fn terminal_command(terminal: &[String], run: &[String]) -> Vec<String> {
    let program = terminal.first().map(|p| p.rsplit('/').next().unwrap_or(p).to_string()).unwrap_or_default();
    let mut argv = terminal.to_vec();
    match program.as_str() {
        "gnome-terminal" | "kgx" | "gnome-console" | "ptyxis" => argv.push("--".into()),
        "wezterm" => argv.extend(["start".to_string(), "--".to_string()]),
        "xfce4-terminal" | "terminator" => argv.push("-x".into()),
        // These take the command as it is.
        "kitty" | "foot" | "xdg-terminal-exec" => {}
        _ => argv.push("-e".into()),
    }
    argv.extend(run.iter().cloned());
    argv
}

/// A new file for one operation's output, in the user's runtime folder.
pub fn new_log() -> std::io::Result<PathBuf> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    let base = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let dir = base.join("mavis");
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir)?;
    let log = dir.join(format!("root-{}.log", uuid::Uuid::new_v4()));
    std::fs::OpenOptions::new().create_new(true).write(true).mode(0o600).open(&log)?;
    Ok(log)
}

/// Made by the viewer when it starts: the terminal really opened.
pub fn seen_path(log: &Path) -> PathBuf {
    log.with_extension("seen")
}

/// Made by MAVIS when the operation has finished.
pub fn done_path(log: &Path) -> PathBuf {
    log.with_extension("done")
}

/// Output from root is printed without control characters, so it can't
/// move the cursor, retitle the window or hide a line.
pub fn clean(text: &str) -> String {
    text.chars().filter(|c| !c.is_control() || *c == '\n' || *c == '\t').collect()
}

/// Print the file as it grows, until MAVIS marks it done; then wait for
/// Enter, and tidy up.
pub fn view(log: &Path) -> std::io::Result<()> {
    let start = Instant::now();
    let mut file = loop {
        match std::fs::File::open(log) {
            Ok(file) => break file,
            Err(_) if start.elapsed() < OPEN_WAIT => std::thread::sleep(Duration::from_millis(100)),
            Err(e) => return Err(e),
        }
    };
    std::fs::write(seen_path(log), b"")?;
    let mut out = std::io::stdout();
    let mut offset = 0u64;
    loop {
        let finished = done_path(log).exists();
        let mut new = Vec::new();
        file.seek(SeekFrom::Start(offset))?;
        file.read_to_end(&mut new)?;
        offset += new.len() as u64;
        if !new.is_empty() {
            out.write_all(clean(&String::from_utf8_lossy(&new)).as_bytes())?;
            out.flush()?;
        }
        // Done was seen before this read, so nothing is left behind.
        if finished {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    print!("\nPress Enter to close this window.");
    out.flush()?;
    let _ = std::io::stdin().lock().read_line(&mut String::new());
    for path in [log.to_path_buf(), seen_path(log), done_path(log)] {
        let _ = std::fs::remove_file(path);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    /// Each terminal is given the command the way it takes one.
    #[test]
    fn each_terminal_takes_the_command_its_way() {
        let run = words(&["/usr/local/lib/mavis/mavis-root", "--show", "/run/user/1000/mavis/root-a.log"]);
        assert_eq!(terminal_command(&words(&["kitty"]), &run)[1], "/usr/local/lib/mavis/mavis-root");
        assert_eq!(terminal_command(&words(&["/usr/bin/gnome-terminal"]), &run)[1], "--");
        assert_eq!(terminal_command(&words(&["wezterm"]), &run)[1..3], words(&["start", "--"]));
        assert_eq!(terminal_command(&words(&["alacritty"]), &run)[1], "-e");
        assert_eq!(terminal_command(&words(&["flatpak", "run", "org.alpha.Term"]), &run)[3], "-e");
    }

    /// Escape sequences from a command's output never reach the terminal.
    #[test]
    fn output_is_shown_without_control_characters() {
        assert_eq!(clean("alpha\x1b]0;beta\x07 installed\r\n\tgamma"), "alpha]0;beta installed\n\tgamma");
    }
}