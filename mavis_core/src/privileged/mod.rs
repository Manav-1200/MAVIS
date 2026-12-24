// mavis_core/src/privileged/mod.rs
//! Root work without giving the model root. A separate service (mavis-root)
//! runs as root and takes only the operations below, never a command: each
//! is checked by the service itself, run with fixed arguments, and verified
//! after it runs. Restoring a snapshot, and anything on disks or boot, has
//! no operation at all.

pub mod packages;
#[cfg(target_os = "linux")]
pub mod service;
#[cfg(unix)]
pub mod show;
pub mod snapshots;

use serde::{Deserialize, Serialize};

/// Where the service listens, and who it answers.
pub const SOCKET: &str = "/run/mavis/root.sock";
pub const CONFIG: &str = "/etc/mavis/root.conf";

/// Most packages one request may name.
const MOST_PACKAGES: usize = 30;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    Update,
    Install { packages: Vec<String> },
    /// What a removal would take with it. Changes nothing.
    PreviewRemove { packages: Vec<String> },
    /// What an update would change, and what each package is to the system.
    PreviewUpdate,
    /// Which code the service was built from.
    Build,
    /// `approved`: everything the preview said would go, as it was asked.
    Remove { packages: Vec<String>, approved: Vec<String> },
    SnapshotList,
    SnapshotCreate { comment: String },
    SnapshotDelete { name: String },
}

#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq)]
pub struct Reply {
    pub ok: bool,
    /// What happened, in words.
    pub said: String,
    /// Names found along the way, such as what a removal takes.
    #[serde(default)]
    pub names: Vec<String>,
    /// Packages and what they are to the system ("kernel", "graphics
    /// driver", "boot"), found from the files they own.
    #[serde(default)]
    pub roles: Vec<(String, String)>,
    /// What an update would change.
    #[serde(default)]
    pub pending: Vec<packages::updates::Pending>,
    /// The update's list is from the last sync, not a fresh look: an empty
    /// one doesn't mean nothing waits.
    #[serde(default)]
    pub stale: bool,
}

impl Reply {
    pub fn done(said: impl Into<String>) -> Self {
        Reply { ok: true, said: said.into(), ..Default::default() }
    }
    pub fn failed(said: impl Into<String>) -> Self {
        Reply { ok: false, said: said.into(), ..Default::default() }
    }
}

impl Request {
    /// Refused before anything runs: names that could be read as options,
    /// paths or more than one thing.
    pub fn check(&self) -> Result<(), String> {
        let packages = |list: &[String]| -> Result<(), String> {
            if list.is_empty() {
                return Err("no package was named".into());
            }
            if list.len() > MOST_PACKAGES {
                return Err(format!("more than {} packages at once", MOST_PACKAGES));
            }
            match list.iter().find(|p| !valid_package(p)) {
                Some(bad) => Err(format!("\"{}\" isn't a package name", bad)),
                None => Ok(()),
            }
        };
        match self {
            Request::Update | Request::PreviewUpdate | Request::SnapshotList | Request::Build => Ok(()),
            Request::Install { packages: list } | Request::PreviewRemove { packages: list } => packages(list),
            Request::Remove { packages: list, approved } => packages(list).and_then(|_| {
                match approved.iter().find(|p| !valid_package(p)) {
                    Some(bad) => Err(format!("\"{}\" isn't a package name", bad)),
                    None => Ok(()),
                }
            }),
            Request::SnapshotCreate { comment } => match valid_comment(comment) {
                true => Ok(()),
                false => Err("the snapshot's comment is empty, too long or has control characters".into()),
            },
            Request::SnapshotDelete { name } => match snapshots::valid_name(name) {
                true => Ok(()),
                false => Err(format!("\"{}\" isn't a snapshot name", name)),
            },
        }
    }

    /// A change, shown in a terminal as it runs; looking is just answered.
    pub fn shown(&self) -> bool {
        !matches!(self, Request::PreviewRemove { .. } | Request::PreviewUpdate | Request::SnapshotList | Request::Build)
    }

    /// What it does, as the terminal's first line says.
    pub fn describe(&self) -> String {
        match self {
            Request::Update => "update the system".into(),
            Request::Install { packages } => format!("install {}", packages.join(" ")),
            Request::PreviewRemove { packages } => format!("see what removing {} takes", packages.join(" ")),
            Request::PreviewUpdate => "see what an update would change".into(),
            Request::Build => "say which code it was built from".into(),
            Request::Remove { packages, approved } => format!("remove {} (approved: {})", packages.join(" "), approved.join(" ")),
            Request::SnapshotList => "list snapshots".into(),
            Request::SnapshotCreate { comment } => format!("make a snapshot: {}", comment),
            Request::SnapshotDelete { name } => format!("delete the snapshot {}", name),
        }
    }

