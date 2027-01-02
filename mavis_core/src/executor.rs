// mavis_core/src/executor.rs
// Executes plans: shell commands, app launching, notifications, TTS.
// Listens for PlanApproved + TtsInterrupt, emits ActionComplete + UiStateChange.
// Only approved plans arrive here — the permission gate stands between this
// and the planner, so nothing runs without being scored and recorded.

use crate::event_bus::EventBus;
use crate::models::event::{Event, EventType};
use crate::safety::rollback::{Rollback, UNDO_WINDOW};
use anyhow::Result;
use log::{debug, error, info, warn};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::Arc;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::sync::mpsc;
use tokio::time::{sleep, Duration};

/// Whether bubblewrap runs here, network cut included; checked once. Without it commands still
/// run, with the safety check as the only guard, and a warning says so.
fn sandbox_ready() -> bool {
    static READY: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *READY.get_or_init(|| {
        let ready = crate::safety::sandbox_available();
        if ready {
            info!("Executor: commands run in a sandbox (bubblewrap)");
        } else {
            warn!("Executor: bubblewrap isn't available, so commands run without a sandbox; install it with: sudo pacman -S bubblewrap");
        }
        ready
    })
}

/// bwrap's arguments: the whole system read-only, then the home folder,
/// /tmp and the runtime folder writable again. Drives mounted inside the
/// home folder stay read-only, and `hidden` folders (MAVIS's own sockets)
/// are empty. Without `online`, no network at all.
fn sandbox_args(home: &Path, runtime: Option<&Path>, mounts: &[PathBuf], online: bool, hidden: &[PathBuf]) -> Vec<String> {
    let path = |p: &Path| p.to_string_lossy().to_string();
    let mut args: Vec<String> = ["--ro-bind", "/", "/", "--dev-bind", "/dev", "/dev", "--proc", "/proc", "--bind", "/tmp", "/tmp"]
        .map(String::from)
        .to_vec();
    args.extend(["--bind".into(), path(home), path(home)]);
    for inside in mounts.iter().filter(|m| m.starts_with(home) && m.as_path() != home) {
        args.extend(["--ro-bind".into(), path(inside), path(inside)]);
    }
    if let Some(runtime) = runtime {
        args.extend(["--bind".into(), path(runtime), path(runtime)]);
    }
    for folder in hidden {
        args.extend(["--tmpfs".into(), path(folder)]);
    }
    if !online {
        args.push("--unshare-net".into());
    }
    args.extend(["--die-with-parent".into(), "--chdir".into(), path(home), "--".into()]);
    args
}

/// Where MAVIS's own sockets are: a command reaching the root service
/// could install or remove packages without asking or showing it.
fn own_sockets() -> Vec<PathBuf> {
    [PathBuf::from(crate::privileged::SOCKET).parent().map(Path::to_path_buf), Some(crate::util::socket_dir())]
        .into_iter()
        .flatten()
        .filter(|dir| dir.is_dir())
        .collect()
}

/// A command for an app MAVIS opens: its own process group, no terminal
/// input or output, so it stays open when MAVIS (or its terminal) stops.
/// In MAVIS's group, Ctrl+C in that terminal closed the apps it opened too.
fn launcher(program: &str) -> Command {
    let mut cmd = Command::new(program);
    cmd.stdin(std::process::Stdio::null());
    cmd.stdout(std::process::Stdio::null());
    cmd.stderr(std::process::Stdio::null());
    #[cfg(unix)]
    cmd.process_group(0);
    cmd
}

#[derive(Clone)]
pub struct Executor {
    bus: Arc<EventBus>,
    tts_queue: TtsQueue,
    rollback: Rollback,
    /// What went to the Trash, newest last, for undo.
    trashed: Arc<std::sync::Mutex<Vec<(crate::safety::files::Trashed, std::time::Instant)>>>,
    /// The desktop, for closing windows.
    platform: Option<Arc<Box<dyn crate::platform::PlatformProvider>>>,
    /// Plans that do something run one at a time, off the event loop.
    acting: Arc<tokio::sync::Mutex<()>>,
    /// What the gate approved: only those plans run, each once.
    seals: Arc<crate::safety::seal::Seals>,
    /// Where what ran is recorded, beside its approval.
    audit: Option<Arc<tokio::sync::Mutex<crate::safety::audit::AuditLog>>>,
}

impl Executor {
    /// `backup_root` is where files are copied before a destructive
    /// command, so it can be undone.
    pub fn new(bus: Arc<EventBus>, tts_active: Arc<AtomicBool>, backup_root: PathBuf) -> Self {
        let tts_queue = TtsQueue::new(bus.clone(), tts_active);
        let rollback = Rollback::new(backup_root);
        // Copies left by an earlier run are past their window by now.
        rollback.prune();
        Self { bus, tts_queue, rollback, trashed: Arc::default(), platform: None, acting: Arc::default(), seals: Arc::default(), audit: None }
    }

    /// The gate's seals: a plan runs only with one for exactly that plan.
    pub fn with_seals(mut self, seals: Arc<crate::safety::seal::Seals>) -> Self {
        self.seals = seals;
        self
    }

    /// Record what ran in the audit log.
    pub fn with_audit(mut self, audit: Arc<tokio::sync::Mutex<crate::safety::audit::AuditLog>>) -> Self {
        self.audit = Some(audit);
        self
    }

    /// Share what MAVIS says, for the echo check in the STT task.
    pub fn with_spoken_log(mut self, log: SpokenLog) -> Self {
        self.tts_queue.spoken = log;
        self
    }

    pub fn with_platform(mut self, platform: Arc<Box<dyn crate::platform::PlatformProvider>>) -> Self {
        self.platform = Some(platform);
        self
    }

