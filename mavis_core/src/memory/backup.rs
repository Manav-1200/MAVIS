// mavis_core/src/memory/backup.rs
//! Where MAVIS's memory lives, and its backups. Memory is kept in
//! `~/.local/share/mavis/memory`, outside the repository, so reinstalling
//! never touches it. Backups are one encrypted file each (gpg, a passphrase
//! from the system keyring), made on a schedule, the last few kept. A
//! backup file dropped in `~/.local/share/mavis/` is restored at start.

use anyhow::{bail, Context, Result};
use log::{info, warn};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Backups kept; older ones of MAVIS's own are deleted.
pub const KEPT: usize = 7;
const PREFIX: &str = "mavis-memory-";
const SUFFIX: &str = ".backup";

/// `$MAVIS_DATA_DIR`, else `$XDG_DATA_HOME/mavis`, else `~/.local/share/mavis`.
pub fn data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("MAVIS_DATA_DIR") {
        return PathBuf::from(dir);
    }
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|h| h.join(".local/share")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("mavis")
}

pub fn memory_dir() -> PathBuf {
    data_dir().join("memory")
}

/// Memory kept inside the repository by earlier versions (`MAVIS/memory/`)
/// is moved out once, when the new place has none yet.
pub fn move_from_repository(old: &Path, new: &Path) -> Result<usize> {
    let has_memory = |dir: &Path| dir.join("recall.db").exists() || dir.join("working_memory.json").exists();
    if !has_memory(old) || has_memory(new) {
        return Ok(0);
    }
    std::fs::create_dir_all(new)?;
    let mut moved = 0;
    for entry in std::fs::read_dir(old)?.flatten() {
        let name = entry.file_name();
        if name == ".gitkeep" {
            continue;
        }
        let to = new.join(&name);
        if std::fs::rename(entry.path(), &to).is_err() {
            // Another drive: copied, and the original left in place.
            copy_tree(&entry.path(), &to)?;
        }
        moved += 1;
    }
    Ok(moved)
}

fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    if from.is_dir() {
        std::fs::create_dir_all(to)?;
        for entry in std::fs::read_dir(from)?.flatten() {
            copy_tree(&entry.path(), &to.join(entry.file_name()))?;
        }
    } else {
        std::fs::copy(from, to)?;
    }
    Ok(())
}

/// How often backups are made: `[backup] every` in the settings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Every {
    Day,
    Week,
    Never,
}

impl Every {
    pub fn read(setting: Option<&str>) -> Self {
        match setting.map(|s| s.trim().to_lowercase()).as_deref() {
            Some("weekly") | Some("week") => Every::Week,
            Some("never") | Some("off") => Every::Never,
            _ => Every::Day,
        }
    }

    fn interval(self) -> Option<Duration> {
        match self {
            Every::Day => Some(Duration::from_secs(24 * 3600)),
            Every::Week => Some(Duration::from_secs(7 * 24 * 3600)),
            Every::Never => None,
        }
    }
}

/// The backup folder: `[backup] folder`, else `backups` in the data folder.
pub fn folder(setting: Option<&str>) -> PathBuf {
    match setting.map(str::trim).filter(|s| !s.is_empty()) {
        Some(path) if path.starts_with("~/") => dirs::home_dir().map(|h| h.join(&path[2..])).unwrap_or_else(|| PathBuf::from(path)),
        Some(path) => PathBuf::from(path),
        None => data_dir().join("backups"),
    }
}

/// MAVIS's own backups in a folder, newest first. Nothing else there counts.
pub fn backups_in(folder: &Path) -> Vec<PathBuf> {
    let mut found: Vec<(SystemTime, PathBuf)> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| ours(&e.file_name().to_string_lossy()))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    found.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
    found.into_iter().map(|(_, p)| p).collect()
}

fn ours(name: &str) -> bool {
    name.starts_with(PREFIX) && name.ends_with(SUFFIX)
}

/// A file name (lower case is fine) of one of MAVIS's backups.
pub fn is_backup(name: &str) -> bool {
    ours(&name.to_lowercase())
}

/// Whether a backup is due, from the newest one there.
pub fn due(folder: &Path, every: Every, now: SystemTime) -> bool {
    let Some(interval) = every.interval() else { return false };
    match backups_in(folder).first().and_then(|p| p.metadata().ok()?.modified().ok()) {
        Some(last) => now.duration_since(last).map_or(true, |age| age >= interval),
        None => true,
    }
}

/// The backups past the last `KEPT`, to delete.
pub fn surplus(folder: &Path) -> Vec<PathBuf> {
    backups_in(folder).into_iter().skip(KEPT).collect()
}

