// mavis_core/src/safety/trash.rs
// The only way MAVIS deletes anything: a move to the desktop's Trash
// (the freedesktop.org layout), so it can always be put back.
use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};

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
        let home = std::env::temp_dir().join(format!("mavis-trash-{}-{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        super::super::risk::resolved(&home)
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