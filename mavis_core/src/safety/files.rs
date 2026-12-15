// mavis_core/src/safety/files.rs
// What a file is to its owner: never to be trashed, important, safely
// removable, or ordinary. Fixed rules, so the model can't argue a key or a
// project with unpushed work into the Trash.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// Never trashed: what losing would lock them out or lose for good.
    Protected(&'static str),
    /// Trashed only on a clear yes, with the reason in the question.
    Important(String),
    /// Made again when needed, or fetched again.
    Removable(&'static str),
    Ordinary,
}

/// Keys, passwords and browser profiles, under the home folder.
const SECRETS: &[&str] = &[
    ".ssh", ".gnupg", ".password-store", ".pki", ".local/share/keyrings", ".mozilla", ".librewolf", ".zen",
    ".config/google-chrome", ".config/chromium", ".config/BraveSoftware", ".config/vivaldi", ".config/microsoft-edge",
];

/// Folders that are build output or caches wherever they are.
const REBUILT: &[&str] = &["target", "node_modules", "__pycache__", ".venv", "venv", ".pytest_cache", ".mypy_cache", ".ruff_cache", ".gradle", ".next"];

/// Downloads that can be fetched again.
const INSTALLERS: &[&str] = &[".iso", ".zip", ".tar.gz", ".tgz", ".tar.xz", ".tar.zst", ".deb", ".rpm", ".appimage", ".exe", ".msi", ".dmg", ".pkg.tar.zst"];

/// Folders whose contents people keep.
const KEPT: &[&str] = &["Documents", "Pictures", "Videos", "Music", "Desktop", "Projects"];

/// Changed this recently, it's still in use.
const RECENT: Duration = Duration::from_secs(7 * 24 * 3600);

/// MAVIS's own memory, beside the core it runs from.
fn own_memory() -> Option<PathBuf> {
    std::env::current_dir().ok().map(|d| super::risk::resolved(&d.join("../memory")))
}

pub fn classify(path: &Path, home: &Path) -> Kind {
    let Ok(rel) = path.strip_prefix(home) else { return Kind::Ordinary };
    let parts: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().to_string()).collect();
    let name = parts.last().cloned().unwrap_or_default().to_lowercase();

    if SECRETS.iter().any(|s| rel.starts_with(s) || Path::new(s).starts_with(rel)) {
        return Kind::Protected("it holds keys, passwords or a browser profile");
    }
    if own_memory().is_some_and(|m| path.starts_with(&m) || m.starts_with(path)) {
        return Kind::Protected("it's MAVIS's own memory");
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

    if let Some(why) = unpushed(path) {
        return Kind::Important(why);
    }
    if parts.first().is_some_and(|p| p.starts_with('.')) {
        return Kind::Important("it's settings or app data".into());
    }
    if let Some(folder) = parts.first().filter(|p| KEPT.contains(&p.as_str())) {
        return Kind::Important(format!("it's in {}", folder));
    }
    let recent = path.symlink_metadata().ok().and_then(|m| m.modified().ok()).and_then(|t| SystemTime::now().duration_since(t).ok());
    if recent.is_some_and(|age| age < RECENT) {
        return Kind::Important("it was changed in the last week".into());
    }
    Kind::Ordinary
}

/// For a git project: why its work would be lost, if any would be.
fn unpushed(path: &Path) -> Option<String> {
    if !path.join(".git").exists() {
        return None;
    }
    let out = std::process::Command::new("git").arg("-C").arg(path).args(["status", "--porcelain", "--branch"]).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let mut lines = text.lines();
    let branch = lines.next().unwrap_or_default();
    let changed = lines.count();
    if changed > 0 {
        Some(format!("it's a project with {} change{} not committed", changed, if changed == 1 { "" } else { "s" }))
    } else if branch.contains("[ahead") {
        Some("it's a project with commits that aren't pushed".into())
    } else if !branch.contains("...") {
        Some("it's a project that isn't pushed anywhere".into())
    } else {
        None
    }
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
                    let (_, bytes, _) = super::trash::measure(&path);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn home(tag: &str) -> PathBuf {
        let home = std::env::temp_dir().join(format!("mavis-files-{}-{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        super::super::risk::resolved(&home)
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
        assert!(matches!(at("Documents/thesis.odt"), Kind::Important(_)));
        assert!(matches!(at(".config/niri"), Kind::Important(_)));
        let _ = std::fs::remove_dir_all(&home);
    }

    /// A project with work only on this computer is important; once it's
    /// all pushed, it's not.
    #[test]
    fn a_project_with_unpushed_work_is_important() {
        let home = home("git");
        let project = home.join("alpha");
        std::fs::create_dir_all(&project).unwrap();
        let git = |args: &[&str]| {
            std::process::Command::new("git").arg("-C").arg(&project).args(args).output().unwrap();
        };
        git(&["init", "-q"]);
        std::fs::write(project.join("a.txt"), "alpha").unwrap();
        assert_eq!(classify(&project, &home), Kind::Important("it's a project with 1 change not committed".into()));
        git(&["add", "."]);
        git(&["-c", "user.name=a", "-c", "user.email=a@x.test", "commit", "-qm", "alpha"]);
        assert_eq!(classify(&project, &home), Kind::Important("it's a project that isn't pushed anywhere".into()));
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
}