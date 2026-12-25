// mavis_core/src/safety/files.rs
// Files in the home folder: what each one is to its owner, and the Trash,
// the only way MAVIS deletes anything, so it can always be put back.
// Fixed rules, so the model can't argue a key into the Trash.
use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// Never trashed: what losing would lock them out or lose for good.
    Protected(&'static str),
    /// Settings and app data (a name starting with a dot): asked first.
    Hidden,
    /// Made again when needed, or fetched again.
    Removable(&'static str),
    Ordinary,
}

/// Where keys and passwords are kept, under the home folder.
const SECRETS: &[&str] = &[".ssh", ".gnupg", ".password-store", ".pki", ".local/share/keyrings"];

/// Files only a browser profile holds (saved logins, cookies, the browser's
/// own state), whatever the browser is called or wherever it keeps them.
const PROFILE_MARKS: &[&str] = &["key4.db", "logins.json", "cookies.sqlite", "Login Data", "Local State"];

fn marked(dir: &Path) -> bool {
    PROFILE_MARKS.iter().any(|m| dir.join(m).exists())
}

/// Whether `path` is inside a browser profile.
pub fn in_browser_profile(path: &Path, home: &Path) -> bool {
    path.ancestors().take_while(|a| a.starts_with(home) && *a != home).any(marked)
}

/// Whether `path` is in a browser profile, or holds one a few levels down.
fn browser_profile(path: &Path, home: &Path) -> bool {
    if in_browser_profile(path, home) {
        return true;
    }
    let mut left = vec![(path.to_path_buf(), 0)];
    let mut seen = 0;
    while let Some((dir, depth)) = left.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            seen += 1;
            if seen > 5_000 {
                return false;
            }
            let p = entry.path();
            if entry.file_type().is_ok_and(|t| t.is_dir()) && depth < 4 {
                if marked(&p) {
                    return true;
                }
                left.push((p, depth + 1));
            }
        }
    }
    false
}

/// Whether `path` holds a project with its history (a `.git` folder) a few
/// levels down: trashing that is asked about first.
pub fn holds_repository(path: &Path) -> bool {
    let mut left = vec![(path.to_path_buf(), 0)];
    let mut seen = 0;
    while let Some((dir, depth)) = left.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            seen += 1;
            if seen > 5_000 {
                return false;
            }
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                if entry.file_name() == ".git" {
                    return true;
                }
                if depth < 4 {
                    left.push((entry.path(), depth + 1));
                }
            }
        }
    }
    false
}

/// Folders that are build output or caches wherever they are.
const REBUILT: &[&str] = &["target", "node_modules", "__pycache__", ".venv", "venv", ".pytest_cache", ".mypy_cache", ".ruff_cache", ".gradle", ".next"];

/// Downloads that can be fetched again.
const INSTALLERS: &[&str] = &[".iso", ".zip", ".tar.gz", ".tgz", ".tar.xz", ".tar.zst", ".deb", ".rpm", ".appimage", ".exe", ".msi", ".dmg", ".pkg.tar.zst"];

/// MAVIS's own data folder: its memory, and its backups unless they're kept elsewhere.
fn own_memory() -> Option<PathBuf> {
    Some(super::risk::resolved(&crate::memory::backup::data_dir()))
}

pub fn classify(path: &Path, home: &Path) -> Kind {
    let Ok(rel) = path.strip_prefix(home) else { return Kind::Ordinary };
    let parts: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().to_string()).collect();
    let name = parts.last().cloned().unwrap_or_default().to_lowercase();

    if SECRETS.iter().any(|s| rel.starts_with(s) || Path::new(s).starts_with(rel)) {
        return Kind::Protected("it holds keys or passwords");
    }
    if browser_profile(path, home) {
        return Kind::Protected("it holds a browser profile, with saved logins and cookies");
    }
    if own_memory().is_some_and(|m| path.starts_with(&m) || m.starts_with(path)) {
        return Kind::Protected("it's MAVIS's own memory");
    }
    if rel == Path::new(".config/mavis/backup-passphrase") {
        return Kind::Protected("it holds the backup passphrase");
    }
    if crate::memory::backup::is_backup(&name) {
        return Kind::Protected("it's a backup of MAVIS's memory");
    }
    if parts.iter().any(|p| p == ".git") {
        return Kind::Protected("it's a project's history");
    }

    if parts.first().is_some_and(|p| p == ".cache") && parts.len() > 1 {
        return Kind::Removable("a cache, made again when it's needed");
    }
    if parts.iter().any(|p| REBUILT.contains(&p.as_str())) {
        return Kind::Removable("build output or a cache, made again when it's needed");
    }
    if parts.first().is_some_and(|p| p == "Downloads") && INSTALLERS.iter().any(|e| name.ends_with(e)) {
        return Kind::Removable("a download that can be fetched again");
    }
    if name.ends_with(".log") {
        return Kind::Removable("a log");
    }
    if parts.iter().any(|p| p.starts_with('.')) {
        return Kind::Hidden;
    }
    Kind::Ordinary
}