    pub async fn run(&mut self) {
        let mut rx = self.bus.subscribe();
        info!("Executor: listening for events");
        loop {
            match rx.recv().await {
                Ok(event) => {
                    // Only what the gate approved, exactly as approved.
                    if event.event_type == EventType::PlanApproved {
                        if let Err(why) = self.check_approval(&event) {
                            self.refuse(&event, &why).await;
                            continue;
                        }
                    }
                    if let Err(e) = self.handle_event(event).await {
                        warn!("Executor error: {}", e);
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                    warn!("Executor lagged by {} events", n);
                }
            }
        }
        info!("Executor: shutting down");
    }

    /// Whether this plan is exactly one the gate approved, not yet run, and
    /// still as safe as when it was: the check is made again here, at the
    /// last moment, so a path that became a link or a mount since is caught.
    fn check_approval(&self, event: &Event) -> std::result::Result<(), String> {
        let plan = event.payload.get("plan").cloned().unwrap_or_default();
        let seal = event.payload["seal"].as_str().unwrap_or_default();
        let Some(approved) = self.seals.take(&plan, seal) else {
            return Err("it isn't exactly what was approved".into());
        };
        let now = crate::safety::risk::assess_plan(&plan);
        match now.verdict {
            crate::safety::risk::Verdict::Deny(why) => Err(format!("it's refused now: {}", why)),
            _ if now.score > approved => Err(format!("it's riskier now than when it was approved ({})", now.reason)),
            _ => Ok(()),
        }
    }

    /// A plan that can't run: recorded, and told as a failure, so MAVIS says
    /// nothing ran.
    async fn refuse(&self, event: &Event, why: &str) {
        let plan = event.payload.get("plan").cloned().unwrap_or_default();
        let detail = crate::safety::summarise(&plan);
        warn!("Executor: not running \"{}\": {}", detail, why);
        if let Some(audit) = &self.audit {
            if let Err(e) = audit.lock().await.record("plan", &detail, 0, "refused_at_run", why) {
                warn!("Executor: failed to write audit entry: {}", e);
            }
        }
        self.bus.publish(Event {
            id: uuid::Uuid::new_v4(),
            timestamp: chrono::Utc::now(),
            source: "executor".to_string(),
            event_type: EventType::ActionComplete,
            payload: serde_json::json!({
                "action_index": 0,
                "action_type": "plan",
                "description": detail,
                "success": false,
                "output": "",
                "error": format!("Nothing ran: {}.", why),
            }),
        });
        self.emit_ui_state("error").await;
    }

    /// Pausing, resuming and stopping speech are handled by the speech
    /// queue's own listener, so they work while a plan here is still
    /// running (a command can take seconds).
    async fn handle_event(&self, event: Event) -> Result<()> {
        if event.event_type != EventType::PlanApproved {
            return Ok(());
        }
        let plan = event.payload.get("plan").cloned().unwrap_or(serde_json::Value::Null);
        let speech_only = Self::extract_actions(&plan).iter().all(|a| a["type"] == "say");
        if speech_only {
            // Only queued: in order, and never behind a running command.
            return self.execute_plan(event).await;
        }
        // A command can take 30 s; "one moment" and other replies said
        // meanwhile waited behind it. Actions still run one at a time,
        // except root work: an update takes minutes, and opening an app
        // meanwhile would wait for all of it. The root service keeps its
        // own jobs one at a time.
        let long = runs_long(&Self::extract_actions(&plan));
        let executor = self.clone();
        tokio::spawn(async move {
            let _turn = if long { None } else { Some(executor.acting.lock().await) };
            if let Err(e) = executor.execute_plan(event).await {
                warn!("Executor error: {}", e);
            }
        });
        Ok(())
    }

    async fn execute_plan(&self, event: Event) -> Result<()> {
        let plan_value = event.payload.get("plan").cloned().unwrap_or(serde_json::Value::Null);
        let actions = Self::extract_actions(&plan_value);
        // Green only while something is done: a reply going to the voice
        // flashed it before every answer.
        if actions.iter().any(|a| a["type"] != "say") {
            self.emit_ui_state("working").await;
        }

        if actions.is_empty() {
            warn!("Executor: approved plan contained no executable actions");
            self.emit_ui_state("idle").await;
            return Ok(());
        }

        info!("Executor: executing plan with {} action(s)", actions.len());

        let mut tts_queued = false;

        for (idx, action) in actions.iter().enumerate() {
            let action_type = action.get("type").and_then(|v| v.as_str()).unwrap_or("unknown");
            let description = action.get("description").and_then(|v| v.as_str()).unwrap_or("");
            info!(
                "Executor: action {} [{}] — {}",
                idx,
                action_type,
                if description.is_empty() { "(no description)" } else { description }
            );

            let result = if action_type == "say" && event.payload["aside"] == true {
                tts_queued = true;
                match action.get("text").and_then(|v| v.as_str()) {
                    Some(text) => self.say_text(text, true),
                    None => Err(anyhow::anyhow!("say action missing 'text'")),
                }
            } else if action_type == "say" {
                tts_queued = true;
                self.run_say(action).await
            } else if action_type == "undo" {
                self.run_undo().await
            } else {
                self.execute_action(action).await
            };

            let success = result.is_ok();
            if success && !matches!(action_type, "say" | "notify") {
                self.tts_queue.worked.store(true, Ordering::SeqCst);
            }
            let output = result.as_ref().ok().cloned().unwrap_or_default();
            let error_msg = result.as_ref().err().map(|e| e.to_string()).unwrap_or_default();
            self.record_result(action, success, if success { &output } else { &error_msg }).await;

            // A search or list that found nothing ends with 1 and prints
            // nothing: an answer, not a failure, so the orb doesn't go red.
            let found_nothing = !success && action_type == "shell" && found_nothing(&error_msg);
            if found_nothing {
                info!("Executor: action {} found nothing (exit 1)", idx);
            } else if !success {
                error!("Executor: action {} failed: {}", idx, error_msg);
            }

            let completion_event = Event {
                id: uuid::Uuid::new_v4(),
                timestamp: chrono::Utc::now(),
                source: "executor".to_string(),
                event_type: EventType::ActionComplete,
                payload: serde_json::json!({
                    "action_index": idx,
                    "action_type": action_type,
                    "description": description,
                    "success": success,
                    "output": output,
                    "error": error_msg,
                }),
            };
            self.bus.publish(completion_event);

            if !success {
                self.emit_ui_state(if found_nothing { "idle" } else { "error" }).await;
                // Words said for it are cut off; the planner has MAVIS tell
                // what went wrong.
                self.tts_queue.interrupt().await;
                return Ok(());
            }
        }

        if !tts_queued {
            self.emit_ui_state("idle").await;
        }

        Ok(())
    }

    /// What ran and how it went, in the audit log beside its approval:
    /// the step, its outcome and what it printed (for a move to the Trash,
    /// what went where). Speech isn't recorded.
    async fn record_result(&self, action: &serde_json::Value, success: bool, said: &str) {
        let Some(audit) = &self.audit else { return };
        let kind = action["type"].as_str().unwrap_or("unknown");
        // A move to the Trash records its own paths.
        if ["say", "tell", "notify"].contains(&kind) || (kind == "trash" && success) {
            return;
        }
        let detail = crate::safety::summarise(&serde_json::json!([action]));
        let outcome = if success { "ran" } else { "failed" };
        let said = crate::util::truncate_bytes(said.trim(), 500);
        if let Err(e) = audit.lock().await.record(kind, &detail, 0, outcome, said) {
            warn!("Executor: failed to write audit entry: {}", e);
        }
    }

    /// Same reading of a plan as the permission gate, so what was scored
    /// is what runs.
    fn extract_actions(plan: &serde_json::Value) -> Vec<serde_json::Value> {
        crate::safety::risk::actions(plan)
    }

    async fn execute_action(&self, action: &serde_json::Value) -> Result<String> {
        let action_type = action.get("type").and_then(|v| v.as_str()).unwrap_or("unknown");

        match action_type {
            "shell" => {
                let cmd = action
                    .get("command")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| anyhow::anyhow!("shell action missing 'command'"))?;
                self.run_shell(cmd).await
            }
            "trash" => {
                let path = action.get("path").and_then(|v| v.as_str()).unwrap_or_default();
                self.run_trash(path).await
            }
            // Updates, packages and snapshots, through the root service.
            "root" => {
                let request = crate::privileged::request_for(action).map_err(|e| anyhow::anyhow!(e))?;
                let reply = if request.shown() {
                    let terminal: Vec<String> = action["terminal"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default();
                    self.run_root_shown(&request, &terminal).await?
                } else {
                    crate::privileged::ask(&request).await
                };
                match reply {
                    Ok(reply) if reply.ok => Ok(reply.said),
                    Ok(reply) => Err(anyhow::anyhow!(reply.said)),
                    Err(e) => Err(anyhow::anyhow!(e)),
                }
            }
            "app" => {
                let target = action
                    .get("target")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| anyhow::anyhow!("app action missing 'target'"))?;
                let args: Vec<String> = action
                    .get("args")
                    .and_then(|v| v.as_array())
                    .map(|arr| arr.iter().filter_map(|v| v.as_str().map(String::from)).collect())
                    .unwrap_or_default();
                self.tts_queue.release_media();
                self.run_app(target, args).await
            }
            "close" => {
                let ids: Vec<u64> = action
                    .get("windows")
                    .and_then(|v| v.as_array())
                    .map(|a| a.iter().filter_map(|v| v.as_u64()).collect())
                    .unwrap_or_default();
                self.close_windows(ids).await
            }
            // What happened, for the planner to have MAVIS tell; reached
            // only when everything before it in the plan worked.
            "tell" => {
                let fact = action.get("fact").and_then(|v| v.as_str()).unwrap_or_default();
                self.bus.publish(Event {
                    id: uuid::Uuid::new_v4(),
                    timestamp: chrono::Utc::now(),
                    source: "executor".to_string(),
                    event_type: EventType::Tell,
                    payload: serde_json::json!({ "fact": fact }),
                });
                Ok(String::new())
            }
            "notify" => {
                let title = action.get("title").and_then(|v| v.as_str()).unwrap_or("MAVIS");
                let message = action.get("message").and_then(|v| v.as_str()).unwrap_or("");
                self.run_notify(title, message).await
            }
            "say" => {
                let text = action
                    .get("text")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| anyhow::anyhow!("say action missing 'text'"))?;
                // Its own words, so a log shows the conversation, not just its shape.
                info!("Executor: saying \"{}\"", text);
                self.run_say_text(text).await
            }
            "system" => {
                let op = action.get("op").and_then(|v| v.as_str()).unwrap_or("unknown");
                if op.starts_with("media_") {
                    self.tts_queue.release_media();
                }
                // Run here and waited for, so a failure is said out loud
                // instead of MAVIS having announced something that didn't
                // happen. Published after, marked done, for observers.
                let result = match crate::system::dbus::run_system_op(action).await {
                    // "Stop" with nothing playing: nothing to say about it.
                    Err(e) if action["quiet"] == true => {
                        info!("Executor: {} skipped — {}", op, e);
                        Ok(String::new())
                    }
                    other => other,
                };
                let mut payload = action.clone();
                payload["done"] = serde_json::json!(result.is_ok());
                self.bus.publish(Event {
                    id: uuid::Uuid::new_v4(),
                    timestamp: chrono::Utc::now(),
                    source: "executor".to_string(),
                    event_type: EventType::SystemAction,
                    payload,
                });
                result
            }
            "workspace" => {
                let index = action.get("index").and_then(|v| v.as_u64()).unwrap_or(0);
                self.window_action(move |t| t.focus_workspace(index)).await
            }
            "fullscreen" => {
                let id = action.get("window").and_then(|v| v.as_u64()).unwrap_or(0);
                self.window_action(move |t| t.fullscreen_window(id)).await
            }
            "move_to_workspace" => {
                let id = action.get("window").and_then(|v| v.as_u64()).unwrap_or(0);
                let index = action.get("index").and_then(|v| v.as_u64()).unwrap_or(0);
                self.window_action(move |t| t.move_window_to_workspace(id, index)).await
            }
            other => {
                warn!("Executor: unknown action type '{}'", other);
                Err(anyhow::anyhow!("unknown action type: {}", other))
            }
        }
    }

    /// One window-manager action, off the async threads.
    async fn window_action<F>(&self, act: F) -> Result<String>
    where
        F: FnOnce(&dyn crate::platform::WindowTracker) -> Result<(), crate::platform::PlatformError> + Send + 'static,
    {
        let platform = self.platform.clone().ok_or_else(|| anyhow::anyhow!("there's no desktop to do that on"))?;
        tokio::task::spawn_blocking(move || {
            let tracker = platform.windows().ok_or_else(|| anyhow::anyhow!("window tracking is off"))?;
            act(tracker).map_err(|e| anyhow::anyhow!("{}", e.0))?;
            Ok("done".to_string())
        })
        .await?
    }

    async fn close_windows(&self, ids: Vec<u64>) -> Result<String> {
        let platform = self.platform.clone().ok_or_else(|| anyhow::anyhow!("no desktop to close windows on"))?;
        let count = ids.len();
        tokio::task::spawn_blocking(move || {
            let tracker = platform.windows().ok_or_else(|| anyhow::anyhow!("window tracking is off"))?;
            for id in ids {
                tracker.close_window(id).map_err(|e| anyhow::anyhow!("{}", e))?;
            }
            Ok(format!("closed {} window(s)", count))
        })
        .await?
    }

    async fn run_shell(&self, command: &str) -> Result<String> {
        // Root goes through the desktop's own password prompt: there's no
        // terminal here for sudo to ask in.
        let command = match command.trim_start().strip_prefix("sudo ") {
            Some(rest) => format!("pkexec {}", rest.trim_start()),
            None => command.to_string(),
        };
        let command = command.as_str();
        info!("Executor: shell exec: {}", command);
        self.save_for_undo(command).await;
        // From their home folder, where "a file called …" usually is.
        let home = std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_else(|| ".".into());
        // Not as root: inside a sandbox where only the home folder, /tmp and
        // the session's runtime folder can be written to.
        let mut run = match (as_root(command), sandbox_ready()) {
            (false, true) => {
                let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
                let mut cmd = Command::new("bwrap");
                let online = crate::safety::risk::uses_network(command);
                cmd.args(sandbox_args(&home, runtime.as_deref(), &crate::safety::risk::mount_points(), online, &own_sockets()));
                cmd.args(["sh", "-c", command]);
                cmd
            }
            _ => {
                let mut cmd = Command::new("sh");
                cmd.arg("-c").arg(command);
                cmd
            }
        };
        let run = run
            .current_dir(home)
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true)
            .output();
        let limit = if as_root(command) { ROOT_SHELL_TIMEOUT } else { SHELL_TIMEOUT };
        let output = match tokio::time::timeout(limit, run).await {
            Ok(result) => result.map_err(|e| anyhow::anyhow!("failed to spawn shell: {}", e))?,
            Err(_) => return Err(anyhow::anyhow!("it was still running after {} seconds, so it was stopped", limit.as_secs())),
        };

        let stdout = String::from_utf8_lossy(&output.stdout).to_string();
        let stderr = String::from_utf8_lossy(&output.stderr).to_string();

        if !output.status.success() {
            let code = output.status.code().map_or("signal".to_string(), |c| c.to_string());
            // Some commands say why on standard output.
            let why = if stderr.trim().is_empty() { stdout.trim() } else { stderr.trim() };
            return Err(anyhow::anyhow!("exit {}: {}", code, why));
        }

        let result = if stderr.is_empty() {
            stdout
        } else {
            format!("{}\n{}", stdout.trim(), stderr.trim())
        };

        Ok(result.trim().to_string())
    }

    /// Copy the files a destructive command names, and drop the copy once
    /// the undo window has passed.
    async fn save_for_undo(&self, command: &str) {
        let (rollback, command) = (self.rollback.clone(), command.to_string());
        let saved = tokio::task::spawn_blocking(move || rollback.snapshot(&command)).await;
        if let Ok(Some(count)) = saved {
            info!("Executor: saved {} path(s) — say \"undo\" within five minutes to restore", count);
            let rollback = self.rollback.clone();
            tokio::spawn(async move {
                sleep(UNDO_WINDOW + Duration::from_secs(1)).await;
                let _ = tokio::task::spawn_blocking(move || rollback.prune()).await;
            });
        }
    }

    /// Move something to the Trash. Checked again here: nothing reaches
    /// the disk outside the home folder, whatever was approved.
    async fn run_trash(&self, path: &str) -> Result<String> {
        let home = std::env::var_os("HOME").map(PathBuf::from).ok_or_else(|| anyhow::anyhow!("HOME isn't set"))?;
        let target = crate::safety::files::target(path, &home).map_err(|e| anyhow::anyhow!(e))?;
        let item = tokio::task::spawn_blocking(move || {
            crate::safety::files::move_to_trash(&target, &home, &crate::safety::risk::mount_points())
        })
        .await??;
        info!("Executor: moved {} to the Trash", item.from.display());
        // Exactly what went where, beside the approval.
        if let Some(audit) = &self.audit {
            let to = format!("to {}", item.file.display());
            if let Err(e) = audit.lock().await.record("trash", &item.from.display().to_string(), 0, "moved", &to) {
                warn!("Executor: failed to write audit entry: {}", e);
            }
        }
        let name = item.from.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let mut trashed = self.trashed.lock().unwrap_or_else(|p| p.into_inner());
        trashed.retain(|(_, at)| at.elapsed() < UNDO_WINDOW);
        trashed.push((item, std::time::Instant::now()));
        Ok(format!("moved {} to the Trash", name))
    }

    /// Put back what was last moved to the Trash, or else what the last
    /// destructive command changed, and say so.
    async fn run_undo(&self) -> Result<String> {
        let last = {
            let mut trashed = self.trashed.lock().unwrap_or_else(|p| p.into_inner());
            trashed.retain(|(_, at)| at.elapsed() < UNDO_WINDOW);
            trashed.pop()
        };
        if let Some((item, _)) = last {
            let name = item.from.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            return match tokio::task::spawn_blocking(move || crate::safety::files::restore(&item)).await? {
                Ok(()) => Ok(format!("put {} back from the Trash", name)),
                Err(e) => Err(anyhow::anyhow!("the undo failed: {}", e)),
            };
        }
        let rollback = self.rollback.clone();
        let restored = tokio::task::spawn_blocking(move || rollback.undo()).await?;
        // What happened, for the planner to have MAVIS tell.
        match restored.as_deref() {
            Ok([]) => Ok("there was nothing to undo".to_string()),
            Ok([one]) => {
                let name = Path::new(one).file_name().map(|n| n.to_string_lossy().to_string());
                Ok(format!("restored {}", name.unwrap_or_else(|| one.clone())))
            }
            Ok(many) => Ok(format!("restored {} items", many.len())),
            Err(e) => {
                warn!("Executor: undo failed: {}", e);
                Err(anyhow::anyhow!("the undo failed: {}", e))
            }
        }
    }

    async fn run_app(&self, target: &str, args: Vec<String>) -> Result<String> {
        info!("Executor: app launch: {} {:?}", target, args);
        let mut cmd = launcher(target);
        cmd.args(&args);

        match cmd.spawn() {
            Ok(child) => {
                let pid = child.id().map_or("?".to_string(), |p| p.to_string());
                info!("Executor: spawned {} (pid: {})", target, pid);
                Ok(format!("Launched {} (pid: {})", target, pid))
            }
            Err(direct_err) => {
                let looks_like_url = target.contains("://");
                let looks_like_path = target.starts_with('/') || target.starts_with('~');
                if looks_like_url || looks_like_path {
                    let mut xdg = launcher("xdg-open");
                    xdg.arg(target);
                    match xdg.spawn() {
                        Ok(child) => {
                            let pid = child.id().map_or("?".to_string(), |p| p.to_string());
                            Ok(format!("Opened {} via xdg-open (pid: {})", target, pid))
                        }
                        Err(xdg_err) => Err(anyhow::anyhow!(
                            "failed to launch {} ({}), xdg-open also failed ({})",
                            target,
                            direct_err,
                            xdg_err
                        )),
                    }
                } else {
                    Err(anyhow::anyhow!("failed to launch {}: {}", target, direct_err))
                }
            }
        }
    }

    /// A change to packages or snapshots, shown in a terminal as it runs.
    /// Nothing is asked of the service until the terminal has opened.
    #[cfg(unix)]
    async fn run_root_shown(&self, request: &crate::privileged::Request, terminal: &[String]) -> Result<Result<crate::privileged::Reply, String>> {
        use crate::privileged::show;
        use std::io::Write;
        if terminal.is_empty() {
            anyhow::bail!("Nothing ran: no terminal was found to show it in");
        }
        let log = show::new_log()?;
        let mut file = std::fs::OpenOptions::new().append(true).open(&log)?;
        writeln!(file, "MAVIS, as root: {}\n", request.describe())?;
        let argv = show::terminal_command(terminal, &[show::PROGRAM.to_string(), "--show".to_string(), log.display().to_string()]);
        info!("Executor: showing in {:?}", argv);
        let opened = launcher(&argv[0]).args(&argv[1..]).spawn();
        let started = std::time::Instant::now();
        while opened.is_ok() && !show::seen_path(&log).exists() && started.elapsed() < show::OPEN_WAIT {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        if !show::seen_path(&log).exists() {
            let _ = std::fs::remove_file(&log);
            anyhow::bail!("Nothing ran: the terminal ({}) didn't open to show it", terminal.join(" "));
        }
        let reply = crate::privileged::ask_showing(request, |line| {
            let _ = writeln!(file, "{}", line);
        })
        .await;
        let ending = match &reply {
            Ok(reply) => format!("\n{} {}", if reply.ok { "Done:" } else { "Not done:" }, reply.said),
            Err(e) => format!("\nNot done: {}", e),
        };
        let _ = writeln!(file, "{}", ending);
        let _ = std::fs::write(show::done_path(&log), b"");
        Ok(reply)
    }

    #[cfg(not(unix))]
    async fn run_root_shown(&self, request: &crate::privileged::Request, _terminal: &[String]) -> Result<Result<crate::privileged::Reply, String>> {
        Ok(crate::privileged::ask(request).await)
    }

    async fn run_notify(&self, title: &str, message: &str) -> Result<String> {
        info!("Executor: notify: {} — {}", title, message);
        let output = Command::new("notify-send")
            .arg(title)
            .arg(message)
            .output()
            .await
            .map_err(|e| anyhow::anyhow!("notify-send failed: {}", e))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(anyhow::anyhow!("notify-send error: {}", stderr.trim()));
        }
        Ok(format!("Notification: {} — {}", title, message))
    }

    async fn run_say(&self, action: &serde_json::Value) -> Result<String> {
        let text = action
            .get("text")
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow::anyhow!("say action missing 'text'"))?;
        self.run_say_text(text).await
    }

    async fn run_say_text(&self, text: &str) -> Result<String> {
        self.say_text(text, false)
    }

    fn say_text(&self, text: &str, aside: bool) -> Result<String> {
        info!("Executor: queue TTS: {}", text);
        self.tts_queue.say(text, aside);
        Ok(format!("Queued TTS: {}", text))
    }

    async fn emit_ui_state(&self, state: &str) {
        let event = Event {
            id: uuid::Uuid::new_v4(),
            timestamp: chrono::Utc::now(),
            source: "executor".to_string(),
            event_type: EventType::UiStateChange,
            payload: serde_json::json!({ "state": state }),
        };
        self.bus.publish(event);
    }
}

