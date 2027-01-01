// mavis_core/src/privileged/service.rs
//! The root service's side: who may ask, and each operation run, then
//! checked. Commands run with fixed arguments, a clean environment and no
//! shell. One operation at a time.

use super::packages::{self, Manager};
use super::snapshots::{self, Tool};
use super::{Reply, Request, SOCKET};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

/// Where a command's lines go as it prints them: to MAVIS, for the terminal.
pub type Shown = tokio::sync::mpsc::UnboundedSender<String>;

const PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";
const LOOK: Duration = Duration::from_secs(120);
const PACMAN_LOCK: &str = "/var/lib/pacman/db.lck";

/// What a command did.
pub struct Out {
    pub ok: bool,
    pub code: Option<i32>,
    pub text: String,
}

/// The owner's user id, from the service's settings: `owner = 1000`.
pub fn owner_from(settings: &str) -> Option<u32> {
    settings.lines().find_map(|line| {
        let (key, value) = line.split_once('=')?;
        (key.trim() == "owner").then(|| value.trim().parse().ok()).flatten()
    })
}

/// Listen, and answer only the owner (and root).
pub async fn serve(owner: u32) -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let socket = Path::new(SOCKET);
    if let Some(dir) = socket.parent() {
        std::fs::create_dir_all(dir)?;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755))?;
    }
    let _ = std::fs::remove_file(socket);
    let listener = tokio::net::UnixListener::bind(socket)?;
    // Anyone may connect; who they are is read from the socket, not claimed.
    std::fs::set_permissions(socket, std::fs::Permissions::from_mode(0o666))?;
    eprintln!("mavis-root: listening for user {}", owner);
    let busy = Arc::new(tokio::sync::Mutex::new(()));
    loop {
        let (stream, _) = listener.accept().await?;
        let uid = stream.peer_cred().ok().map(|c| c.uid());
        let allowed = uid == Some(owner) || uid == Some(0);
        tokio::spawn(answer(stream, allowed, busy.clone()));
    }
}

async fn answer(stream: tokio::net::UnixStream, allowed: bool, busy: Arc<tokio::sync::Mutex<()>>) {
    let (read, mut write) = stream.into_split();
    let mut line = String::new();
    // A connection that never asks isn't kept open.
    let asked = tokio::time::timeout(Duration::from_secs(10), BufReader::new(read.take(64 * 1024)).read_line(&mut line)).await;
    if !matches!(asked, Ok(Ok(n)) if n > 0) {
        return;
    }
    let reply = if !allowed {
        Reply::failed("This service answers only MAVIS's own user.")
    } else {
        match serde_json::from_str::<Request>(&line) {
            Err(_) => Reply::failed("Nothing ran: that isn't an operation this service has."),
            Ok(request) => match request.check() {
                Err(why) => Reply::failed(format!("Nothing ran: {}.", why)),
                // Answered even mid-update, or MAVIS would take it for an old service.
                Ok(()) if request == Request::Build => Reply::done(super::build()),
                Ok(()) => match busy.try_lock() {
                    Err(_) => Reply::failed("Nothing ran: another operation is still going. Try again when it's done."),
                    Ok(_held) => {
                        eprintln!("mavis-root: {:?}", request);
                        // Lines are passed on while it runs; if MAVIS stops
                        // listening, the operation still finishes.
                        let (shown, mut lines) = tokio::sync::mpsc::unbounded_channel::<String>();
                        let work = tokio::spawn(async move { perform(&request, &shown).await });
                        while let Some(line) = lines.recv().await {
                            let mut out = serde_json::json!({ "out": line }).to_string();
                            out.push('\n');
                            let _ = write.write_all(out.as_bytes()).await;
                        }
                        let reply = work.await.unwrap_or_else(|_| Reply::failed("The operation stopped unexpectedly."));
                        eprintln!("mavis-root: {} — {}", if reply.ok { "done" } else { "not done" }, reply.said);
                        reply
                    }
                },
            },
        }
    };
    let mut out = serde_json::to_string(&reply).unwrap_or_default();
    out.push('\n');
    let _ = write.write_all(out.as_bytes()).await;
}