    /// How long it may take.
    pub fn limit(&self) -> std::time::Duration {
        match self {
            Request::PreviewRemove { .. } | Request::SnapshotList | Request::Build => std::time::Duration::from_secs(120),
            Request::PreviewUpdate => std::time::Duration::from_secs(300),
            // Changes are never stopped part-way; this is only how long MAVIS waits.
            _ => std::time::Duration::from_secs(12 * 60 * 60),
        }
    }
}

/// The request a plan's "root" step stands for. What was approved is what's
/// asked for: nothing is added on the way.
pub fn request_for(action: &serde_json::Value) -> Result<Request, String> {
    let names = |key: &str| -> Vec<String> {
        action[key].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default()
    };
    let text = |key: &str| action[key].as_str().unwrap_or_default().to_string();
    let request = match action["op"].as_str().unwrap_or_default() {
        "update" => Request::Update,
        "install" => Request::Install { packages: names("packages") },
        "remove" => Request::Remove { packages: names("packages"), approved: names("approved") },
        "snapshot_create" => Request::SnapshotCreate { comment: text("comment") },
        "snapshot_delete" => Request::SnapshotDelete { name: text("name") },
        other => return Err(format!("the root service has no '{}' operation", other)),
    };
    request.check().map(|_| request)
}

/// A package name as repositories write them: letters, digits and @._+-,
/// never starting with a dash.
pub fn valid_package(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || "@._+-".contains(c))
}

fn valid_comment(comment: &str) -> bool {
    !comment.trim().is_empty() && comment.chars().count() <= 100 && !comment.chars().any(char::is_control)
}

pub fn on_path(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|paths| std::env::split_paths(&paths).any(|dir| dir.join(program).is_file()))
}

/// Which code the root service is built from: MAVIS and the service both
/// carry it, so MAVIS can tell when the installed service is older.
pub fn build() -> &'static str {
    static BUILD: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    BUILD.get_or_init(|| {
        use sha2::{Digest, Sha256};
        let mut hash = Sha256::new();
        for part in [
            include_str!("mod.rs"),
            include_str!("packages.rs"),
            include_str!("service.rs"),
            include_str!("snapshots.rs"),
            include_str!("show.rs"),
            include_str!("../bin/mavis-root.rs"),
            include_str!("../system/machine.rs"),
            include_str!("../oversight/packages.rs"),
        ] {
            hash.update(part.as_bytes());
        }
        hash.finalize().iter().take(8).map(|b| format!("{:02x}", b)).collect()
    })
}

/// Make sure the installed service is built from MAVIS's own code. When
/// it's older, the new one is built (if it isn't yet), installed and
/// restarted, with one password prompt from the desktop. Updates still
/// running carry on: the service's restart leaves them alone.
#[cfg(unix)]
pub async fn up_to_date() -> Result<bool, String> {
    if matches!(ask(&Request::Build).await, Ok(reply) if reply.ok && reply.said == build()) {
        return Ok(false);
    }
    let fresh = std::env::current_exe().map_err(|e| e.to_string())?.with_file_name("mavis-root");
    let built_from = |program: std::path::PathBuf| async move {
        let run = tokio::process::Command::new(program).arg("--build").stdin(std::process::Stdio::null()).output();
        match tokio::time::timeout(std::time::Duration::from_secs(10), run).await {
            Ok(Ok(out)) => String::from_utf8_lossy(&out.stdout).trim().to_string(),
            _ => String::new(),
        }
    };
    if built_from(fresh.clone()).await != build() {
        let make = tokio::process::Command::new("cargo")
            .args(["build", "--release", "--bin", "mavis-root"])
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .stdin(std::process::Stdio::null())
            .output();
        match tokio::time::timeout(std::time::Duration::from_secs(20 * 60), make).await {
            Ok(Ok(out)) if out.status.success() => {}
            _ => return Err("the new root service couldn't be built".into()),
        }
        if built_from(fresh.clone()).await != build() {
            return Err("the root service that was built isn't from MAVIS's own code".into());
        }
    }
    // The path goes in as an argument, never into the script itself.
    let script = format!("install -m 0755 -o root -g root -- \"$1\" {} && systemctl restart mavis-root.service", show::PROGRAM);
    let installed = tokio::process::Command::new("pkexec")
        .args(["sh", "-c", &script, "sh"])
        .arg(&fresh)
        .stdin(std::process::Stdio::null())
        .output()
        .await
        .map_err(|e| format!("pkexec couldn't start: {}", e))?;
    if !installed.status.success() {
        return Err("the password prompt wasn't answered (or no desktop password agent is running), so the root service wasn't updated".into());
    }
    for _ in 0..50 {
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        if matches!(ask(&Request::Build).await, Ok(reply) if reply.ok && reply.said == build()) {
            return Ok(true);
        }
    }
    Err("the updated root service didn't start".into())
}