// ---------------------------------------------------------------------
// TTS Queue — sequential playback with interruption support
// ---------------------------------------------------------------------

/// What MAVIS said lately, when, and whether it was an aside ("one sec")
/// rather than an answer: lets the STT task tell its own voice, picked up
/// by the mic, from the user's, and who the user is talking to.
pub type SpokenLog = Arc<std::sync::Mutex<std::collections::VecDeque<(String, std::time::Instant, bool)>>>;

/// Longest a command may run: one that waits for input or never ends is
/// stopped rather than holding MAVIS.
const SHELL_TIMEOUT: Duration = Duration::from_secs(30);

/// A root command (an update, an install) gets far longer: the password
/// box alone can take 30 s, and an update stopped halfway breaks the system.
const ROOT_SHELL_TIMEOUT: Duration = Duration::from_secs(45 * 60);

/// The error a command that found nothing gives: exit 1, nothing printed.
/// Root work, which can take minutes: it doesn't wait for, or hold up,
/// other actions.
fn runs_long(actions: &[serde_json::Value]) -> bool {
    actions.iter().any(|a| {
        (a["type"] == "shell" && as_root(a["command"].as_str().unwrap_or_default()))
            || (a["type"] == "root" && crate::privileged::request_for(a).is_ok_and(|r| r.shown()))
    })
}

fn found_nothing(error: &str) -> bool {
    error.strip_prefix("exit 1:").is_some_and(|rest| rest.trim().is_empty())
}

/// Run as root, through the password box or sudo.
fn as_root(command: &str) -> bool {
    let command = command.trim_start();
    command.starts_with("pkexec ") || command.starts_with("sudo ")
}

/// Least words, and share of them MAVIS just said, for a transcript to be
/// its own voice heard with a word or two wrong.
const ECHO_WORDS: usize = 4;
const ECHO_SHARE: f32 = 0.8;

/// Most of what was heard is words MAVIS just said, in the same order.
fn mostly_said(heard: &str, said: &str) -> bool {
    let heard: Vec<&str> = heard.split(' ').collect();
    if heard.len() < ECHO_WORDS {
        return false;
    }
    let said: Vec<&str> = said.split(' ').collect();
    // Heard words found in order through what was said.
    let mut at = 0;
    let mut found = 0;
    for word in &heard {
        if let Some(i) = said[at..].iter().position(|w| w == word) {
            at += i + 1;
            found += 1;
        }
    }
    found as f32 / heard.len() as f32 >= ECHO_SHARE || said_run(&heard, &said)
}