/// Run one command: no shell, a clean environment, a time limit.
pub async fn run(command: &[String], limit: Duration) -> Out {
    let Some((program, args)) = command.split_first() else {
        return Out { ok: false, code: None, text: "no command".into() };
    };
    let child = tokio::process::Command::new(program)
        .args(args)
        .env_clear()
        .env("PATH", PATH)
        .env("LANG", "C")
        .env("DEBIAN_FRONTEND", "noninteractive")
        // needrestart lists what needs a restart; services aren't restarted on their own.
        .env("NEEDRESTART_MODE", "l")
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .output();
    match tokio::time::timeout(limit, child).await {
        Ok(Ok(out)) => Out {
            ok: out.status.success(),
            code: out.status.code(),
            text: format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)),
        },
        Ok(Err(e)) => Out { ok: false, code: None, text: format!("{} couldn't start: {}", program, e) },
        Err(_) => Out { ok: false, code: None, text: format!("{} took longer than {} minutes and was stopped", program, limit.as_secs() / 60) },
    }
}

/// Run a command that changes something, its exact words and each line it
/// prints passed on as they come. It's never stopped part-way: a package
/// manager killed mid-update leaves a broken system, so it's waited for.
pub async fn run_shown(command: &[String], shown: &Shown) -> Out {
    use tokio::io::AsyncBufRead;
    let Some((program, args)) = command.split_first() else {
        return Out { ok: false, code: None, text: "no command".into() };
    };
    let _ = shown.send(format!("$ {}", command.join(" ")));
    let child = tokio::process::Command::new(program)
        .args(args)
        .env_clear()
        .env("PATH", PATH)
        .env("LANG", "C")
        .env("DEBIAN_FRONTEND", "noninteractive")
        // needrestart lists what needs a restart; services aren't restarted on their own.
        .env("NEEDRESTART_MODE", "l")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn();
    let mut child = match child {
        Ok(child) => child,
        Err(e) => return Out { ok: false, code: None, text: format!("{} couldn't start: {}", program, e) },
    };
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    fn forward(reader: impl AsyncBufRead + Unpin + Send + 'static, tx: tokio::sync::mpsc::UnboundedSender<String>) {
        tokio::spawn(async move {
            let mut reader = reader;
            let mut line = Vec::new();
            while matches!(reader.read_until(b'\n', &mut line).await, Ok(n) if n > 0) {
                // Progress redrawn with \r: only what a terminal would end up showing.
                let text = String::from_utf8_lossy(&line);
                let _ = tx.send(text.trim_end().rsplit('\r').next().unwrap_or_default().to_string());
                line.clear();
            }
        });
    }
    if let Some(out) = child.stdout.take() {
        forward(BufReader::new(out), tx.clone());
    }
    if let Some(err) = child.stderr.take() {
        forward(BufReader::new(err), tx.clone());
    }
    drop(tx);
    let mut text = String::new();
    while let Some(line) = rx.recv().await {
        let _ = shown.send(line.clone());
        text.push_str(&line);
        text.push('\n');
    }
    match child.wait().await {
        Ok(status) => Out { ok: status.success(), code: status.code(), text },
        Err(e) => Out { ok: false, code: None, text: format!("{}{}", text, e) },
    }
}

/// The end of what a command printed, for saying why it failed.
fn tail(text: &str) -> String {
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    lines[lines.len().saturating_sub(6)..].join(" / ")
}

