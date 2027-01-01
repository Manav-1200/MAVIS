// mavis_core/src/bridge/worker_lifecycle.rs
//! Manages the Python worker process: lazy spawn, health checks, crash recovery.

use std::process::Stdio;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use log::{error, info, warn};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::process::{Child, Command};
use tokio::time::timeout;

const SPAWN_TIMEOUT: Duration = Duration::from_secs(10);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);
const CRASH_WINDOW: Duration = Duration::from_secs(60);
const MAX_RESTARTS_IN_WINDOW: u32 = 2;
/// After crashing that often, the worker rests this long, then is tried
/// again: a worker given up on for good left MAVIS deaf and mute until it
/// was restarted.
const REST_AFTER_CRASHES: Duration = Duration::from_secs(120);

pub struct WorkerLifecycle {
    child: Option<Child>,
    python_path: String,
    worker_module: String,
    restart_count: u32,
    first_crash: Option<Instant>,
    resting_since: Option<Instant>,
    // True when we're using a worker we didn't spawn (e.g. a persistent
    // background instance already listening on the socket). We never
    // kill a worker we don't own.
    external: bool,
}

impl WorkerLifecycle {
    pub fn new(python_path: impl Into<String>, worker_module: impl Into<String>) -> Self {
        Self {
            child: None,
            python_path: python_path.into(),
            worker_module: worker_module.into(),
            restart_count: 0,
            first_crash: None,
            resting_since: None,
            external: false,
        }
    }

    pub fn is_running(&self) -> bool {
        self.child.is_some() || self.external
    }

    pub async fn ensure_running(&mut self) -> Result<()> {
        // If we have a child handle, verify it's actually still alive
        if let Some(ref mut child) = self.child {
            match child.try_wait() {
                Ok(None) => return Ok(()), // Still running
                Ok(Some(status)) => {
                    warn!("Worker process exited with status: {:?}", status);
                    self.record_crash();
                }
                Err(e) => {
                    warn!("Failed to poll worker status: {}", e);
                    self.record_crash();
                }
            }
        }

        // Using an externally-running worker — verify it's still reachable.
        // If not, stop treating it as available and take over spawning.
        if self.external {
            if UnixStream::connect(crate::util::worker_socket()).await.is_ok() {
                return Ok(());
            }
            warn!("External worker no longer reachable; spawning our own");
            self.external = false;
        }

        // Nothing tracked as running — check if a worker is already
        // listening (e.g. a persistent background instance) before
        // spawning our own. We don't take ownership of its lifecycle:
        // we won't kill it or remove its socket on our own shutdown.
        if crate::util::worker_socket().exists() {
            if UnixStream::connect(crate::util::worker_socket()).await.is_ok() {
                info!("Found an already-running worker — using it instead of spawning a new one");
                self.external = true;
                return Ok(());
            }
            // Stale socket file with nothing listening — clean it up.
            let _ = tokio::fs::remove_file(crate::util::worker_socket()).await;
        }

        self.may_start(Instant::now())?;

        info!("Spawning Python worker ({})...", self.worker_module);

        if crate::util::worker_socket().exists() {
            let _ = tokio::fs::remove_file(crate::util::worker_socket()).await;
        }

        let mut child = Command::new(&self.python_path)
            .arg("-m")
            .arg(&self.worker_module)
            .env("PYTHONUNBUFFERED", "1")
            .env("MAVIS_WORKER_SOCKET", crate::util::worker_socket())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .context("Failed to spawn Python worker")?;

        // Forward worker stdout/stderr to Rust logs
        if let Some(stdout) = child.stdout.take() {
            tokio::spawn(async move {
                let mut lines = BufReader::new(stdout).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    log::info!("[worker] {}", line);
                }
            });
        }
        if let Some(stderr) = child.stderr.take() {
            tokio::spawn(async move {
                let mut lines = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    log::warn!("[worker] {}", line);
                }
            });
        }

        // Wait for socket file to appear
        let socket_ready = timeout(SPAWN_TIMEOUT, async {
            while !crate::util::worker_socket().exists() {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await;

        if socket_ready.is_err() {
            let _ = child.kill().await;
            anyhow::bail!("Worker did not create socket within {:?}", SPAWN_TIMEOUT);
        }

        self.child = Some(child);
        info!("Worker spawned and socket ready");
        Ok(())
    }

    /// Whether the worker may be started now: not while it rests after
    /// crashing too often, which it does for a while before being tried again.
    fn may_start(&mut self, now: Instant) -> Result<()> {
        if let Some(since) = self.resting_since {
            if now.duration_since(since) < REST_AFTER_CRASHES {
                anyhow::bail!("The worker kept crashing; it's tried again shortly");
            }
            info!("Trying the worker again after it kept crashing");
            self.resting_since = None;
            self.restart_count = 0;
            self.first_crash = None;
        }
        if let Some(first) = self.first_crash {
            let recent = now.duration_since(first) < CRASH_WINDOW;
            if self.restart_count >= MAX_RESTARTS_IN_WINDOW && recent {
                self.resting_since = Some(now);
                anyhow::bail!("The worker crashed {} times in a minute; resting it", self.restart_count);
            }
            if !recent {
                self.restart_count = 0;
                self.first_crash = None;
            }
        }
        Ok(())
    }

    /// After a failed exchange: whether the worker is gone (then it's
    /// counted as a crash, and the request may be sent once more). One that
    /// failed a single request, or is slow, is left running: dropping its
    /// handle killed it and reloaded every model.
    pub async fn lost(&mut self, e: &Exchange, attempt: u32) -> bool {
        match e {
            Exchange::Connect(err) => warn!("Worker socket connection failed (attempt {}): {}", attempt, err),
            Exchange::Io(err) => error!("IO error reading worker response (attempt {}): {}", attempt, err),
            Exchange::TimedOut => error!("Worker request timed out (attempt {})", attempt),
        }
        let gone = matches!(e, Exchange::Connect(_)) || self.worker_gone().await;
        if gone {
            self.record_crash();
        }
        gone && attempt < 2
    }

    /// Whether the worker process has exited (or, if it isn't ours, stopped
    /// answering on its socket).
    async fn worker_gone(&mut self) -> bool {
        match self.child.as_mut() {
            Some(child) => !matches!(child.try_wait(), Ok(None)),
            None => !(self.external && UnixStream::connect(crate::util::worker_socket()).await.is_ok()),
        }
    }

    pub fn record_crash(&mut self) {
        self.restart_count += 1;
        if self.first_crash.is_none() {
            self.first_crash = Some(Instant::now());
        }
        self.child = None;
        self.external = false;
    }

    pub async fn shutdown(&mut self) {
        if let Some(mut child) = self.child.take() {
            info!("Killing worker process...");
            let _ = child.kill().await;
            let _ = child.wait().await;
            if crate::util::worker_socket().exists() {
                let _ = tokio::fs::remove_file(crate::util::worker_socket()).await;
            }
        } else if self.external {
            info!("Leaving externally-managed worker running");
        }
    }
}

/// Why an exchange with the worker failed.
#[derive(Debug)]
pub enum Exchange {
    Connect(std::io::Error),
    Io(std::io::Error),
    TimedOut,
}

impl std::fmt::Display for Exchange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Exchange::Connect(e) => write!(f, "couldn't reach the worker: {}", e),
            Exchange::Io(e) => write!(f, "worker connection failed: {}", e),
            Exchange::TimedOut => write!(f, "the worker didn't answer in time"),
        }
    }
}