/// Two words MAVIS said one after the other make up half of what was heard:
/// "update removed a lot" from "update removed alacritty", the rest misheard.
fn said_run(heard: &[&str], said: &[&str]) -> bool {
    let pairs = |w: &[&str]| -> Vec<(String, String)> {
        w.windows(2).filter(|p| p[0].len() >= 3 && p[1].len() >= 3).map(|p| (p[0].to_string(), p[1].to_string())).collect()
    };
    let said_pairs = pairs(said);
    let shared = pairs(heard).iter().filter(|p| said_pairs.contains(p)).count();
    shared > 0 && (shared + 1) * 2 >= heard.len()
}

/// Whether a transcript heard during playback is MAVIS's own words, picked
/// up by the mic — often cut short or run together — so it doesn't answer
/// itself.
/// Re-time what MAVIS said to when it finished saying it: a conversation
/// carries on from the end of MAVIS's reply, not its start.
fn finished_saying(spoken: &SpokenLog, text: &str) {
    let mut log = spoken.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(entry) = log.iter_mut().rev().find(|(said, _, _)| said == text) {
        entry.1 = std::time::Instant::now();
    }
}

/// When MAVIS last finished an answer (or started, while it still is).
/// Asides don't count: "one sec" isn't the answer the user is waiting for.
pub fn last_spoke(spoken: &SpokenLog) -> Option<std::time::Instant> {
    spoken.lock().unwrap_or_else(|p| p.into_inner()).iter().filter(|(_, _, aside)| !aside).map(|(_, at, _)| *at).max()
}

/// Whether the last thing queued to be said is an aside, so what's playing
/// now is "one sec" and not an answer.
pub fn saying_aside(spoken: &SpokenLog) -> bool {
    spoken.lock().unwrap_or_else(|p| p.into_inner()).back().is_some_and(|(_, _, aside)| *aside)
}

pub fn is_echo(transcript: &str, spoken: &SpokenLog) -> bool {
    let words = |s: &str| -> String {
        s.to_lowercase()
            .chars()
            .map(|c| if c.is_alphanumeric() || c == '\'' { c } else { ' ' })
            .collect::<String>()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    };
    // A sound the microphone adds before or after ("Ah, ready to keep.")
    // isn't something it said, so it's left out.
    let heard = words(transcript);
    let heard = heard.split(' ').filter(|w| !matches!(*w, "ah" | "oh" | "uh" | "um" | "hmm" | "mm")).collect::<Vec<_>>().join(" ");
    let compact = |s: &str| -> String { s.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase() };
    let heard_compact = compact(&heard);
    let one_word = heard.split(' ').count() < 2;
    let recent = spoken.lock().unwrap_or_else(|p| p.into_inner());
    recent
        .iter()
        .filter(|(_, at, _)| at.elapsed() < std::time::Duration::from_secs(20))
        .any(|(text, _, _)| {
            let said = words(text);
            if !one_word {
                return said.contains(&heard) || compact(text).contains(&heard_compact) || mostly_said(&heard, &said);
            }
            // One word: only a piece of something MAVIS read out (part of a
            // file name), never a word it said whole, so "stop" still
            // interrupts.
            heard_compact.len() >= 4
                && compact(text).contains(&heard_compact)
                && !said.split(' ').any(|w| w == heard)
        })
}

/// Stopping, pausing and resuming what's being said; shared with the
/// listener that does it on request.
#[derive(Clone)]
struct TtsControl {
    kill_tx: mpsc::Sender<()>,
    current_pid: Arc<AtomicU32>,
    /// Playback is suspended, waiting to be resumed or killed.
    paused: Arc<AtomicBool>,
}

impl TtsControl {
    async fn interrupt(&self) {
        let pid = self.current_pid.load(Ordering::SeqCst);
        if pid != 0 {
            // CONT first: a paused player is stopped, and a stopped
            // process doesn't act on SIGTERM until it runs again.
            let _ = Command::new("kill").arg("-CONT").arg(pid.to_string()).output().await;
            let _ = Command::new("kill").arg("-15").arg(pid.to_string()).output().await;
        }
        self.paused.store(false, Ordering::SeqCst);
        let _ = self.kill_tx.try_send(());
    }

    /// Silence playback without losing it. SIGSTOP suspends the player
    /// mid-sample; SIGCONT picks up exactly where it stopped. Between
    /// sentences (nothing playing yet) the flag alone holds the next one
    /// back: ignoring the pause there let MAVIS start over the user.
    async fn pause(&self) {
        if self.paused.swap(true, Ordering::SeqCst) {
            return;
        }
        let pid = self.current_pid.load(Ordering::SeqCst);
        if pid != 0 {
            let _ = Command::new("kill").arg("-STOP").arg(pid.to_string()).output().await;
        }
    }

    async fn resume(&self) {
        if !self.paused.swap(false, Ordering::SeqCst) {
            return;
        }
        let pid = self.current_pid.load(Ordering::SeqCst);
        if pid != 0 {
            let _ = Command::new("kill").arg("-CONT").arg(pid.to_string()).output().await;
        }
    }