pub async fn perform(request: &Request, shown: &Shown) -> Reply {
    match request {
        Request::Build => Reply::done(super::build()),
        Request::SnapshotList | Request::SnapshotCreate { .. } | Request::SnapshotDelete { .. } => match Tool::detect() {
            Some(tool) => snapshot(tool, request, shown).await,
            None => Reply::failed("Neither Timeshift nor Snapper is installed."),
        },
        _ => match Manager::detect() {
            Some(manager) => {
                let changes = !matches!(request, Request::PreviewRemove { .. } | Request::PreviewUpdate);
                if changes && manager == Manager::Pacman && Path::new(PACMAN_LOCK).exists() {
                    return Reply::failed("Nothing ran: the package manager is busy with another update or install.");
                }
                package(manager, request, shown).await
            }
            None => Reply::failed("No supported package manager was found."),
        },
    }
}

/// The packages owning a file, by either of its names.
async fn owners(manager: Manager, path: &str) -> Vec<String> {
    for name in std::iter::once(path.to_string()).chain(packages::other_name(path)) {
        let out = run(&manager.owner_of(&name), LOOK).await;
        if out.ok {
            return manager.read_owner(&out.text);
        }
    }
    Vec::new()
}

async fn installed(manager: Manager, name: &str) -> bool {
    let out = run(&manager.is_installed(name), LOOK).await;
    manager.installed_from(out.ok, &out.text)
}

/// Packages the system can't do without, found from the files they own.
async fn protected(manager: Manager) -> Vec<String> {
    let kernel = std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
    let modules = [format!("/usr/lib/modules/{}", kernel.trim()), format!("/lib/modules/{}", kernel.trim())];
    let mut names = Vec::new();
    for path in packages::PROTECTED_FILES.iter().copied().chain(modules.iter().map(String::as_str)) {
        if Path::new(path).exists() {
            names.extend(owners(manager, path).await);
        }
    }
    names.sort();
    names.dedup();
    names
}

/// What installed packages are to the system, from the files they own:
/// each kernel, the graphics driver's module, and the boot tools.
async fn roles(manager: Manager) -> Vec<(String, String)> {
    let mut paths: Vec<(String, &str)> = Vec::new();
    for root in ["/usr/lib/modules", "/lib/modules"] {
        for kernel in std::fs::read_dir(root).into_iter().flatten().flatten() {
            // Debian's kernels are in /boot, named by version.
            let image = kernel.path().join("vmlinuz");
            let boot = Path::new("/boot").join(format!("vmlinuz-{}", kernel.file_name().to_string_lossy()));
            let path = [image, boot].into_iter().find(|p| p.exists()).unwrap_or_else(|| kernel.path());
            paths.push((path.display().to_string(), "kernel"));
        }
    }
    let module = run(&["modinfo".to_string(), "-n".to_string(), "nvidia".to_string()], LOOK).await;
    if module.ok {
        paths.push((module.text.trim().to_string(), "graphics driver"));
    }
    let existing = |list: &'static [&'static str], role: &'static str| list.iter().filter(|p| Path::new(p).exists()).map(move |p| (p.to_string(), role));
    paths.extend(existing(packages::BOOT_FILES, "boot"));
    paths.extend(existing(packages::CORE_FILES, "core"));
    let mut found: Vec<(String, String)> = Vec::new();
    for (path, role) in paths {
        // The first role found stays: a boot tool isn't also called core.
        for package in owners(manager, &path).await {
            if !found.iter().any(|(p, _)| *p == package) {
                found.push((package, role.to_string()));
            }
        }
    }
    found.sort();
    found.dedup();
    found
}

/// Every installed package now, or None when it can't be read.
async fn everything(manager: Manager) -> Option<std::collections::BTreeSet<String>> {
    let out = run(&manager.installed_all(), LOOK).await;
    out.ok.then(|| manager.read_installed(&out.text)).filter(|all| !all.is_empty())
}