/// Removable things under `root`, biggest first, for "free up some space":
/// found, never trashed here.
pub fn removable_in(root: &Path, home: &Path, limit: usize) -> Vec<(PathBuf, u64, &'static str)> {
    let mut found = Vec::new();
    let mut left = vec![(root.to_path_buf(), 0)];
    while let Some((dir, depth)) = left.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = path.symlink_metadata() else { continue };
            match classify(&path, home) {
                Kind::Removable(why) => {
                    let (_, bytes, _) = super::files::measure(&path);
                    found.push((path, bytes, why));
                }
                Kind::Protected(_) => {}
                _ if meta.is_dir() && depth < 5 => left.push((path, depth + 1)),
                _ => {}
            }
        }
    }
    found.sort_by_key(|f| std::cmp::Reverse(f.1));
    found.truncate(limit);
    found
}

// The Trash (the freedesktop.org layout).

/// Counting stops here; a bigger folder is said to hold "over" this.
const COUNT_CAP: u64 = 20_000;

/// The home Trash: $XDG_DATA_HOME/Trash, or ~/.local/share/Trash.
pub fn trash_dir(home: &Path) -> PathBuf {
    match std::env::var_os("XDG_DATA_HOME").map(PathBuf::from) {
        Some(data) if data.is_absolute() && data.starts_with(home) => data.join("Trash"),
        _ => home.join(".local/share/Trash"),
    }
}

/// The path the model named, as it is on disk. "~", "$HOME" and relative
/// paths start at the home folder. The last part isn't followed if it's a
/// link: the link goes to the Trash, not what it points to.
pub fn target(path: &str, home: &Path) -> Result<PathBuf, String> {
    let path = path.trim().trim_matches(|c| c == '\'' || c == '"');
    let named = if path == "~" || path == "$HOME" {
        home.to_path_buf()
    } else if let Some(rest) = ["~/", "$HOME/", "${HOME}/"].iter().find_map(|p| path.strip_prefix(p)) {
        home.join(rest)
    } else if path.contains('$') || path.is_empty() {
        return Err(format!("{} isn't a plain path", path));
    } else {
        home.join(path)
    };
    let name = named.file_name().map(|n| n.to_os_string());
    match (named.parent(), name) {
        (Some(parent), Some(name)) => Ok(super::risk::resolved(parent).join(name)),
        _ => Ok(super::risk::resolved(&named)),
    }
}

/// Why `path` can't go to the Trash, if it can't.
pub fn refused(path: &Path, home: &Path, mounts: &[PathBuf]) -> Option<String> {
    let home = super::risk::resolved(home);
    let shown = path.display();
    if path.symlink_metadata().is_err() {
        return Some(format!("{} doesn't exist", shown));
    }
    if !path.starts_with(&home) || !super::risk::changeable(path, &home, mounts) {
        return Some(format!("{} is outside their home folder or on another drive", shown));
    }
    if path == home || home.starts_with(path) {
        return Some("that's their whole home folder".into());
    }
    if path.starts_with(trash_dir(&home)) || trash_dir(&home).starts_with(path) {
        return Some("that's the Trash itself; emptying it is theirs to do".into());
    }
    None
}