    /// A pause is provisional: MAVIS goes quiet at once, but the reply is
    /// kept in case what interrupted it turns out to be its own voice
    /// coming back through the microphone. The transcript decides —
    /// TtsResume carries on, a TtsInterrupt without `pause` ends it.
    fn listen(self, bus: Arc<EventBus>) {
        let mut rx = bus.subscribe();
        tokio::spawn(async move {
            loop {
                match rx.recv().await {
                    Ok(event) if event.event_type == EventType::TtsInterrupt => {
                        if event.payload["pause"] == true {
                            info!("Executor: pausing playback");
                            self.pause().await;
                        } else {
                            info!("Executor: TTS interrupt received — draining queue");
                            self.interrupt().await;
                        }
                    }
                    Ok(event) if event.event_type == EventType::TtsResume => {
                        info!("Executor: resuming playback");
                        self.resume().await;
                    }
                    Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        });
    }
}

#[derive(Clone)]
struct TtsQueue {
    spoken: SpokenLog,
    queue_tx: mpsc::UnboundedSender<(String, SpokenLog)>,
    control: TtsControl,
    queue_depth: Arc<AtomicUsize>,
    /// Media players MAVIS paused to be heard, to resume when it's done.
    held_media: Arc<std::sync::Mutex<Vec<String>>>,
    /// The user is controlling playback in this reply; leave it alone.
    hands_off: Arc<AtomicBool>,
    /// Something was done since the voice last finished: the orb's
    /// flourish is for that, not for every reply.
    worked: Arc<AtomicBool>,
}

impl TtsQueue {
    fn new(bus: Arc<EventBus>, tts_active: Arc<AtomicBool>) -> Self {
        let (queue_tx, mut queue_rx) = mpsc::unbounded_channel::<(String, SpokenLog)>();
        let (kill_tx, mut kill_rx) = mpsc::channel::<()>(1);
        let current_pid = Arc::new(AtomicU32::new(0));
        let pid_for_task = current_pid.clone();
        let bus_clone = bus.clone();
        let tts_active_clone = tts_active.clone();
        let queue_depth = Arc::new(AtomicUsize::new(0));
        let queue_depth_for_task = queue_depth.clone();
        let paused = Arc::new(AtomicBool::new(false));
        let paused_for_task = paused.clone();
        let held_media: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
        let held_for_task = held_media.clone();
        let hands_off = Arc::new(AtomicBool::new(false));
        let hands_off_for_task = hands_off.clone();
        let worked = Arc::new(AtomicBool::new(false));
        let worked_for_task = worked.clone();

        tokio::spawn(async move {
            while let Some((text, spoken)) = queue_rx.recv().await {
                while kill_rx.try_recv().is_ok() {}

                // Music or a video under MAVIS's voice drowned it out and
                // read as someone interrupting. Pause it while MAVIS talks.
                let none_held = held_for_task.lock().map(|h| h.is_empty()).unwrap_or(true);
                if none_held && !hands_off_for_task.load(Ordering::SeqCst) {
                    let players = pause_playing_media().await;
                    if !players.is_empty() {
                        info!("Executor: paused {} while speaking", players.join(", "));
                        // Checked again: if the user's own "pause" or "resume"
                        // landed meanwhile, their command decides, not this.
                        if !hands_off_for_task.load(Ordering::SeqCst) {
                            if let Ok(mut held) = held_for_task.lock() {
                                *held = players;
                            }
                        }
                    }
                }

                tts_active_clone.store(true, Ordering::SeqCst);
                // A new item is never born paused, whatever happened to
                // the last one.
                paused_for_task.store(false, Ordering::SeqCst);
                // The orb shows speaking once the voice is heard, not while
                // the words are still being made.
                let (heard_tx, heard_rx) = tokio::sync::oneshot::channel::<()>();
                let bus_for_heard = Arc::clone(&bus_clone);
                let announce = tokio::spawn(async move {
                    if heard_rx.await.is_ok() {
                        Self::emit_state(&bus_for_heard, "speaking", false).await;
                    }
                });
                let mut sound = Sound { delay: output_delay().await, heard: Some(heard_tx) };

                let interrupted = Self::play_text(&text, &pid_for_task, &mut kill_rx, &paused_for_task, &mut sound).await;
                drop(sound);
                let _ = announce.await;
                finished_saying(&spoken, &text);
                let was_last = queue_depth_for_task.fetch_sub(1, Ordering::SeqCst) == 1;

                if interrupted {
                    // Media stays paused: the user is talking, and their
                    // reply's end resumes it (or "stop" leaves it quiet).
                    let mut drained = 0;
                    while queue_rx.try_recv().is_ok() {
                        drained += 1;
                    }
                    if drained > 0 {
                        queue_depth_for_task.fetch_sub(drained, Ordering::SeqCst);
                    }
                    hands_off_for_task.store(false, Ordering::SeqCst);
                    tts_active_clone.store(false, Ordering::SeqCst);
                    Self::emit_state(&bus_clone, "idle", false).await;
                    continue;
                }

                // "One moment" said, the answer still coming: the orb goes
                // back to thinking, not idle, and media stays paused for it.
                if was_last && saying_aside(&spoken) {
                    tts_active_clone.store(false, Ordering::SeqCst);
                    Self::emit_state(&bus_clone, "thinking", false).await;
                    continue;
                }

                if was_last {
                    let held = held_for_task.lock().map(|mut h| std::mem::take(&mut *h)).unwrap_or_default();
                    resume_media(&held).await;
                    hands_off_for_task.store(false, Ordering::SeqCst);
                    // The voice has stopped: what's said now is a reply, not
                    // talking over MAVIS. The orb's flourish is only a look.
                    tts_active_clone.store(false, Ordering::SeqCst);
                    let flourish = worked_for_task.swap(false, Ordering::SeqCst);
                    Self::emit_state(&bus_clone, "celebrating", flourish).await;
                    // Cut short when more is queued: the question after an
                    // answer waited out the flourish, 3 s of silence.
                    for _ in 0..24 {
                        if queue_depth_for_task.load(Ordering::SeqCst) > 0 {
                            break;
                        }
                        sleep(Duration::from_millis(50)).await;
                    }
                }

                // More to say: the orb stays speaking while the next
                // sentence is made, rather than flicking to thinking.
                if was_last {
                    tts_active_clone.store(false, Ordering::SeqCst);
                    Self::emit_state(&bus_clone, "idle", false).await;
                }
            }

            tts_active_clone.store(false, Ordering::SeqCst);
            Self::emit_state(&bus_clone, "idle", false).await;
        });

        let control = TtsControl { kill_tx, current_pid, paused };
        control.clone().listen(bus);
        Self {
            spoken: SpokenLog::default(),
            queue_tx,
            control,
            queue_depth,
            held_media,
            hands_off,
            worked,
        }
    }

    /// The user took charge of playback (paused it, started something
    /// new), so nothing MAVIS paused should come back on its own.
    fn release_media(&self) {
        self.hands_off.store(true, Ordering::SeqCst);
        if let Ok(mut held) = self.held_media.lock() {
            held.clear();
        }
    }

    fn say(&self, text: &str, aside: bool) {
        {
            let mut spoken = self.spoken.lock().unwrap_or_else(|p| p.into_inner());
            spoken.push_back((text.to_string(), std::time::Instant::now(), aside));
            while spoken.len() > 8 {
                spoken.pop_front();
            }
        }
        self.queue_depth.fetch_add(1, Ordering::SeqCst);
        let _ = self.queue_tx.send((text.to_string(), self.spoken.clone()));
    }

    async fn interrupt(&self) {
        self.control.interrupt().await;
    }

    async fn play_text(
        text: &str,
        current_pid: &Arc<AtomicU32>,
        kill_rx: &mut mpsc::Receiver<()>,
        paused: &Arc<AtomicBool>,
        sound: &mut Sound,
    ) -> bool {
        let use_kokoro = voice_engine() != "piper";
        // "Wolfram|Alpha": a bar isn't read as a word, and put the voice off.
        let text = &text.replace('|', " ");

        let result = if use_kokoro {
            Self::play_kokoro(text, current_pid, kill_rx, paused, sound).await
        } else {
            Self::play_piper(text, current_pid, kill_rx, paused, sound).await
        };

        match result {
            Ok(interrupted) => interrupted,
            Err(e) => {
                warn!("TTS playback error: {}", e);
                false
            }
        }
    }

    /// Speak with Kokoro one sentence at a time, preparing the next while
    /// the current one plays, so a long reply starts as soon as its first
    /// sentence is ready.
    async fn play_kokoro(
        text: &str,
        current_pid: &Arc<AtomicU32>,
        kill_rx: &mut mpsc::Receiver<()>,
        paused: &Arc<AtomicBool>,
        sound: &mut Sound,
    ) -> Result<bool> {
        let sentences = speakable_sentences(text);
        let (tx, mut rx) = mpsc::channel::<Result<Vec<u8>>>(2);
        let synth = tokio::spawn(async move {
            for sentence in sentences {
                let audio = synthesize_via_worker(&sentence).await;
                let failed = audio.is_err();
                if tx.send(audio).await.is_err() || failed {
                    break;
                }
            }
        });

        let mut spoken = 0usize;
        // Each sentence's level runs to its end, a moment after its player
        // does; the next one's starts as late, so they hand over in time.
        let mut voices: Vec<tokio::task::JoinHandle<()>> = Vec::new();
        while let Some(audio) = rx.recv().await {
            let bytes = match audio {
                Ok(bytes) => bytes,
                Err(e) if spoken == 0 => {
                    synth.abort();
                    warn!("Kokoro synthesis failed ({}), falling back to Piper", e);
                    return Self::play_piper(text, current_pid, kill_rx, paused, sound).await;
                }
                Err(e) => {
                    warn!("Kokoro synthesis failed mid-reply ({})", e);
                    break;
                }
            };

            // A pause between sentences holds the next one back too.
            while paused.load(Ordering::SeqCst) {
                tokio::select! {
                    _ = sleep(Duration::from_millis(50)) => {}
                    _ = kill_rx.recv() => {
                        synth.abort();
                        return Ok(true);
                    }
                }
            }

            let wav_path = crate::util::runtime_dir().join(format!("mavis_tts_kokoro_{}.wav", spoken % 2));
            tokio::fs::write(&wav_path, &bytes).await?;
            let mut child = spawn_audio_player(&wav_path).await?;
            if let Some(pid) = child.id() {
                current_pid.store(pid, Ordering::SeqCst);
            }
            voices.push(tokio::spawn(follow_voice(loudness(&bytes), paused.clone(), sound.delay, sound.heard.take())));
            let killed = tokio::select! {
                result = child.wait() => {
                    if let Err(e) = result {
                        warn!("Audio playback error: {}", e);
                    }
                    false
                }
                _ = kill_rx.recv() => {
                    let _ = child.kill().await;
                    true
                }
            };
            current_pid.store(0, Ordering::SeqCst);
            let _ = tokio::fs::remove_file(&wav_path).await;
            if killed {
                synth.abort();
                voices.iter().for_each(|v| v.abort());
                crate::ui::set_voice_level(0.0);
                return Ok(true);
            }
            spoken += 1;
        }
        let killed = spoken > 0 && still_heard(sound.delay, kill_rx).await;
        voices.iter().for_each(|v| v.abort());
        crate::ui::set_voice_level(0.0);
        Ok(killed)
    }

    async fn play_piper(
        text: &str,
        current_pid: &Arc<AtomicU32>,
        kill_rx: &mut mpsc::Receiver<()>,
        paused: &Arc<AtomicBool>,
        sound: &mut Sound,
    ) -> Result<bool> {
        let home = std::env::var("HOME").unwrap_or_default();
        let voice_model = std::env::var("MAVIS_VOICE_MODEL").unwrap_or_else(|_| {
            let name = chosen_voice(None, crate::listen::setting("voice_out", "piper_voice"), "en_US-lessac-medium");
            format!("{}/.local/share/piper-voices/{}.onnx", home, name)
        });
        let model_path = Path::new(&voice_model);
        let json_path = model_path.with_extension("onnx.json");

        if !model_path.exists() || !json_path.exists() {
            if let Some(heard) = sound.heard.take() {
                let _ = heard.send(());
            }
            fallback_say_blocking(text).await?;
            return Ok(false);
        }

        let wav_path = crate::util::runtime_dir().join("mavis_tts_piper.wav");
        run_piper_to_file(text, &voice_model, &wav_path).await?;

        let mut child = spawn_audio_player(&wav_path).await?;
        if let Some(pid) = child.id() {
            current_pid.store(pid, Ordering::SeqCst);
        }
        let bytes = tokio::fs::read(&wav_path).await.unwrap_or_default();
        let voice = tokio::spawn(follow_voice(loudness(&bytes), paused.clone(), sound.delay, sound.heard.take()));

        let mut interrupted = tokio::select! {
            result = child.wait() => {
                if let Err(e) = result {
                    warn!("Audio playback error: {}", e);
                }
                false
            }
            _ = kill_rx.recv() => {
                let _ = child.kill().await;
                true
            }
        };
        if !interrupted {
            interrupted = still_heard(sound.delay, kill_rx).await;
        }

        voice.abort();
        crate::ui::set_voice_level(0.0);
        current_pid.store(0, Ordering::SeqCst);
        let _ = tokio::fs::remove_file(&wav_path).await;
        Ok(interrupted)
    }

    /// The voice's own states, marked as the voice's: they decide when
    /// the orb is speaking. `flourish`: something was done, so the end
    /// shows it.
    async fn emit_state(bus: &Arc<EventBus>, state: &str, flourish: bool) {
        let event = Event {
            id: uuid::Uuid::new_v4(),
            timestamp: chrono::Utc::now(),
            source: "executor".to_string(),
            event_type: EventType::UiStateChange,
            payload: serde_json::json!({ "state": state, "voice": true, "flourish": flourish }),
        };
        bus.publish(event);
    }
}

// ---------------------------------------------------------------------
// Audio helpers
// ---------------------------------------------------------------------

/// Pause every media player that's playing; returns their names.
/// Any player that speaks MPRIS counts, so no app is named here.
async fn pause_playing_media() -> Vec<String> {
    let mut paused = Vec::new();
    for player in crate::system::dbus::media_players().await.unwrap_or_default() {
        if crate::system::dbus::player_status(&player).await.as_deref() == Some("Playing")
            && crate::system::dbus::player_call(&player, "Pause").await
        {
            paused.push(player);
        }
    }
    paused
}

async fn resume_media(players: &[String]) {
    for player in players {
        crate::system::dbus::player_call(player, "Play").await;
    }
}

/// One loudness reading per this much audio.
const VOICE_STEP: Duration = Duration::from_millis(20);

/// How loud a WAV is every VOICE_STEP, 0–1 against its loudest moment,
/// for the orb to move with MAVIS's voice. Empty if it can't be read.
fn loudness(wav: &[u8]) -> Vec<f32> {
    let u16_at = |i: usize| wav.get(i..i + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
    let u32_at = |i: usize| wav.get(i..i + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    if wav.get(0..4) != Some(b"RIFF") || wav.get(8..12) != Some(b"WAVE") {
        return Vec::new();
    }
    let (mut format, mut channels, mut rate, mut bits) = (0, 0, 0, 0);
    let mut at = 12;
    let mut data: &[u8] = &[];
    while let (Some(id), Some(len)) = (wav.get(at..at + 4), u32_at(at + 4)) {
        let body = at + 8;
        let end = (body + len as usize).min(wav.len());
        match id {
            b"fmt " => {
                format = u16_at(body).unwrap_or(0);
                channels = u16_at(body + 2).unwrap_or(0) as usize;
                rate = u32_at(body + 4).unwrap_or(0) as usize;
                bits = u16_at(body + 14).unwrap_or(0);
            }
            b"data" => data = &wav[body..end],
            _ => {}
        }
        at = end + (len as usize & 1);
    }
    let samples: Vec<f32> = match (format, bits) {
        (1, 16) => data.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b) as f32 / 32768.0).collect(),
        (3, 32) => data.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect(),
        _ => return Vec::new(),
    };
    let per_step = (rate * channels * VOICE_STEP.as_millis() as usize / 1000).max(1);
    let rms: Vec<f32> = samples
        .chunks(per_step)
        .map(|c| (c.iter().map(|s| s * s).sum::<f32>() / c.len() as f32).sqrt())
        .collect();
    let loudest = rms.iter().cloned().fold(0.01, f32::max);
    rms.into_iter().map(|v| v / loudest).collect()
}

/// A reply being played: how long its sound takes to reach the speaker,
/// and who to tell once it's heard.
struct Sound {
    delay: Duration,
    heard: Option<tokio::sync::oneshot::Sender<()>>,
}

/// How long sound takes from the player to the speaker: `[orb]
/// voice_delay_ms` if set, else about 300 ms for a Bluetooth speaker and
/// 100 for the computer's own.
async fn output_delay() -> Duration {
    if let Some(ms) = crate::listen::setting("orb", "voice_delay_ms").and_then(|v| v.trim().parse::<u64>().ok()) {
        return Duration::from_millis(ms.min(2000));
    }
    let run = Command::new("wpctl").args(["inspect", "@DEFAULT_AUDIO_SINK@"]).kill_on_drop(true).output();
    let bluetooth = match tokio::time::timeout(Duration::from_secs(2), run).await {
        Ok(Ok(out)) => is_bluetooth(&String::from_utf8_lossy(&out.stdout)),
        _ => false,
    };
    Duration::from_millis(if bluetooth { 300 } else { 100 })
}

/// Whether `wpctl inspect` describes a Bluetooth output.
fn is_bluetooth(inspected: &str) -> bool {
    inspected.lines().any(|l| {
        let l = l.trim().trim_start_matches('*').trim();
        (l.starts_with("node.name") || l.starts_with("device.api")) && l.contains("bluez")
    })
}

/// The last word still coming out of the speaker after the player ends.
/// True if MAVIS was stopped meanwhile.
async fn still_heard(delay: Duration, kill_rx: &mut mpsc::Receiver<()>) -> bool {
    tokio::select! {
        _ = sleep(delay) => false,
        _ = kill_rx.recv() => true,
    }
}

/// Tell the orb how loud MAVIS is, in step with what the speaker plays:
/// `delay` after the player starts, when it also says it's heard. Holds
/// still while playback is paused.
async fn follow_voice(levels: Vec<f32>, paused: Arc<AtomicBool>, delay: Duration, heard: Option<tokio::sync::oneshot::Sender<()>>) {
    sleep(delay).await;
    if let Some(heard) = heard {
        let _ = heard.send(());
    }
    let mut played = Duration::ZERO;
    let mut last = std::time::Instant::now();
    let mut tick = tokio::time::interval(VOICE_STEP / 2);
    loop {
        tick.tick().await;
        let now = std::time::Instant::now();
        if !paused.load(Ordering::SeqCst) {
            played += now - last;
        }
        last = now;
        let step = (played.as_millis() / VOICE_STEP.as_millis()) as usize;
        let level = if paused.load(Ordering::SeqCst) { 0.0 } else { levels.get(step).copied().unwrap_or(0.0) };
        crate::ui::set_voice_level(level);
        if step >= levels.len() {
            return;
        }
    }
}

/// Spawn the first available audio player backend. Returns the Child handle.
async fn spawn_audio_player(path: &Path) -> Result<tokio::process::Child> {
    if !path.exists() {
        return Err(anyhow::anyhow!("WAV file does not exist: {:?}", path));
    }

    // MAVIS_AUDIO_OUTPUT, not MAVIS_AUDIO_DEVICE: the latter names the
    // *microphone*, and passing it here asked the player to output to a
    // capture device, which silently broke playback for anyone who set it.
    // The flags differ per player too — pw-play takes --target, not
    // --device, which was the second half of the same bug.
    let device_arg = std::env::var("MAVIS_AUDIO_OUTPUT").ok();

    let backends: [(&str, Vec<String>); 3] = [
        ("pw-play", {
            let mut args = vec![path.to_string_lossy().to_string()];
            if let Some(ref dev) = device_arg {
                args.extend_from_slice(&["--target".to_string(), dev.clone()]);
            }
            args
        }),
        ("paplay", {
            let mut args = vec![path.to_string_lossy().to_string()];
            if let Some(ref dev) = device_arg {
                args.extend_from_slice(&["--device".to_string(), dev.clone()]);
            }
            args
        }),
        ("aplay", {
            let mut args = vec![];
            if let Some(ref dev) = device_arg {
                args.extend_from_slice(&["-D".to_string(), dev.clone()]);
            }
            args.push(path.to_string_lossy().to_string());
            args
        }),
    ];

    for (cmd, args) in backends {
        debug!("Trying audio backend: {}", cmd);
        match Command::new(cmd).args(&args).spawn() {
            Ok(child) => {
                info!("Audio playback spawned via {} (pid={:?}, device={:?})", cmd, child.id(), device_arg);
                return Ok(child);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                debug!("{} not found in PATH, skipping", cmd);
            }
            Err(e) => {
                warn!("{} spawn error: {}", cmd, e);
            }
        }
    }

    Err(anyhow::anyhow!(
        "All audio playback backends failed. \
         Install one of: pw-play (pipewire), paplay (pulseaudio), aplay (alsa-utils)."
    ))
}

/// The voice that speaks: the environment's, else the chosen one
/// (`[voice_out] voice` or `piper_voice`), else the default. Only voice
/// names, or a mix of them by shares, are taken: no slashes, as a name
/// ends up in a file path.
fn chosen_voice(env: Option<String>, setting: Option<String>, default: &str) -> String {
    [env, setting]
        .into_iter()
        .flatten()
        .map(|v| v.trim().to_string())
        .find(|v| !v.is_empty() && v.chars().all(|c| c.is_ascii_alphanumeric() || "_-*+.".contains(c)))
        .unwrap_or_else(|| default.to_string())
}

/// Which voice speaks: MAVIS_TTS_ENGINE, else `[voice_out] engine` (as
/// chosen for this computer), else Kokoro.
pub fn voice_engine() -> String {
    std::env::var("MAVIS_TTS_ENGINE")
        .ok()
        .or_else(|| crate::listen::setting("voice_out", "engine"))
        .map(|v| v.trim().to_lowercase())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "kokoro".into())
}

/// Piper beside the worker's Python (it comes with the worker), else
/// whichever is on PATH.
fn piper_program(python: &str, exists: impl Fn(&Path) -> bool) -> PathBuf {
    Path::new(python)
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .map(|dir| dir.join("piper"))
        .filter(|piper| exists(piper))
        .unwrap_or_else(|| PathBuf::from("piper"))
}

/// Run piper synthesis to a WAV file (no playback).
async fn run_piper_to_file(text: &str, voice_model: &str, wav_path: &Path) -> Result<()> {
    let program = piper_program(&crate::bridge::worker_bridge::worker_python(), |p| p.exists());
    let mut child = Command::new(program)
        .args([
            "--model",
            voice_model,
            "--output_file",
            &wav_path.to_string_lossy(),
            "--length-scale",
            "1.15",
            "--sentence-silence",
            "0.25",
        ])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| anyhow::anyhow!("failed to spawn piper: {}", e))?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(text.as_bytes())
            .await
            .map_err(|e| anyhow::anyhow!("failed to write to piper stdin: {}", e))?;
    }

    let output = child
        .wait_with_output()
        .await
        .map_err(|e| anyhow::anyhow!("piper process error: {}", e))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(anyhow::anyhow!("piper synthesis failed: {}", stderr));
    }

    if !wav_path.exists() {
        return Err(anyhow::anyhow!("Piper did not produce an output WAV file"));
    }

    Ok(())
}