/// What else went, compared with before; said whether or not it worked.
async fn what_else(manager: Manager, before: &Option<std::collections::BTreeSet<String>>, meant: &[String], shown: &Shown) -> String {
    let (Some(before), Some(after)) = (before, everything(manager).await) else {
        return " What else changed couldn't be checked.".into();
    };
    match packages::also_removed(before, &after, meant) {
        Some(note) => {
            let _ = shown.send(note.clone());
            format!(" {}", note)
        }
        None => String::new(),
    }
}

async fn package(manager: Manager, request: &Request, shown: &Shown) -> Reply {
    let checking = || {
        let _ = shown.send("\n— checking what changed —".to_string());
    };
    let limit = request.limit();
    match request {
        Request::Update => {
            if let Some(why) = manager.update_refused(&std::fs::read_to_string("/etc/os-release").unwrap_or_default()) {
                return Reply::failed(format!("Nothing ran: {}.", why));
            }
            let before = everything(manager).await;
            let mut printed = String::new();
            let mut restart = false;
            for step in manager.update() {
                let mut out = run_shown(&step, shown).await;
                if manager.ended(out.ok, out.code) == packages::Ended::Again {
                    out = run_shown(&step, shown).await;
                }
                printed.push_str(&out.text);
                match manager.ended(out.ok, out.code) {
                    packages::Ended::Done => {}
                    packages::Ended::DoneRestart => restart = true,
                    _ => {
                        checking();
                        let also = what_else(manager, &before, &[], shown).await;
                        return Reply::failed(format!("The update failed: {}.{}", tail(&out.text), also));
                    }
                }
            }
            checking();
            let mut also = what_else(manager, &before, &[], shown).await;
            if let Some(kept) = packages::kept_settings(&printed) {
                also.push(' ');
                also.push_str(&kept);
            }
            if restart {
                also.push_str(" The package manager says a restart is needed.");
            }
            let out = run(&manager.pending(), LOOK).await;
            let held = packages::kept_back(&out.text);
            let mut said = match (manager.count_pending(out.code, &out.text), held.is_empty()) {
                (0, true) => "The system is up to date.".to_string(),
                (0, false) => format!("Updated. Held back by the package manager: {}.", held.join(", ")),
                (waiting, _) => format!("Updated, but {} updates still wait.", waiting),
            };
            said.push_str(&also);
            for problem in crate::system::machine::problems(&crate::system::machine::gather().await) {
                said.push(' ');
                said.push_str(&problem.what);
            }
            Reply::done(said)
        }
        Request::PreviewUpdate => {
            let mut text = String::new();
            for step in manager.preview_update() {
                let out = run(&step, limit).await;
                // checkupdates ends with 2 when nothing waits, pacman -Qu with 1, dnf with 100 when something does.
                let nothing = match manager {
                    Manager::Pacman if manager.preview_is_fresh() => out.code == Some(2),
                    Manager::Pacman => out.code == Some(1),
                    Manager::Dnf => out.code == Some(100),
                    _ => false,
                };
                if !out.ok && !nothing {
                    return Reply::failed(format!("What the update would change couldn't be read: {}", tail(&out.text)));
                }
                text = out.text;
            }
            let pending = manager.read_update(&text);
            let stale = !manager.preview_is_fresh();
            let mut said = match (pending.len(), stale) {
                (0, false) => "Nothing to update.".to_string(),
                (0, true) => "Nothing waits as of the last sync (checkupdates isn't installed to look again).".to_string(),
                (n, false) => format!("{} packages would change.", n),
                (n, true) => format!("{} packages would change, as of the last sync (checkupdates isn't installed).", n),
            };
            let held = packages::kept_back(&text);
            if !held.is_empty() {
                said.push_str(&format!(" Held back, not part of it: {} (it would need something removed, or it's a phased update not yet offered here).", held.join(", ")));
            }
            Reply { ok: true, said, roles: roles(manager).await, pending, stale, ..Default::default() }
        }
        Request::Install { packages: names } => {
            let mut missing = Vec::new();
            for name in names {
                if !run(&manager.in_repositories(name), LOOK).await.ok {
                    missing.push(name.as_str());
                }
            }
            if !missing.is_empty() {
                return Reply::failed(format!("Nothing was installed: {} isn't in the system's repositories.", missing.join(", ")));
            }
            let before = everything(manager).await;
            let out = run_shown(&manager.install(names), shown).await;
            checking();
            let mut also = what_else(manager, &before, &[], shown).await;
            if let Some(kept) = packages::kept_settings(&out.text) {
                also.push(' ');
                also.push_str(&kept);
            }
            if !out.ok {
                return Reply::failed(format!("The install failed: {}.{}", tail(&out.text), also));
            }
            let mut absent = Vec::new();
            for name in names {
                if !installed(manager, name).await {
                    absent.push(name.as_str());
                }
            }
            match absent.is_empty() {
                true => Reply::done(format!("Installed {}.{}", names.join(", "), also)),
                false => Reply::failed(format!("The install ran, but {} isn't installed: {}.{}", absent.join(", "), tail(&out.text), also)),
            }
        }
        Request::PreviewRemove { packages: names } | Request::Remove { packages: names, .. } => {
            for name in names {
                if !installed(manager, name).await {
                    return Reply::failed(format!("Nothing was removed: {} isn't installed.", name));
                }
            }
            let out = run(&manager.preview_remove(names), LOOK).await;
            let going = manager.read_preview(&out.text);
            // pacman's dry run fails when something else needs the package.
            if !out.ok && manager != Manager::Dnf {
                return Reply::failed(format!("Nothing was removed: {}", tail(&out.text)));
            }
            if going.is_empty() {
                return Reply::failed("Nothing was removed: what it would take couldn't be told.");
            }
            let protected = protected(manager).await;
            let approved = match request {
                Request::Remove { approved, .. } => approved.clone(),
                _ => going.clone(),
            };
            if let Some(why) = packages::refuse_removal(&going, &approved, &protected) {
                return Reply { ok: false, said: format!("Nothing was removed: {}.", why), names: going, ..Default::default() };
            }
            if matches!(request, Request::PreviewRemove { .. }) {
                return Reply { ok: true, said: format!("It would remove {}.", going.join(", ")), names: going, ..Default::default() };
            }
            let before = everything(manager).await;
            let out = run_shown(&manager.remove(names), shown).await;
            checking();
            let also = what_else(manager, &before, &going, shown).await;
            let mut left = Vec::new();
            for name in &going {
                if installed(manager, name).await {
                    left.push(name.as_str());
                }
            }
            match (out.ok, left.is_empty()) {
                (true, true) => Reply { ok: true, said: format!("Removed {}.{}", going.join(", "), also), names: going, ..Default::default() },
                (false, true) => Reply::failed(format!("The removal failed: {}.{}", tail(&out.text), also)),
                _ => Reply::failed(format!("The removal ran, but {} is still installed: {}.{}", left.join(", "), tail(&out.text), also)),
            }
        }
        _ => Reply::failed("Nothing ran: that isn't a package operation."),
    }
}