/// How many files `path` holds and their size, without following links.
/// The bool is true when counting stopped at the cap.
pub fn measure(path: &Path) -> (u64, u64, bool) {
    let (mut files, mut bytes) = (0u64, 0u64);
    let mut left = vec![path.to_path_buf()];
    while let Some(next) = left.pop() {
        let Ok(meta) = next.symlink_metadata() else { continue };
        if meta.is_dir() {
            if let Ok(entries) = std::fs::read_dir(&next) {
                left.extend(entries.flatten().map(|e| e.path()));
            }
        } else {
            files += 1;
            bytes += meta.len();
        }
        if files >= COUNT_CAP {
            return (files, bytes, true);
        }
    }
    (files, bytes, false)
}

fn size(bytes: u64) -> String {
    match bytes {
        b if b >= 1 << 30 => format!("{:.1} GB", b as f64 / (1u64 << 30) as f64),
        b if b >= 1 << 20 => format!("{:.1} MB", b as f64 / (1u64 << 20) as f64),
        b if b >= 1 << 10 => format!("{} KB", b >> 10),
        b => format!("{} bytes", b),
    }
}

/// What would go, for the bubble: the item itself, or what a folder holds
/// at its top level, each with its size, folders first, at most `limit`.
pub fn listing(path: &Path, home: &Path, limit: usize) -> Vec<(String, String)> {
    let shown = |p: &Path| match p.strip_prefix(home) {
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => p.display().to_string(),
    };
    let entry = |p: &Path| {
        let (_, bytes, capped) = measure(p);
        let slash = if p.symlink_metadata().is_ok_and(|m| m.is_dir()) { "/" } else { "" };
        (format!("{}{}", shown(p), slash), format!("{}{}", if capped { "over " } else { "" }, size(bytes)))
    };
    if !path.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        return vec![entry(path)];
    }
    let mut children: Vec<PathBuf> = std::fs::read_dir(path).map(|d| d.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    children.sort_by_key(|p| (!p.symlink_metadata().is_ok_and(|m| m.is_dir()), p.file_name().map(|n| n.to_ascii_lowercase())));
    let more = children.len().saturating_sub(limit);
    let mut items: Vec<_> = children.iter().take(limit).map(|p| entry(p)).collect();
    if children.is_empty() {
        items.push((format!("{}/", shown(path)), "empty".into()));
    }
    if more > 0 {
        items.push((format!("and {} more", more), String::new()));
    }
    items
}

/// "3 files, 1.2 MB", for the question.
pub fn describe(path: &Path) -> String {
    let (files, bytes, capped) = measure(path);
    let size = size(bytes);
    match (files, capped) {
        (_, true) => format!("holds over {} files ({} counted so far)", COUNT_CAP, size),
        (1, _) if path.symlink_metadata().is_ok_and(|m| !m.is_dir()) => format!("is {}", size),
        (1, _) => format!("holds 1 file, {}", size),
        (n, _) => format!("holds {} files, {}", n, size),
    }
}

/// Something moved to the Trash: where it was, and where it went.
#[derive(Clone, Debug)]
pub struct Trashed {
    pub from: PathBuf,
    pub file: PathBuf,
    pub info: PathBuf,
}

/// Move `path` into the Trash. The info file is written first, as the
/// spec asks, so a crash in between leaves nothing unaccounted for.
pub fn move_to_trash(path: &Path, home: &Path, mounts: &[PathBuf]) -> Result<Trashed> {
    if let Some(why) = refused(path, home, mounts) {
        bail!("{}", why);
    }
    let trash = trash_dir(&super::risk::resolved(home));
    let (files, infos) = (trash.join("files"), trash.join("info"));
    std::fs::create_dir_all(&files).context("making the Trash")?;
    std::fs::create_dir_all(&infos).context("making the Trash")?;
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "item".into());

    // A free name: "notes", then "notes.2", "notes.3", ...
    let mut n = 1;
    let (file, info, mut written) = loop {
        let try_name = if n == 1 { name.clone() } else { format!("{}.{}", name, n) };
        let info = infos.join(format!("{}.trashinfo", try_name));
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&info) {
            Ok(f) => break (files.join(&try_name), info, f),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => n += 1,
            Err(e) => return Err(e).context("writing the Trash note"),
        }
    };
    let when = chrono::Local::now().format("%Y-%m-%dT%H:%M:%S");
    use std::io::Write;
    writeln!(written, "[Trash Info]\nPath={}\nDeletionDate={}", encoded(path), when).context("writing the Trash note")?;
    drop(written);

    if file.symlink_metadata().is_ok() {
        let _ = std::fs::remove_file(&info);
        bail!("the Trash already has {}", file.display());
    }
    if let Err(e) = std::fs::rename(path, &file) {
        let _ = std::fs::remove_file(&info);
        // Another drive: it would have to be copied and then deleted.
        if e.raw_os_error() == Some(18) {
            bail!("{} is on another drive than the Trash", path.display());
        }
        return Err(e).context("moving it to the Trash");
    }
    Ok(Trashed { from: path.to_path_buf(), file, info })
}