/// Fallback TTS via spd-say or espeak. Blocks until speech has finished.
///
/// Each one is tried in turn: minimal installs often have espeak-ng without
/// speech-dispatcher. `spd-say` gets `--wait`, or it hands the text over and
/// exits at once, and the microphone would hear MAVIS still talking.
async fn fallback_say_blocking(text: &str) -> Result<()> {
    let candidates: [(&str, &[&str]); 3] =
        [("spd-say", &["--wait"]), ("espeak-ng", &[]), ("espeak", &[])];
    for (tts, flags) in candidates {
        let mut child = match Command::new(tts)
            .args(flags)
            .arg(text)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
        {
            Ok(c) => c,
            Err(_) => continue, // not installed — try the next one
        };
        match child.wait().await {
            Ok(status) if status.success() => {
                info!("TTS via {}: {}", tts, text);
                return Ok(());
            }
            Ok(status) => warn!("Executor: {} exited with {}, trying next", tts, status),
            Err(e) => warn!("Executor: {} wait error: {}, trying next", tts, e),
        }
    }
    info!("Executor: no TTS binary found, logging only: {}", text);
    Ok(())
}

/// Split a reply into sentences to speak one by one. Fragments under 25
/// characters ride along with the next ("Okay." "Dr. Smith") so speech
/// isn't chopped into pieces. Other scripts' sentence ends count too: the
/// danda (।) and Arabic question mark before a space, and the full-width
/// marks of Chinese and Japanese, which have no space after them.
fn speakable_sentences(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut current = String::new();
    let chars: Vec<char> = text.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        current.push(c);
        let ends = (matches!(c, '.' | '!' | '?' | '।' | '॥' | '؟') && chars.get(i + 1).is_none_or(|n| n.is_whitespace()))
            || matches!(c, '。' | '！' | '？');
        if ends && current.trim().chars().count() >= 25 {
            out.push(current.trim().to_string());
            current.clear();
        }
    }
    let rest = current.trim();
    if !rest.is_empty() {
        match out.last_mut() {
            // A short tail joins the sentence before it.
            Some(last) if rest.chars().count() < 25 => {
                last.push(' ');
                last.push_str(rest);
            }
            _ => out.push(rest.to_string()),
        }
    }
    // The voice starts once its first part is made: a long first sentence
    // is split where a speaker would pause anyway, so it starts sooner.
    if let Some(first) = out.first().filter(|f| f.chars().count() > 70).cloned() {
        let pause = [", ", " — ", "; ", " - "]
            .iter()
            .filter_map(|p| first.match_indices(p).map(|(i, m)| i + m.len()).find(|&i| first[..i].chars().count() >= 25 && first[i..].chars().count() >= 25))
            .min();
        if let Some(at) = pause {
            out[0] = first[at..].trim().to_string();
            out.insert(0, first[..at].trim().to_string());
        }
    }
    out
}