async fn listing(tool: Tool) -> Result<Vec<snapshots::Snapshot>, String> {
    let out = run(&tool.list(), LOOK).await;
    match out.ok {
        true => Ok(tool.read_list(&out.text)),
        false => Err(format!("{} couldn't list its snapshots: {}", tool.name(), tail(&out.text))),
    }
}

async fn snapshot(tool: Tool, request: &Request, shown: &Shown) -> Reply {
    let before = match listing(tool).await {
        Ok(list) => list,
        Err(why) => return Reply::failed(why),
    };
    match request {
        Request::SnapshotList => {
            let names: Vec<String> = before.iter().map(|s| s.name.clone()).collect();
            // Said by date; the exact name, in brackets, is what deleting takes.
            let shown: Vec<String> = before.iter().map(|s| format!("{} [{}]", snapshots::spoken(s), s.name)).collect();
            let said = match shown.is_empty() {
                true => format!("{} has no snapshots.", tool.name()),
                false => format!("{} has {} snapshots, oldest first: {}.", tool.name(), shown.len(), shown.join("; ")),
            };
            Reply { ok: true, said, names, ..Default::default() }
        }
        Request::SnapshotCreate { comment } => {
            let out = run_shown(&tool.create(comment), shown).await;
            let after = listing(tool).await.unwrap_or_default();
            match snapshots::created(&before, &after, comment) {
                Some(made) => Reply { ok: true, said: format!("Made a new {} snapshot, {}.", tool.name(), snapshots::spoken(&made)), names: vec![made.name], ..Default::default() },
                None => Reply::failed(format!("No new snapshot was found afterwards: {}", tail(&out.text))),
            }
        }
        Request::SnapshotDelete { name } => {
            if let Some(why) = snapshots::refuse_delete(&before, name) {
                return Reply::failed(format!("Nothing was deleted: {}.", why));
            }
            let out = run_shown(&tool.delete(name), shown).await;
            let after = match listing(tool).await {
                Ok(list) => list,
                Err(why) => return Reply::failed(format!("The delete ran, but what's left couldn't be checked: {}", why)),
            };
            match snapshots::deleted_only(&before, &after, name) {
                Ok(()) => {
                    let gone = before.iter().find(|s| &s.name == name).map(snapshots::spoken).unwrap_or_else(|| name.clone());
                    let newest = after.last().map(|s| format!(" The newest is {}.", snapshots::spoken(s))).unwrap_or_default();
                    Reply::done(format!("Deleted the snapshot {}. {} are left.{}", gone, after.len(), newest))
                }
                Err(why) => Reply::failed(format!("The delete didn't go as asked: {}. {}", why, tail(&out.text))),
            }
        }
        _ => Reply::failed("Nothing ran: that isn't a snapshot operation."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The owner is read from the settings, and nothing else counts.
    #[test]
    fn the_owner_is_read_from_its_settings() {
        assert_eq!(owner_from("# who may ask\nowner = 1000\n"), Some(1000));
        assert_eq!(owner_from("owner=alpha"), None);
        assert_eq!(owner_from(""), None);
    }

    /// A command runs without a shell or the caller's environment.
    #[tokio::test]
    async fn commands_run_without_a_shell() {
        let out = run(&["echo".to_string(), "$HOME; true".to_string()], LOOK).await;
        assert!(out.ok && out.text.trim() == "$HOME; true", "{}", out.text);
        let env = run(&["env".to_string()], LOOK).await;
        assert!(!env.text.contains("HOME=") && env.text.contains("LANG=C"), "{}", env.text);
        assert!(!run(&["mavis-no-such-program".to_string()], LOOK).await.ok);
    }

    /// A change is passed on line by line, after its exact command.
    #[tokio::test]
    async fn a_change_is_shown_as_it_runs() {
        let (shown, mut lines) = tokio::sync::mpsc::unbounded_channel();
        let command = ["sh".to_string(), "-c".to_string(), "printf 'ten\\rdone\\n'; echo alpha; echo beta >&2; exit 3".to_string()];
        let out = run_shown(&command, &shown).await;
        drop(shown);
        let mut seen = Vec::new();
        while let Some(line) = lines.recv().await {
            seen.push(line);
        }
        assert_eq!(seen[0], "$ sh -c printf 'ten\\rdone\\n'; echo alpha; echo beta >&2; exit 3");
        assert!(seen.contains(&"done".to_string()), "progress shows its last state: {:?}", seen);
        assert!(seen.contains(&"alpha".to_string()) && seen.contains(&"beta".to_string()), "{:?}", seen);
        assert!(!out.ok && out.code == Some(3) && out.text.contains("alpha"));
    }
}