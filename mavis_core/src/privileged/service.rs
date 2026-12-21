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
    if BufReader::new(read.take(64 * 1024)).read_line(&mut line).await.is_err() {
        return;
    }
    let reply = if !allowed {
        Reply::failed("This service answers only MAVIS's own user.")
    } else {
        match serde_json::from_str::<Request>(&line) {
            Err(_) => Reply::failed("Nothing ran: that isn't an operation this service has."),
            Ok(request) => match request.check() {
                Err(why) => Reply::failed(format!("Nothing ran: {}.", why)),
                Ok(()) => match busy.try_lock() {
                    Err(_) => Reply::failed("Nothing ran: another operation is still going. Try again when it's done."),
                    Ok(_held) => {
                        eprintln!("mavis-root: {:?}", request);
                        let reply = perform(&request).await;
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

/// The end of what a command printed, for saying why it failed.
fn tail(text: &str) -> String {
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    lines[lines.len().saturating_sub(6)..].join(" / ")
}

pub async fn perform(request: &Request) -> Reply {
    match request {
        Request::SnapshotList | Request::SnapshotCreate { .. } | Request::SnapshotDelete { .. } => match Tool::detect() {
            Some(tool) => snapshot(tool, request).await,
            None => Reply::failed("Neither Timeshift nor Snapper is installed."),
        },
        _ => match Manager::detect() {
            Some(manager) => {
                let changes = !matches!(request, Request::PreviewRemove { .. });
                if changes && manager == Manager::Pacman && Path::new(PACMAN_LOCK).exists() {
                    return Reply::failed("Nothing ran: the package manager is busy with another update or install.");
                }
                package(manager, request).await
            }
            None => Reply::failed("No supported package manager was found."),
        },
    }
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
            let out = run(&manager.owner_of(path), LOOK).await;
            if out.ok {
                names.extend(manager.read_owner(&out.text));
            }
        }
    }
    names.sort();
    names.dedup();
    names
}

async fn package(manager: Manager, request: &Request) -> Reply {
    let limit = request.limit();
    match request {
        Request::Update => {
            for step in manager.update() {
                let out = run(&step, limit).await;
                if !out.ok {
                    return Reply::failed(format!("The update failed: {}", tail(&out.text)));
                }
            }
            let out = run(&manager.pending(), LOOK).await;
            let mut said = match manager.count_pending(out.code, &out.text) {
                0 => "The system is up to date.".to_string(),
                waiting => format!("Updated, but {} updates still wait.", waiting),
            };
            for problem in crate::system::machine::problems(&crate::system::machine::gather().await) {
                said.push(' ');
                said.push_str(&problem.what);
            }
            Reply::done(said)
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
            let out = run(&manager.install(names), limit).await;
            if !out.ok {
                return Reply::failed(format!("The install failed: {}", tail(&out.text)));
            }
            let mut absent = Vec::new();
            for name in names {
                if !installed(manager, name).await {
                    absent.push(name.as_str());
                }
            }
            match absent.is_empty() {
                true => Reply::done(format!("Installed {}.", names.join(", "))),
                false => Reply::failed(format!("The install ran, but {} isn't installed: {}", absent.join(", "), tail(&out.text))),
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
                return Reply { ok: false, said: format!("Nothing was removed: {}.", why), names: going };
            }
            if matches!(request, Request::PreviewRemove { .. }) {
                return Reply { ok: true, said: format!("It would remove {}.", going.join(", ")), names: going };
            }
            let out = run(&manager.remove(names), limit).await;
            let mut left = Vec::new();
            for name in &going {
                if installed(manager, name).await {
                    left.push(name.as_str());
                }
            }
            match (out.ok, left.is_empty()) {
                (true, true) => Reply { ok: true, said: format!("Removed {}.", going.join(", ")), names: going },
                (false, true) => Reply::failed(format!("The removal failed: {}", tail(&out.text))),
                _ => Reply::failed(format!("The removal ran, but {} is still installed: {}", left.join(", "), tail(&out.text))),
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

async fn snapshot(tool: Tool, request: &Request) -> Reply {
    let before = match listing(tool).await {
        Ok(list) => list,
        Err(why) => return Reply::failed(why),
    };
    let limit = request.limit();
    match request {
        Request::SnapshotList => {
            let names: Vec<String> = before.iter().map(|s| s.name.clone()).collect();
            let shown: Vec<String> = before
                .iter()
                .map(|s| if s.description.is_empty() { s.name.clone() } else { format!("{} ({})", s.name, s.description) })
                .collect();
            let said = match shown.is_empty() {
                true => format!("{} has no snapshots.", tool.name()),
                false => format!("{} has {} snapshots, oldest first: {}.", tool.name(), shown.len(), shown.join("; ")),
            };
            Reply { ok: true, said, names }
        }
        Request::SnapshotCreate { comment } => {
            let out = run(&tool.create(comment), limit).await;
            let after = listing(tool).await.unwrap_or_default();
            match snapshots::created(&before, &after, comment) {
                Some(made) => Reply { ok: true, said: format!("Made a {} snapshot: {}.", tool.name(), made.name), names: vec![made.name] },
                None => Reply::failed(format!("No new snapshot was found afterwards: {}", tail(&out.text))),
            }
        }
        Request::SnapshotDelete { name } => {
            if let Some(why) = snapshots::refuse_delete(&before, name) {
                return Reply::failed(format!("Nothing was deleted: {}.", why));
            }
            let out = run(&tool.delete(name), limit).await;
            let after = match listing(tool).await {
                Ok(list) => list,
                Err(why) => return Reply::failed(format!("The delete ran, but what's left couldn't be checked: {}", why)),
            };
            match snapshots::deleted_only(&before, &after, name) {
                Ok(()) => Reply::done(format!("Deleted the snapshot {}. {} are left.", name, after.len())),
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
}