/// Synthesize text via the Python worker (Kokoro). Returns raw WAV bytes.
async fn synthesize_via_worker(text: &str) -> Result<Vec<u8>> {
    use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::UnixStream;
    use tokio::time::{timeout, Duration};

    let voice = chosen_voice(std::env::var("MAVIS_KOKORO_VOICE").ok(), crate::listen::setting("voice_out", "voice"), "af_heart");

    let request = serde_json::json!({
        "type": "WorkerRequest",
        "payload": {
            "request_type": "tts",
            "text": text,
            "voice": voice,
        }
    });
    let req_str = request.to_string();
    let req_bytes = req_str.as_bytes();

    let response_str = timeout(Duration::from_secs(20), async {
        let mut stream = UnixStream::connect(crate::util::worker_socket()).await?;
        stream.write_all(&(req_bytes.len() as u32).to_le_bytes()).await?;
        stream.write_all(req_bytes).await?;
        stream.flush().await?;

        let mut len_buf = [0u8; 4];
        stream.read_exact(&mut len_buf).await?;
        let resp_len = u32::from_le_bytes(len_buf) as usize;
        let mut resp_buf = vec![0u8; resp_len];
        stream.read_exact(&mut resp_buf).await?;
        Ok::<_, std::io::Error>(String::from_utf8_lossy(&resp_buf).to_string())
    })
    .await
    .map_err(|_| anyhow::anyhow!("TTS worker request timed out"))??;

    let resp_json: serde_json::Value = serde_json::from_str(&response_str)?;

    if let Some(err) = resp_json.get("payload").and_then(|p| p.get("error")) {
        anyhow::bail!("worker TTS error: {}", err);
    }

    let audio_b64 = resp_json
        .get("payload")
        .and_then(|p| p.get("result"))
        .and_then(|r| r.get("audio"))
        .and_then(|a| a.as_str())
        .ok_or_else(|| anyhow::anyhow!("worker TTS response missing audio field"))?;

    B64.decode(audio_b64)
        .map_err(|e| anyhow::anyhow!("failed to decode TTS audio: {}", e))
}

#[cfg(test)]
mod tests {

    #[test]
    fn piper_comes_from_the_workers_environment() {
        let here = |p: &Path| p == Path::new("/alpha/.venv/bin/piper");
        assert_eq!(piper_program("/alpha/.venv/bin/python3", here), PathBuf::from("/alpha/.venv/bin/piper"));
        assert_eq!(piper_program("/beta/bin/python3", here), PathBuf::from("piper"));
        // A bare name has no folder: never a file called piper in the current one.
        assert_eq!(piper_program("python3", |_| true), PathBuf::from("piper"));
    }

    #[test]
    fn a_search_that_found_nothing_is_no_failure() {
        assert!(found_nothing("exit 1: "));
        assert!(found_nothing("exit 1:"));
        assert!(!found_nothing("exit 1: error: target not found"));
        assert!(!found_nothing("exit 2: "));
    }

    #[test]
    fn the_sandbox_writes_only_to_the_home_folder() {
        let home = Path::new("/home/alpha");
        let mounts = [PathBuf::from("/"), PathBuf::from("/home/alpha/usb"), PathBuf::from("/mnt/data")];
        let hidden = [PathBuf::from("/run/mavis")];
        let args = sandbox_args(home, Some(Path::new("/run/user/1000")), &mounts, true, &hidden).join(" ");
        assert_eq!(
            args,
            "--ro-bind / / --dev-bind /dev /dev --proc /proc --bind /tmp /tmp --bind /home/alpha /home/alpha \
             --ro-bind /home/alpha/usb /home/alpha/usb --bind /run/user/1000 /run/user/1000 \
             --tmpfs /run/mavis --die-with-parent --chdir /home/alpha --"
        );
        let offline = sandbox_args(home, None, &mounts, false, &[]);
        assert!(offline.contains(&"--unshare-net".to_string()));
    }

    /// Where bubblewrap runs, a command can't write outside the folder
    /// it was given, even where the user could.
    #[test]
    fn a_sandboxed_command_cant_write_outside_home() {
        if !sandbox_ready() {
            return;
        }
        let base = std::env::current_dir().unwrap().join(format!("target/sandbox-check-{}", std::process::id()));
        let (home, outside, hidden) = (base.join("home"), base.join("outside"), base.join("sockets"));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::create_dir_all(&hidden).unwrap();
        std::fs::write(hidden.join("root.sock"), "").unwrap();
        let run = |command: &str| {
            std::process::Command::new("bwrap")
                .args(sandbox_args(&home, None, &[PathBuf::from("/")], false, std::slice::from_ref(&hidden)))
                .args(["sh", "-c", command])
                .stderr(std::process::Stdio::null())
                .status()
                .unwrap()
                .success()
        };
        assert!(run(&format!("touch '{}'", home.join("alpha").display())));
        assert!(!run(&format!("touch '{}'", outside.join("beta").display())));
        assert!(home.join("alpha").exists() && !outside.join("beta").exists());
        // MAVIS's own sockets can't be seen, so can't be reached.
        assert!(!run(&format!("[ -e '{}' ]", hidden.join("root.sock").display())));
        // Offline: only the loopback device is there.
        assert!(run("[ \"$(tail -n +3 /proc/net/dev | cut -d: -f1 | tr -d ' ')\" = lo ]"));
        let _ = std::fs::remove_dir_all(&base);
    }