/// A copy of the memory folder, whole even while MAVIS writes to it: each
/// database through SQLite's own `VACUUM INTO`, the rest copied. The undo
/// copies and half-written files stay out.
pub fn snapshot(memory: &Path, into: &Path) -> Result<()> {
    std::fs::create_dir_all(into)?;
    for entry in std::fs::read_dir(memory)?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        if name.starts_with('.') || name.ends_with("-journal") || name.ends_with("-wal") || name.ends_with("-shm") || name.ends_with(".partial") {
            continue;
        }
        if path.is_dir() {
            continue;
        }
        if name.ends_with(".db") {
            let db = rusqlite::Connection::open(&path).with_context(|| format!("opening {}", name))?;
            db.execute("VACUUM INTO ?1", [into.join(&name).to_string_lossy().as_ref()]).with_context(|| format!("copying {}", name))?;
        } else {
            std::fs::copy(&path, into.join(&name))?;
        }
    }
    Ok(())
}

/// The backup passphrase: the system keyring's, else the file only the user
/// can read. None when no backup passphrase was set.
pub fn passphrase() -> Option<String> {
    let keyring = std::process::Command::new("secret-tool")
        .args(["lookup", "service", "mavis", "purpose", "backup"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output();
    if let Ok(out) = keyring {
        let found = String::from_utf8_lossy(&out.stdout).trim_end_matches('\n').to_string();
        if out.status.success() && !found.is_empty() {
            return Some(found);
        }
    }
    let file = dirs::home_dir()?.join(".config/mavis/backup-passphrase");
    std::fs::read_to_string(file).ok().map(|s| s.trim_end_matches('\n').to_string()).filter(|s| !s.is_empty())
}

fn run(program: &str, args: &[&str], input: Option<&str>) -> Result<()> {
    run_for(program, args, input, None)
}

/// As `run`, given up on after `limit`: a passphrase window nobody answers
/// doesn't hold MAVIS's start forever.
fn run_for(program: &str, args: &[&str], input: Option<&str>, limit: Option<Duration>) -> Result<()> {
    use std::io::Write;
    let mut child = std::process::Command::new(program)
        .args(args)
        .stdin(if input.is_some() { std::process::Stdio::piped() } else { std::process::Stdio::null() })
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .with_context(|| format!("{} couldn't start", program))?;
    if let (Some(text), Some(mut stdin)) = (input, child.stdin.take()) {
        writeln!(stdin, "{}", text)?;
    }
    if let Some(limit) = limit {
        let until = std::time::Instant::now() + limit;
        while child.try_wait()?.is_none() {
            if std::time::Instant::now() >= until {
                let _ = child.kill();
                let _ = child.wait();
                bail!("{} wasn't answered in {} seconds", program, limit.as_secs());
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }
    let out = child.wait_with_output()?;
    if !out.status.success() {
        bail!("{} failed: {}", program, String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

/// A folder for the unencrypted copy while it's packed or unpacked: beside
/// the memory, so only the user can read it and it's on the same drive,
/// never in the shared /tmp.
fn private_work(memory: &Path, what: &str) -> Result<PathBuf> {
    let work = memory.parent().unwrap_or(memory).join(format!(".{}-{}", what, std::process::id()));
    let _ = std::fs::remove_dir_all(&work);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&work)?;
    }
    #[cfg(not(unix))]
    std::fs::create_dir_all(&work)?;
    Ok(work)
}

/// Make one backup now: the memory copied, packed and encrypted, written
/// beside its final name and moved into place; then the oldest past the
/// last seven deleted. Returns the new file.
pub fn back_up(memory: &Path, folder: &Path, secret: Option<&str>) -> Result<PathBuf> {
    let secret = secret.context("no backup passphrase is set (bash scripts/install.sh --backups sets one)")?;
    std::fs::create_dir_all(folder)?;
    let work = private_work(memory, "backing-up")?;
    let copy = work.join("memory");
    let packed = work.join("memory.tar.gz");
    let result = (|| -> Result<PathBuf> {
        snapshot(memory, &copy)?;
        run("tar", &["-C", &copy.to_string_lossy(), "-czf", &packed.to_string_lossy(), "."], None)?;
        let name = format!("{}{}{}", PREFIX, chrono::Local::now().format("%Y-%m-%d-%H%M"), SUFFIX);
        let target = folder.join(&name);
        let partial = folder.join(format!("{}.partial", name));
        run(
            "gpg",
            &["--batch", "--yes", "--quiet", "--pinentry-mode", "loopback", "--passphrase-fd", "0", "--symmetric", "--cipher-algo", "AES256", "-o", &partial.to_string_lossy(), &packed.to_string_lossy()],
            Some(secret),
        )?;
        std::fs::rename(&partial, &target)?;
        Ok(target)
    })();
    let _ = std::fs::remove_dir_all(&work);
    let made = result?;
    for old in surplus(folder) {
        if let Err(e) = std::fs::remove_file(&old) {
            warn!("Backup: couldn't remove {}: {}", old.display(), e);
        }
    }
    Ok(made)
}

/// A backup dropped in the data folder to restore, if there is one.
pub fn dropped(data: &Path) -> Option<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(data).ok()?.flatten().map(|e| e.path()).filter(|p| p.is_file() && ours(&p.file_name().unwrap_or_default().to_string_lossy())).collect();
    found.sort();
    found.pop()
}

/// Restore a dropped backup before memory is loaded. What was there is
/// moved aside first (`memory.before-restore-<time>`), never deleted, and
/// put back if the restore fails. The dropped file goes to the backups; one
/// that couldn't be restored is renamed `.not-restored`, so it isn't tried
/// again at every start.
pub fn restore(file: &Path, memory: &Path, folder: &Path, secret: Option<&str>) -> Result<()> {
    let result = restore_from(file, memory, folder, secret);
    if result.is_err() && file.exists() {
        let mut aside = file.as_os_str().to_owned();
        aside.push(".not-restored");
        let _ = std::fs::rename(file, PathBuf::from(aside));
    }
    result
}

fn restore_from(file: &Path, memory: &Path, folder: &Path, secret: Option<&str>) -> Result<()> {
    let work = private_work(memory, "restoring")?;
    let result = unpack(file, &work, secret).and_then(|unpacked| put_in_place(&unpacked, memory));
    let _ = std::fs::remove_dir_all(&work);
    let had = result?;
    std::fs::create_dir_all(folder)?;
    let kept = folder.join(file.file_name().unwrap_or_default());
    if std::fs::rename(file, &kept).is_err() {
        let _ = std::fs::copy(file, &kept).map(|_| std::fs::remove_file(file));
    }
    if let Some(aside) = had {
        info!("Backup: memory restored from {}; what was there is in {}", kept.display(), aside.display());
    }
    Ok(())
}

/// The backup opened and unpacked into `work`; the unpacked memory.
fn unpack(file: &Path, work: &Path, secret: Option<&str>) -> Result<PathBuf> {
    let packed = work.join("memory.tar.gz");
    let out = packed.to_string_lossy().into_owned();
    let input = file.to_string_lossy().into_owned();
    // The keyring's passphrase first; otherwise gpg asks in its own window.
    let decrypted = match secret {
        Some(secret) => run("gpg", &["--batch", "--yes", "--quiet", "--pinentry-mode", "loopback", "--passphrase-fd", "0", "-o", &out, "--decrypt", &input], Some(secret)),
        None => Err(anyhow::anyhow!("no passphrase saved")),
    }
    .or_else(|_| run_for("gpg", &["--yes", "--quiet", "-o", &out, "--decrypt", &input], None, Some(Duration::from_secs(120))));
    if let Err(e) = decrypted {
        bail!("it couldn't be opened ({}); the memory is unchanged", e);
    }
    let unpacked = work.join("memory");
    std::fs::create_dir_all(&unpacked)?;
    run("tar", &["-C", &unpacked.to_string_lossy(), "-xzf", &out, "--no-same-owner", "--no-same-permissions"], None)?;
    if !unpacked.join("recall.db").exists() && !unpacked.join("working_memory.json").exists() {
        bail!("it holds no memory; the memory is unchanged");
    }
    Ok(unpacked)
}

/// The unpacked memory moved into place (the same drive, so it's one
/// rename), what was there moved aside first. Says where that went.
fn put_in_place(unpacked: &Path, memory: &Path) -> Result<Option<PathBuf>> {
    let aside = memory.with_file_name(format!("memory.before-restore-{}", chrono::Local::now().format("%Y-%m-%d-%H%M%S")));
    let had = memory.exists();
    if had {
        std::fs::rename(memory, &aside)?;
    }
    if let Err(e) = std::fs::rename(unpacked, memory) {
        if had {
            let _ = std::fs::rename(&aside, memory);
        }
        bail!("it couldn't be put in place ({}); the memory is unchanged", e);
    }
    Ok(had.then_some(aside))
}

/// Back up on the schedule: checked two minutes after start, then hourly.
pub fn schedule(memory: PathBuf, folder: PathBuf, every: Every) {
    if every == Every::Never {
        info!("Backup: off ([backup] every = \"never\")");
        return;
    }
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(120)).await;
        loop {
            if due(&folder, every, SystemTime::now()) {
                let (memory, folder) = (memory.clone(), folder.clone());
                match tokio::task::spawn_blocking(move || back_up(&memory, &folder, passphrase().as_deref())).await {
                    Ok(Ok(made)) => info!("Backup: made {}", made.display()),
                    Ok(Err(e)) => warn!("Backup: not made: {:#}", e),
                    Err(e) => warn!("Backup: not made: {}", e),
                }
            }
            tokio::time::sleep(Duration::from_secs(3600)).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mavis_backup_{}_{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Only MAVIS's own files count as backups, newest first; the last seven
    /// are kept and nothing else in the folder is ever touched.
    #[test]
    fn only_its_own_backups_are_counted_and_pruned() {
        let dir = scratch("prune");
        for i in 0..9 {
            let path = dir.join(format!("mavis-memory-2026-01-0{}-0900.backup", i + 1));
            std::fs::write(&path, b"x").unwrap();
            let at = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000 + i * 60);
            std::fs::File::options().write(true).open(&path).unwrap().set_modified(at).unwrap();
        }
        std::fs::write(dir.join("alpha.txt"), b"keep").unwrap();
        std::fs::write(dir.join("mavis-memory-beta.backup.partial"), b"half").unwrap();
        let all = backups_in(&dir);
        assert_eq!(all.len(), 9);
        assert!(all[0].ends_with("mavis-memory-2026-01-09-0900.backup"));
        let extra = surplus(&dir);
        assert_eq!(extra.len(), 2);
        assert!(extra.iter().all(|p| p.to_string_lossy().contains("2026-01-01") || p.to_string_lossy().contains("2026-01-02")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Due by the newest backup's age; never when backups are off.
    #[test]
    fn a_backup_is_due_by_its_schedule() {
        let dir = scratch("due");
        assert!(due(&dir, Every::Day, SystemTime::now()), "none yet");
        std::fs::write(dir.join("mavis-memory-2026-01-01-0900.backup"), b"x").unwrap();
        assert!(!due(&dir, Every::Day, SystemTime::now()));
        assert!(due(&dir, Every::Day, SystemTime::now() + Duration::from_secs(25 * 3600)));
        assert!(!due(&dir, Every::Week, SystemTime::now() + Duration::from_secs(25 * 3600)));
        assert!(!due(&dir, Every::Never, SystemTime::now() + Duration::from_secs(400 * 24 * 3600)));
        assert_eq!((Every::read(Some("weekly")), Every::read(Some("Never")), Every::read(None)), (Every::Week, Every::Never, Every::Day));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A snapshot holds each database whole, and leaves out undo copies and
    /// half-written files.
    #[test]
    fn a_snapshot_copies_memory_whole() {
        let dir = scratch("snapshot");
        let memory = dir.join("memory");
        std::fs::create_dir_all(memory.join(".mavis-backup")).unwrap();
        let db = rusqlite::Connection::open(memory.join("recall.db")).unwrap();
        db.execute("CREATE TABLE notes (text TEXT)", []).unwrap();
        db.execute("INSERT INTO notes VALUES ('alpha')", []).unwrap();
        std::fs::write(memory.join("working_memory.json"), b"{}").unwrap();
        std::fs::write(memory.join("working_memory.json.partial"), b"{").unwrap();
        let copy = dir.join("copy");
        snapshot(&memory, &copy).unwrap();
        let read: String = rusqlite::Connection::open(copy.join("recall.db")).unwrap().query_row("SELECT text FROM notes", [], |r| r.get(0)).unwrap();
        assert_eq!(read, "alpha");
        assert!(copy.join("working_memory.json").exists());
        assert!(!copy.join("working_memory.json.partial").exists() && !copy.join(".mavis-backup").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Memory from the repository moves out once, and never over memory
    /// already in the new place.
    #[test]
    fn memory_moves_out_of_the_repository_once() {
        let dir = scratch("move");
        let (old, new) = (dir.join("repo/memory"), dir.join("data/memory"));
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("recall.db"), b"alpha").unwrap();
        std::fs::write(old.join(".gitkeep"), b"").unwrap();
        assert_eq!(move_from_repository(&old, &new).unwrap(), 1);
        assert_eq!(std::fs::read(new.join("recall.db")).unwrap(), b"alpha");
        assert!(old.join(".gitkeep").exists() && !old.join("recall.db").exists());
        std::fs::write(old.join("recall.db"), b"beta").unwrap();
        assert_eq!(move_from_repository(&old, &new).unwrap(), 0, "the new place has memory already");
        assert_eq!(std::fs::read(new.join("recall.db")).unwrap(), b"alpha");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The whole way round: backed up, dropped in, restored, with what was
    /// there kept aside. Needs gpg and tar; skipped without them.
    #[test]
    fn a_dropped_backup_is_restored_and_nothing_is_lost() {
        let have = |p: &str| std::process::Command::new(p).arg("--version").output().is_ok_and(|o| o.status.success());
        if !have("gpg") || !have("tar") {
            return;
        }
        let dir = scratch("restore");
        let memory = dir.join("data/memory");
        std::fs::create_dir_all(&memory).unwrap();
        std::fs::write(memory.join("working_memory.json"), br#"{"name":"Alpha"}"#).unwrap();
        rusqlite::Connection::open(memory.join("recall.db")).unwrap().execute("CREATE TABLE t (x)", []).unwrap();
        let folder = dir.join("backups");
        let secret = Some("alpha beta gamma");
        assert!(back_up(&memory, &folder, None).is_err(), "no passphrase, no backup");
        let made = back_up(&memory, &folder, secret).unwrap();
        assert!(made.file_name().unwrap().to_string_lossy().starts_with("mavis-memory-"));
        assert!(!std::fs::read(&made).unwrap().windows(5).any(|w| w == b"Alpha"), "encrypted");
        // Dropped into the data folder, as after a fresh install.
        let file = dir.join("data/mavis-memory-2026-01-01-0900.backup");
        std::fs::rename(&made, &file).unwrap();
        assert_eq!(dropped(&dir.join("data")).as_deref(), Some(file.as_path()));
        // Memory changed since; restoring brings back the backup and keeps this aside.
        std::fs::write(memory.join("working_memory.json"), br#"{"name":"Beta"}"#).unwrap();
        restore(&file, &memory, &folder, secret).unwrap();
        assert_eq!(std::fs::read(memory.join("working_memory.json")).unwrap(), br#"{"name":"Alpha"}"#);
        let aside: Vec<_> = std::fs::read_dir(dir.join("data")).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("memory.before-restore-")).collect();
        assert_eq!(aside.len(), 1);
        assert_eq!(std::fs::read(aside[0].path().join("working_memory.json")).unwrap(), br#"{"name":"Beta"}"#);
        assert!(folder.join("mavis-memory-2026-01-01-0900.backup").exists() && !file.exists());
        let left: Vec<_> = std::fs::read_dir(dir.join("data")).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with('.')).collect();
        assert!(left.is_empty(), "no copy left behind");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The unencrypted copy is made beside the memory, readable by the user
    /// alone, never in the shared /tmp.
    #[cfg(unix)]
    #[test]
    fn the_copy_being_packed_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("private");
        let memory = dir.join("data/memory");
        std::fs::create_dir_all(&memory).unwrap();
        let work = private_work(&memory, "backing-up").unwrap();
        assert!(work.starts_with(dir.join("data")));
        assert_eq!(std::fs::metadata(&work).unwrap().permissions().mode() & 0o777, 0o700);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A dropped file that isn't a backup changes nothing, and is set aside
    /// so it isn't tried at every start. Needs gpg; skipped without it.
    #[test]
    fn a_backup_that_cant_be_opened_changes_nothing() {
        if !std::process::Command::new("gpg").arg("--version").output().is_ok_and(|o| o.status.success()) {
            return;
        }
        let dir = scratch("unopened");
        let memory = dir.join("data/memory");
        std::fs::create_dir_all(&memory).unwrap();
        std::fs::write(memory.join("working_memory.json"), br#"{"name":"Alpha"}"#).unwrap();
        let file = dir.join("data/mavis-memory-2026-01-01-0900.backup");
        std::fs::write(&file, b"beta, not a backup").unwrap();
        assert!(restore(&file, &memory, &dir.join("backups"), Some("gamma")).is_err());
        assert_eq!(std::fs::read(memory.join("working_memory.json")).unwrap(), br#"{"name":"Alpha"}"#);
        assert!(dir.join("data/mavis-memory-2026-01-01-0900.backup.not-restored").exists());
        assert_eq!(dropped(&dir.join("data")), None, "not tried again");
        let _ = std::fs::remove_dir_all(&dir);
    }
}