impl std::error::Error for Exchange {}

/// One request and its answer over the worker's socket: length-prefixed
/// JSON both ways. Each on its own connection, so several can be under way.
pub async fn exchange(request: &str) -> std::result::Result<String, Exchange> {
    let stream = UnixStream::connect(crate::util::worker_socket()).await.map_err(Exchange::Connect)?;
    let (mut reader, mut writer) = stream.into_split();
    let sent = async {
        let bytes = request.as_bytes();
        writer.write_all(&(bytes.len() as u32).to_le_bytes()).await?;
        writer.write_all(bytes).await?;
        writer.flush().await
    };
    sent.await.map_err(Exchange::Io)?;
    let read = async {
        let mut len_bytes = [0u8; 4];
        reader.read_exact(&mut len_bytes).await?;
        let mut buf = vec![0u8; u32::from_le_bytes(len_bytes) as usize];
        reader.read_exact(&mut buf).await?;
        Ok::<_, std::io::Error>(String::from_utf8_lossy(&buf).to_string())
    };
    match timeout(REQUEST_TIMEOUT, read).await {
        Ok(Ok(resp)) => Ok(resp),
        Ok(Err(e)) => Err(Exchange::Io(e)),
        Err(_) => Err(Exchange::TimedOut),
    }
}

/// End MAVIS's own worker at once, wherever it is: on the way out, a worker
/// busy with a reply kept the shutdown waiting. Only a child of this
/// process running the worker module; apps MAVIS opened are left alone.
pub fn kill_own_worker(module: &str) {
    let me = std::process::id();
    let Ok(entries) = std::fs::read_dir("/proc") else { return };
    for entry in entries.flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse::<i32>().ok()) else { continue };
        let stat = std::fs::read_to_string(format!("/proc/{}/stat", pid)).unwrap_or_default();
        // The parent is the second field after the name, which ends at ")".
        let parent = stat.rsplit_once(')').and_then(|(_, rest)| rest.split_whitespace().nth(1)).and_then(|p| p.parse::<u32>().ok());
        if parent != Some(me) {
            continue;
        }
        let cmdline = std::fs::read(format!("/proc/{}/cmdline", pid)).unwrap_or_default();
        if is_worker(&cmdline, module) {
            info!("Ending the worker (pid {})", pid);
            let _ = std::process::Command::new("kill").args(["-KILL", &pid.to_string()]).status();
        }
    }
}

/// A command line (NUL-separated) that runs `python -m <module>`.
fn is_worker(cmdline: &[u8], module: &str) -> bool {
    let args: Vec<&[u8]> = cmdline.split(|b| *b == 0).collect();
    args.windows(2).any(|w| w[0] == b"-m" && w[1] == module.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Crashing twice in a minute rests the worker; after the rest it's
    /// tried again, not given up on.
    #[test]
    fn a_crashing_worker_rests_then_is_tried_again() {
        let mut w = WorkerLifecycle::new("python3", "mavis.worker");
        let t0 = Instant::now();
        assert!(w.may_start(t0).is_ok());
        w.record_crash();
        w.record_crash();
        assert!(w.may_start(t0 + Duration::from_secs(5)).is_err());
        assert!(w.may_start(t0 + Duration::from_secs(60)).is_err(), "still resting");
        assert!(w.may_start(t0 + Duration::from_secs(5) + REST_AFTER_CRASHES).is_ok());
        assert_eq!(w.restart_count, 0);
    }

    #[test]
    fn only_the_worker_module_is_the_worker() {
        assert!(is_worker(b"python3\0-m\0mavis.worker\0", "mavis.worker"));
        assert!(!is_worker(b"alpha\0-m\0mavis.worker.x\0", "mavis.worker"));
        assert!(!is_worker(b"python3\0mavis.worker\0", "mavis.worker"));
    }
}