    /// An app MAVIS opens isn't in MAVIS's process group, so Ctrl+C in
    /// MAVIS's terminal (sent to that group) doesn't close it.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn opened_apps_outlive_mavis() {
        let group = |pid: &str| -> String {
            let stat = std::fs::read_to_string(format!("/proc/{}/stat", pid)).unwrap();
            // Fields after the name in brackets: state, parent, group.
            stat.rsplit(')').next().unwrap().split_whitespace().nth(2).unwrap().to_string()
        };
        let mut child = launcher("sleep").arg("5").spawn().unwrap();
        let pid = child.id().unwrap().to_string();
        assert_ne!(group(&pid), group("self"), "in MAVIS's own group");
        assert_eq!(group(&pid), pid, "leads its own group");
        let _ = child.kill().await;
    }

    use super::*;

    /// A mono 16-bit WAV: `quiet` seconds of silence, then `loud` of a tone.
    fn wav(rate: u32, quiet: f32, loud: f32) -> Vec<u8> {
        let mut samples: Vec<i16> = vec![0; (rate as f32 * quiet) as usize];
        samples.extend((0..(rate as f32 * loud) as usize).map(|i| ((i as f32 * 0.3).sin() * 20000.0) as i16));
        let data: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut out = b"RIFF".to_vec();
        out.extend((36 + data.len() as u32).to_le_bytes());
        out.extend(b"WAVEfmt ");
        out.extend(16u32.to_le_bytes());
        out.extend(1u16.to_le_bytes()); // PCM
        out.extend(1u16.to_le_bytes()); // mono
        out.extend(rate.to_le_bytes());
        out.extend((rate * 2).to_le_bytes());
        out.extend(2u16.to_le_bytes());
        out.extend(16u16.to_le_bytes());
        out.extend(b"data");
        out.extend((data.len() as u32).to_le_bytes());
        out.extend(data);
        out
    }

    #[test]
    fn loudness_follows_the_audio_every_20_ms() {
        let levels = loudness(&wav(24000, 0.1, 0.1));
        assert_eq!(levels.len(), 10);
        assert!(levels[..5].iter().all(|l| *l < 0.01), "silence: {:?}", levels);
        assert!(levels[5..].iter().all(|l| *l > 0.9), "tone: {:?}", levels);
    }

    #[test]
    fn loudness_of_something_that_isnt_a_wav_is_nothing() {
        assert!(loudness(b"not audio").is_empty());
        assert!(loudness(&[]).is_empty());
    }

    /// The accent comes from the setting unless the environment says
    /// otherwise; a name that isn't a plain voice name isn't used.
    #[test]
    fn the_chosen_voice_speaks() {
        assert_eq!(chosen_voice(None, Some("bf_emma".into()), "af_heart"), "bf_emma");
        assert_eq!(chosen_voice(Some("af_heart".into()), Some("bf_emma".into()), "af_heart"), "af_heart");
        assert_eq!(chosen_voice(None, None, "af_heart"), "af_heart");
        assert_eq!(chosen_voice(None, Some(" ".into()), "af_heart"), "af_heart");
        assert_eq!(chosen_voice(None, Some("../../alpha".into()), "en_US-lessac-medium"), "en_US-lessac-medium");
        // A mix of voices by their shares.
        let mix = "af_heart*0.25+bf_isabella*0.75";
        assert_eq!(chosen_voice(None, Some(mix.into()), "af_heart"), mix);
        assert_eq!(chosen_voice(None, Some("en_GB-cori-medium".into()), "en_US-lessac-medium"), "en_GB-cori-medium");
    }

    #[test]
    fn what_mavis_said_is_timed_from_when_it_finished() {
        let log = SpokenLog::default();
        let started = std::time::Instant::now() - Duration::from_secs(15);
        log.lock().unwrap().push_back(("A long reply.".into(), started, false));
        log.lock().unwrap().push_back(("Another.".into(), started, false));
        finished_saying(&log, "A long reply.");
        assert!(last_spoke(&log).unwrap().elapsed() < Duration::from_secs(1));
        assert_eq!(log.lock().unwrap()[1].1, started, "only what was said");
    }

    /// Paused before a sentence starts playing: held, and let go again.
    #[tokio::test]
    async fn a_pause_between_sentences_holds_the_next() {
        let (kill_tx, _kill_rx) = mpsc::channel(1);
        let control = TtsControl { kill_tx, current_pid: Arc::default(), paused: Arc::default() };
        control.pause().await;
        assert!(control.paused.load(Ordering::SeqCst), "the pause was ignored");
        control.resume().await;
        assert!(!control.paused.load(Ordering::SeqCst), "left paused for good");
    }

    /// "One sec" while it works isn't an answer: the user's follow-up to
    /// their own request isn't cut off by it.
    #[test]
    fn asides_are_not_answers() {
        let log = SpokenLog::default();
        assert!(last_spoke(&log).is_none());
        log.lock().unwrap().push_back(("Give me a sec.".into(), std::time::Instant::now(), true));
        assert!(last_spoke(&log).is_none());
        assert!(saying_aside(&log));
        log.lock().unwrap().push_back(("Done.".into(), std::time::Instant::now(), false));
        assert!(last_spoke(&log).is_some());
        assert!(!saying_aside(&log));
    }

    #[test]
    fn a_bluetooth_speaker_is_known_from_wpctl() {
        let alpha = "id 76, type PipeWire:Interface:Node\n  * node.name = \"bluez_output.B6_88_34_5C_6F_3F.1\"\n";
        let beta = "id 53, type PipeWire:Interface:Node\n    device.api = \"alsa\"\n  * node.name = \"alsa_output.pci-0000_05_00.6.analog-stereo\"\n";
        assert!(is_bluetooth(alpha));
        assert!(!is_bluetooth(beta));
    }

    #[test]
    fn its_own_voice_is_recognised_only_from_what_it_said() {
        let log = SpokenLog::default();
        log.lock().unwrap().push_back(("There were also 9 earlier changes. Ask me what changed to hear about them.".into(), std::time::Instant::now(), false));
        assert!(is_echo("Ask me what change...", &log));
        assert!(!is_echo("What changed on my system?", &log));
        assert!(!is_echo("Ask", &log), "one word says too little");

        log.lock().unwrap().push_back(("There you are. Ready to keep things moving?".into(), std::time::Instant::now(), false));
        assert!(is_echo("Ah, ready to keep.", &log));
        assert!(!is_echo("Ah, I'm ready.", &log));
    }

    /// A file name read out comes back as a piece of itself.
    #[test]
    fn a_piece_of_a_name_it_read_out_is_its_own_voice() {
        let log = SpokenLog::default();
        log.lock().unwrap().push_back((
            "Today, 3 files match their packages again: K_ABC123.json, P_RSA4096.json and notes. Stop by later.".into(),
            std::time::Instant::now(),
            false,
        ));
        assert!(is_echo("PRSA.", &log));
        assert!(!is_echo("Stop", &log), "a word it said whole may still be the user");
        assert!(!is_echo("Mavis", &log));
    }

    #[test]
    fn replies_are_spoken_a_sentence_at_a_time() {
        let parts = speakable_sentences(
            "Okay. The history of Linux starts in 1991. Linus Torvalds posted it to a newsgroup! Want more?",
        );
        assert_eq!(
            parts,
            [
                "Okay. The history of Linux starts in 1991.",
                "Linus Torvalds posted it to a newsgroup! Want more?",
            ]
        );
        // A long first sentence starts at its first pause; the rest don't split.
        let long = speakable_sentences(
            "That's the Linux kernel, the core part of Linux that connects hardware to software. It was made by Linus Torvalds in 1991, and is used all over.",
        );
        assert_eq!(
            long,
            [
                "That's the Linux kernel,",
                "the core part of Linux that connects hardware to software.",
                "It was made by Linus Torvalds in 1991, and is used all over.",
            ]
        );
        // Decimals and short replies stay whole.
        assert_eq!(speakable_sentences("Volume is at 0.5 now."), ["Volume is at 0.5 now."]);
        assert_eq!(speakable_sentences("Paused."), ["Paused."]);
        assert!(speakable_sentences("   ").is_empty());
        // Other scripts end sentences their own way.
        let nepali = speakable_sentences("आल्फा फाइल बन्द गरिएको छ, अब के गर्ने? बिटा फोल्डर पनि सफा गरिएको छ।");
        assert_eq!(nepali.len(), 2, "{:?}", nepali);
        let chinese = speakable_sentences("阿尔法文件已经关闭了，现在还需要做什么吗我可以继续帮忙。贝塔文件夹也已经整理好了，所有的东西都放回原来的地方了，没有其他问题了吗？");
        assert_eq!(chinese.len(), 2, "{:?}", chinese);
    }

    #[test]
    fn test_extract_actions_array() {
        let plan = serde_json::json!([{"type": "shell", "command": "echo hi"}]);
        let actions = Executor::extract_actions(&plan);
        assert_eq!(actions.len(), 1);
    }

    #[test]
    fn test_extract_actions_object_with_actions() {
        let plan = serde_json::json!({
            "actions": [{"type": "say", "text": "hello"}]
        });
        let actions = Executor::extract_actions(&plan);
        assert_eq!(actions.len(), 1);
    }

    #[test]
    fn test_extract_actions_single_object() {
        let plan = serde_json::json!({"type": "notify", "message": "test"});
        let actions = Executor::extract_actions(&plan);
        assert_eq!(actions.len(), 1);
    }

    /// A destructive command run through the executor can be undone.
    /// Its own sentence heard with a word wrong is still its own voice; the
    /// user saying something else is not.
    #[test]
    fn its_own_words_misheard_are_still_its_voice() {
        let log = SpokenLog::default();
        log.lock().unwrap().push_back(("Sure. Let me check aaa bbb days for you.".into(), std::time::Instant::now(), false));
        assert!(is_echo("Let me check aaa bbb one.", &log));
        assert!(!is_echo("Check the weather for me please.", &log));
        log.lock().unwrap().push_back(("Today's update removed abcdefgh and upgraded 10 packages.".into(), std::time::Instant::now(), false));
        assert!(is_echo("Update removed a lot.", &log));
        assert!(!is_echo("Which packages were upgraded today?", &log));
    }

    /// A plan runs only with the gate's seal for exactly that plan, once,
    /// and only if it's still as safe as when it was approved.
    #[tokio::test]
    async fn only_the_approved_plan_runs_once() {
        let seals = Arc::new(crate::safety::seal::Seals::default());
        let executor = Executor::new(Arc::new(EventBus::new()), Arc::new(AtomicBool::new(false)), std::env::temp_dir().join("mavis_exec_seal"))
            .with_seals(seals.clone());
        let approved = |plan: serde_json::Value, seal: String| Event {
            id: uuid::Uuid::new_v4(),
            timestamp: chrono::Utc::now(),
            source: "permission_gate".into(),
            event_type: EventType::PlanApproved,
            payload: serde_json::json!({ "plan": plan, "seal": seal }),
        };
        let plan = serde_json::json!([{"type": "shell", "command": "alphatool --go"}]);
        assert!(executor.check_approval(&approved(plan.clone(), String::new())).is_err(), "never through the gate");
        let seal = seals.seal(&plan, 4);
        let changed = serde_json::json!([{"type": "shell", "command": "alphatool --go --wipe"}]);
        assert!(executor.check_approval(&approved(changed, seal.clone())).is_err(), "changed after the yes");
        assert!(executor.check_approval(&approved(plan.clone(), seal.clone())).is_ok());
        assert!(executor.check_approval(&approved(plan.clone(), seal)).is_err(), "once only");

        // Checked again at the last moment: refused now, or riskier than approved.
        let deletes = serde_json::json!([{"type": "shell", "command": "rm -rf ~/alpha"}]);
        let seal = seals.seal(&deletes, 4);
        assert!(executor.check_approval(&approved(deletes, seal)).unwrap_err().contains("refused now"));
        let seal = seals.seal(&plan, 1);
        assert!(executor.check_approval(&approved(plan, seal)).unwrap_err().contains("riskier now"));
    }

    /// A slow command doesn't hold back what's said meanwhile.
    #[tokio::test]
    async fn speech_is_not_held_behind_a_command() {
        let bus = Arc::new(EventBus::new());
        let log = SpokenLog::default();
        let executor = Executor::new(bus, Arc::new(AtomicBool::new(false)), std::env::temp_dir().join("mavis_exec_slow"))
            .with_spoken_log(log.clone());
        let plan = |plan: serde_json::Value| Event {
            id: uuid::Uuid::new_v4(),
            timestamp: chrono::Utc::now(),
            source: "test".into(),
            event_type: EventType::PlanApproved,
            payload: serde_json::json!({ "plan": plan }),
        };
        let started = std::time::Instant::now();
        executor.handle_event(plan(serde_json::json!([{"type": "shell", "command": "sleep 2"}]))).await.unwrap();
        executor.handle_event(plan(serde_json::json!({"type": "say", "text": "One moment."}))).await.unwrap();
        assert!(started.elapsed() < Duration::from_millis(500), "waited for the command");
        assert!(log.lock().unwrap().iter().any(|(said, _, _)| said == "One moment."));
    }

    /// "Stop" with nothing playing pauses nothing, and that isn't a failure
    /// to tell: it was answered "that didn't work, no media player is open".
    #[tokio::test]
    async fn a_quiet_action_that_finds_nothing_to_do_is_not_a_failure() {
        let bus = Arc::new(EventBus::new());
        let mut rx = bus.subscribe();
        let executor = Executor::new(bus.clone(), Arc::new(AtomicBool::new(false)), std::env::temp_dir().join("mavis_exec_quiet"));
        let plan = serde_json::json!([{"type": "system", "op": "no_such_op", "quiet": true}]);
        executor.execute_plan(Event {
            id: uuid::Uuid::new_v4(),
            timestamp: chrono::Utc::now(),
            source: "test".into(),
            event_type: EventType::PlanApproved,
            payload: serde_json::json!({ "plan": plan }),
        })
        .await
        .unwrap();
        let mut done = None;
        while let Ok(e) = rx.try_recv() {
            if e.event_type == EventType::ActionComplete {
                done = Some(e.payload);
            }
        }
        assert_eq!(done.expect("ran")["success"], true);
    }

    /// An update runs for minutes: a root command isn't stopped at 30 s.
    #[test]
    fn root_commands_get_time_to_finish() {
        assert!(as_root("pkexec pacman -Syu --noconfirm") && as_root("sudo ls"));
        assert!(!as_root("df -h") && !as_root("echo pkexec"));
        assert!(ROOT_SHELL_TIMEOUT >= Duration::from_secs(30 * 60));
    }

    /// An update through the root service doesn't hold up opening an app.
    #[test]
    fn root_work_runs_beside_other_actions() {
        let step = |v: serde_json::Value| vec![v];
        assert!(runs_long(&step(serde_json::json!({"type": "root", "op": "update"}))));
        assert!(runs_long(&step(serde_json::json!({"type": "root", "op": "install", "packages": ["alpha"]}))));
        assert!(runs_long(&step(serde_json::json!({"type": "shell", "command": "pkexec systemctl restart alphad"}))));
        assert!(!runs_long(&step(serde_json::json!({"type": "app", "target": "alpha"}))));
        assert!(!runs_long(&step(serde_json::json!({"type": "shell", "command": "ls"}))));
    }

    /// A plan's outcome is handed on to be told, not spoken from here.
    #[tokio::test]
    async fn an_outcome_is_handed_on_to_be_told() {
        let bus = Arc::new(EventBus::new());
        let mut rx = bus.subscribe();
        let executor = Executor::new(bus, Arc::new(AtomicBool::new(false)), std::env::temp_dir().join("mavis_exec_tell"));
        executor.execute_action(&serde_json::json!({"type": "tell", "fact": "Done: x"})).await.unwrap();
        let told = rx.try_recv().unwrap();
        assert_eq!(told.event_type, EventType::Tell);
        assert_eq!(told.payload["fact"], "Done: x");
    }

    #[tokio::test]
    async fn a_deleted_file_is_restored_by_undo() {
        let dir = std::env::temp_dir().join(format!(
            "mavis_exec_undo_{}_{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("notes.txt");
        std::fs::write(&file, "important").unwrap();

        let executor = Executor::new(
            Arc::new(EventBus::new()),
            Arc::new(AtomicBool::new(false)),
            dir.join(".mavis-backup"),
        );
        executor.run_shell(&format!("rm '{}'", file.display())).await.unwrap();
        assert!(!file.exists(), "the command really ran");

        assert_eq!(executor.run_undo().await.unwrap(), "restored notes.txt");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "important");
        assert_eq!(executor.run_undo().await.unwrap(), "there was nothing to undo");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_extract_actions_invalid() {
        let plan = serde_json::json!("just a string");
        let actions = Executor::extract_actions(&plan);
        assert!(actions.is_empty());
    }
}