/// Put a trashed item back where it was, unless something is there now.
pub fn restore(item: &Trashed) -> Result<()> {
    if item.from.symlink_metadata().is_ok() {
        bail!("{} exists again, so it wasn't put back over it", item.from.display());
    }
    if item.file.symlink_metadata().is_err() {
        bail!("it's no longer in the Trash");
    }
    if let Some(parent) = item.from.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::rename(&item.file, &item.from).context("putting it back")?;
    let _ = std::fs::remove_file(&item.info);
    Ok(())
}

/// A path for the info file: percent-encoded, '/' kept.
fn encoded(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut out = String::new();
    for &b in path.as_os_str().as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home(tag: &str) -> PathBuf {
        let home = std::env::temp_dir().join(format!("mavis-files-{}-{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        super::super::risk::resolved(&home)
    }

    /// Its memory backups and their passphrase are never moved, overwritten
    /// or trashed, wherever the backup folder is.
    #[test]
    fn memory_backups_and_their_passphrase_are_protected() {
        let home = home("backups");
        let elsewhere = home.join("Backups/mavis-memory-2026-01-01-0900.backup");
        assert!(matches!(classify(&elsewhere, &home), Kind::Protected(_)));
        assert!(matches!(classify(&home.join(".config/mavis/backup-passphrase"), &home), Kind::Protected(_)));
        assert!(!matches!(classify(&home.join("Backups/alpha.txt"), &home), Kind::Protected(_)));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn each_kind_of_file_is_known() {
        let home = home("kinds");
        let at = |p: &str| classify(&home.join(p), &home);
        assert!(matches!(at(".ssh/id_ed25519"), Kind::Protected(_)));
        assert!(matches!(at(".local"), Kind::Protected(_)), "it holds the keyrings");
        assert!(matches!(at("Projects/alpha/.git"), Kind::Protected(_)));
        assert_eq!(at(".cache/yay"), Kind::Removable("a cache, made again when it's needed"));
        assert!(matches!(at("Projects/alpha/target"), Kind::Removable(_)));
        assert!(matches!(at("Downloads/beta.iso"), Kind::Removable(_)));
        assert_eq!(at(".config/niri"), Kind::Hidden);
        assert_eq!(at(".bashrc"), Kind::Hidden);
        assert_eq!(at("Projects/alpha/.env"), Kind::Hidden);
        assert_eq!(at("Documents/thesis.odt"), Kind::Ordinary);
        assert_eq!(at("Projects/alpha"), Kind::Ordinary);
        let _ = std::fs::remove_dir_all(&home);
    }

    /// A browser profile is known by what's in it, not the browser's name:
    /// wherever it lives, it and the folders holding it are protected.
    #[test]
    fn browser_profiles_are_known_by_their_contents() {
        let home = home("profiles");
        let profile = home.join(".config/alphabrowser/x1y2.default");
        std::fs::create_dir_all(&profile).unwrap();
        std::fs::write(profile.join("key4.db"), "").unwrap();
        let chromium = home.join(".config/betabrowser/Default");
        std::fs::create_dir_all(&chromium).unwrap();
        std::fs::write(home.join(".config/betabrowser/Local State"), "{}").unwrap();
        std::fs::create_dir_all(home.join(".config/gamma")).unwrap();
        let at = |p: &str| classify(&home.join(p), &home);
        assert!(matches!(at(".config/alphabrowser/x1y2.default/sessionstore.jsonlz4"), Kind::Protected(_)));
        assert!(matches!(at(".config/alphabrowser"), Kind::Protected(_)), "it holds one");
        assert!(matches!(at(".config/betabrowser/Default"), Kind::Protected(_)));
        assert!(matches!(at(".config"), Kind::Protected(_)));
        assert_eq!(at(".config/gamma"), Kind::Hidden);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn space_is_found_in_what_comes_back() {
        let home = home("space");
        std::fs::create_dir_all(home.join("Projects/alpha/target/debug")).unwrap();
        std::fs::write(home.join("Projects/alpha/target/debug/big"), vec![0u8; 4096]).unwrap();
        std::fs::write(home.join("Projects/alpha/main.rs"), "fn main() {}").unwrap();
        std::fs::create_dir_all(home.join(".ssh")).unwrap();
        let found = removable_in(&home, &home, 10);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].0.clone(), found[0].1), (home.join("Projects/alpha/target"), 4096));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_trashed_folder_can_be_put_back() {
        let home = home("back");
        let project = home.join("alpha project");
        std::fs::create_dir_all(project.join("src")).unwrap();
        std::fs::write(project.join("src/main.rs"), "fn main() {}").unwrap();
        let mounts = vec![PathBuf::from("/")];

        assert_eq!(describe(&project), "holds 1 file, 12 bytes");
        let item = move_to_trash(&project, &home, &mounts).unwrap();
        assert!(!project.exists() && item.file.join("src/main.rs").exists());
        let info = std::fs::read_to_string(&item.info).unwrap();
        assert!(info.starts_with("[Trash Info]\nPath=") && info.contains("alpha%20project\nDeletionDate="), "{}", info);

        // A second one of the same name gets a name of its own.
        std::fs::create_dir_all(&project).unwrap();
        let second = move_to_trash(&project, &home, &mounts).unwrap();
        assert!(second.file.ends_with("alpha project.2"));
        restore(&second).unwrap();
        assert!(restore(&item).is_err(), "not over what's there now");
        std::fs::remove_dir(&project).unwrap();
        restore(&item).unwrap();
        assert_eq!(std::fs::read_to_string(project.join("src/main.rs")).unwrap(), "fn main() {}");
        assert!(!item.info.exists());
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_bubble_lists_what_a_folder_holds() {
        let home = home("listing");
        std::fs::create_dir_all(home.join("old/logs")).unwrap();
        std::fs::write(home.join("old/logs/a.log"), "alpha").unwrap();
        std::fs::write(home.join("old/b.txt"), "beta").unwrap();
        assert_eq!(
            listing(&home.join("old"), &home, 10),
            [("~/old/logs/".to_string(), "5 bytes".to_string()), ("~/old/b.txt".to_string(), "4 bytes".to_string())]
        );
        assert_eq!(listing(&home.join("old"), &home, 1)[1].0, "and 1 more");
        assert_eq!(listing(&home.join("old/b.txt"), &home, 10), [("~/old/b.txt".to_string(), "4 bytes".to_string())]);
        let _ = std::fs::remove_dir_all(&home);
    }

    /// Only things in the home folder go: never the home folder itself,
    /// the Trash, a drive mounted inside it, or what a link points to.
    #[test]
    fn only_the_home_folder_is_trashed() {
        let home = home("refused");
        std::fs::create_dir_all(home.join("usb/files")).unwrap();
        std::os::unix::fs::symlink("/run", home.join("away")).unwrap();
        let mounts = vec![PathBuf::from("/"), home.join("usb")];
        let refused = |p: &str| refused(&target(p, &home).unwrap(), &home, &mounts);

        assert!(refused("/run/timeshift/1/backup/@").is_some());
        assert!(refused("~").is_some());
        assert!(refused("..").is_some());
        assert!(refused("usb/files").is_some());
        assert!(refused("away/user").is_some(), "through the link");
        assert!(refused("~/missing").is_some());
        std::fs::create_dir_all(home.join(".local/share/Trash/files")).unwrap();
        assert!(refused("~/.local/share/Trash/files").is_some());
        assert!(refused("~/.local/share").is_some(), "it holds the Trash");
        assert!(target("$XDG_DATA_HOME/x", &home).is_err());

        // The link itself may go; what it points to stays.
        assert_eq!(refused("away"), None);
        let item = move_to_trash(&target("away", &home).unwrap(), &home, &mounts).unwrap();
        assert!(Path::new("/run").exists() && item.file.symlink_metadata().unwrap().file_type().is_symlink());
        let _ = std::fs::remove_dir_all(&home);
    }
}