#[cfg(not(unix))]
pub async fn up_to_date() -> Result<bool, String> {
    Ok(false)
}

/// Whether the service is installed and listening.
pub fn available() -> bool {
    std::path::Path::new(SOCKET).exists()
}

/// Ask the service, and wait for its answer.
pub async fn ask(request: &Request) -> Result<Reply, String> {
    ask_showing(request, |_| {}).await
}

/// Ask the service, given each line its commands print as they print it.
/// The service sends `{"out": line}` for those, then the reply.
#[cfg(unix)]
pub async fn ask_showing(request: &Request, mut each: impl FnMut(&str)) -> Result<Reply, String> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    if !available() {
        return Err("the root service isn't installed: running scripts/install.sh again installs it".into());
    }
    let talk = async {
        let mut stream = tokio::net::UnixStream::connect(SOCKET).await.map_err(|e| format!("couldn't reach the root service: {}", e))?;
        let mut line = serde_json::to_string(request).map_err(|e| e.to_string())?;
        line.push('\n');
        stream.write_all(line.as_bytes()).await.map_err(|e| e.to_string())?;
        let mut lines = BufReader::new(stream).lines();
        while let Some(line) = lines.next_line().await.map_err(|e| e.to_string())? {
            let message: serde_json::Value = serde_json::from_str(&line).map_err(|_| "the root service's answer couldn't be read".to_string())?;
            match message["out"].as_str() {
                Some(out) => each(out),
                None => return serde_json::from_value::<Reply>(message).map_err(|_| "the root service's answer couldn't be read".to_string()),
            }
        }
        Err("the root service gave no answer".to_string())
    };
    tokio::time::timeout(request.limit() + std::time::Duration::from_secs(30), talk)
        .await
        .unwrap_or_else(|_| Err("the root service took too long to answer".into()))
}

#[cfg(not(unix))]
pub async fn ask_showing(_request: &Request, _each: impl FnMut(&str)) -> Result<Reply, String> {
    Err("root operations work on Linux so far".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only plain names reach the service's commands.
    #[test]
    fn only_plain_names_are_taken() {
        let install = |names: &[&str]| Request::Install { packages: names.iter().map(|s| s.to_string()).collect() }.check();
        assert!(install(&["alpha", "beta-utils", "lib32-gamma", "python3.12", "g++", "qt6-base@x"]).is_ok());
        for bad in ["", "-Rdd", "--overwrite=*", "alpha beta", "../alpha", "/usr/bin/alpha", "alpha;beta", "$(beta)", "alpha\nbeta"] {
            assert!(install(&[bad]).is_err(), "{:?} should be refused", bad);
        }
        assert!(install(&[]).is_err());
        assert!(install(&vec!["alpha"; 31]).is_err());
        let comment = |c: &str| Request::SnapshotCreate { comment: c.into() }.check();
        assert!(comment("Before the update").is_ok());
        assert!(comment("").is_err() && comment("a\nb").is_err() && comment(&"x".repeat(101)).is_err());
    }

    /// What goes over the socket reads the same both ways.
    #[test]
    fn requests_read_back_the_same() {
        let sent = Request::Remove { packages: vec!["alpha".into()], approved: vec!["alpha".into(), "beta".into()] };
        let line = serde_json::to_string(&sent).unwrap();
        assert!(line.contains("\"op\":\"remove\""), "{}", line);
        assert_eq!(serde_json::from_str::<Request>(&line).unwrap(), sent);
        assert!(serde_json::from_str::<Request>(r#"{"op":"run","command":"rm -rf /"}"#).is_err(), "no such operation");
        assert!(serde_json::from_str::<Request>(r#"{"op":"snapshot_restore","name":"alpha"}"#).is_err());
    }

    /// Which code it's built from is the same each time, and short.
    #[test]
    fn the_build_is_named_by_its_code() {
        assert_eq!(build().len(), 16);
        assert!(build().chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(build(), build());
    }

    /// A plan's step becomes exactly one request, checked again.
    #[test]
    fn a_plan_step_becomes_its_request() {
        let step = serde_json::json!({"type": "root", "op": "remove", "packages": ["alpha"], "approved": ["alpha", "beta"]});
        assert_eq!(request_for(&step), Ok(Request::Remove { packages: vec!["alpha".into()], approved: vec!["alpha".into(), "beta".into()] }));
        assert!(request_for(&serde_json::json!({"op": "install", "packages": ["-Rdd"]})).is_err());
        assert!(request_for(&serde_json::json!({"op": "snapshot_restore", "name": "alpha"})).is_err());
        assert!(request_for(&serde_json::json!({"op": "snapshot_list"})).is_err(), "listing is asked directly, not planned");
    }
}