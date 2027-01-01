// mavis_core/src/main.rs
// Entry point. Initializes subsystems, wires them together, runs until shutdown.

use anyhow::Result;
use log::{error, info, warn};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::sync::mpsc;

mod bridge;
mod context_engine;
mod context_snapshot;
mod event_bus;
mod executor;
mod memory;
mod models;
mod planner;
// From the library: the root service's side is there too.
use mavis_core::privileged;
mod safety;
mod oversight;
mod platform;
mod stt;
mod system;
mod ui;
mod tts;
mod util;
mod listen;

use context_snapshot::{ContextSnapshot, WindowInfo};
use event_bus::EventBus;
use models::event::{Event, EventType};


use util::supervise;

/// Below this, a transcript is treated as "didn't catch that" rather than
/// acted on. The worker's own floor (0.45) drops the hopeless ones; this
/// covers the band above it, where Whisper returns fluent-but-wrong text.
const UNCLEAR_CONFIDENCE: f32 = 0.5;

/// Speech without MAVIS's name, heard below this, isn't answered: misheard
/// that badly, it's more likely someone else's, or words never said.
const REPLY_CONFIDENCE: f32 = 0.75;

/// Longest the orb shows a request still being worked out.
const ORB_WORKING_FOR: std::time::Duration = std::time::Duration::from_secs(60);

/// The longest a shutdown may take before MAVIS leaves anyway.
const SHUTDOWN_LIMIT: std::time::Duration = std::time::Duration::from_secs(3);

/// Speech starting this soon after the last utterance ended (which is the
/// end-of-speech silence after its last word) is the rest of a sentence
/// split by a pause.
const FRAGMENT_GAP: std::time::Duration = std::time::Duration::from_millis(1000);
/// How many times one utterance is sent to be transcribed.
const STT_TRIES: u32 = 3;

#[tokio::main]
async fn main() -> Result<()> {
    // Info unless RUST_LOG says otherwise, so a run by hand shows what it does.
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    // One MAVIS at a time; a second start (the menu while it's running) leaves.
    #[cfg(unix)]
    let _one = match util::claim("core") {
        Ok(Some(held)) => Some(held),
        Ok(None) => {
            eprintln!("MAVIS is already running.");
            return Ok(());
        }
        Err(e) => {
            warn!("Couldn't check for another MAVIS ({}); starting anyway", e);
            None
        }
    };
    info!("MAVIS starting...");

    let bus = Arc::new(EventBus::new());

    // Shared TTS state — true while MAVIS is speaking. Mic is muted when true.
    let tts_active = Arc::new(AtomicBool::new(false));

    // Platform layer
    let platform = Arc::new(platform::Platform::detect().build_provider());
    info!("Platform: initialized");

    // Memory Manager
    // Memory lives outside the repository, so reinstalling never touches it.
    let data_path = memory::backup::memory_dir();
    match memory::backup::move_from_repository(std::path::Path::new("../memory"), &data_path) {
        Ok(0) => {}
        Ok(n) => info!("Memory: moved {} files out of the repository to {}", n, data_path.display()),
        Err(e) => warn!("Memory: couldn't move it out of the repository: {}", e),
    }
    let backup_folder = memory::backup::folder(listen::setting("backup", "folder").as_deref());
    // A backup dropped in ~/.local/share/mavis is restored before memory loads.
    if let Some(file) = memory::backup::dropped(&memory::backup::data_dir()) {
        match memory::backup::restore(&file, &data_path, &backup_folder, memory::backup::passphrase().as_deref()) {
            Ok(()) => info!("Memory: restored from {}", file.display()),
            Err(e) => warn!("Memory: {} wasn't restored: {:#}", file.display(), e),
        }
    }
    // Lives as long as MAVIS does; tasks started below keep it.
    let data_dir: &'static std::path::Path = Box::leak(data_path.clone().into_boxed_path());
    let memory = memory::manager::MemoryManager::new(data_dir)?;
    memory::backup::schedule(data_path.clone(), backup_folder, memory::backup::Every::read(listen::setting("backup", "every").as_deref()));
    // This boot's kernel and drivers, kept to compare boots by.
    system::machine::start(data_dir);
    let memory_for_shutdown = memory.clone();
    let working_memory = memory.working.clone();
    let recall_for_planner = memory.recall.clone();
    let recall_for_consolidation = memory.recall.clone();
    let long_term_for_consolidation = memory.long_term.clone();
    let long_term_for_planner = memory.long_term.clone();
    let entities_for_planner = memory.entities.clone();

    // Audit log — every proposed action is recorded before it runs.
    let audit = Arc::new(tokio::sync::Mutex::new(
        safety::audit::AuditLog::new(&data_dir.join("audit.db"))?,
    ));
    info!("Memory: initialized (working events={})", memory.working.read().await.events.len());

    // Context Engine
    // Constructed once here so a bad data directory still fails at startup
    // with a clear error, rather than silently inside the supervisor.
    drop(context_engine::ContextEngine::new(Arc::clone(&bus), memory.clone())?);
    let memory_for_ctx = memory;
    let bus_for_ctx = Arc::clone(&bus);
    let ctx_handle = supervise("ContextEngine", Arc::clone(&bus), move || {
        let bus = Arc::clone(&bus_for_ctx);
        let memory = memory_for_ctx.clone();
        async move {
            let mut ctx_engine = match context_engine::ContextEngine::new(
                Arc::clone(&bus),
                memory,
            ) {
                Ok(engine) => engine,
                Err(e) => {
                    error!("ContextEngine: could not start: {}", e);
                    return;
                }
            };
            let mut rx = bus.subscribe();
            info!("ContextEngine: listening for events");
            loop {
                match rx.recv().await {
                    Ok(event) => {
                        if let Err(e) = ctx_engine.process_event(event).await {
                            warn!("ContextEngine error: {}", e);
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                        warn!("ContextEngine lagged by {} events", n);
                    }
                }
            }
            info!("ContextEngine: shutting down");
        }
    });

    // Planner
    let bus_for_planner = Arc::clone(&bus);
    let installed_apps = platform.installed_apps();
    // The names of this machine's apps, so Whisper expects them.
    let apps_for_stt = installed_apps.clone();
    // The planner's own sentinel.db connection, only when the Sentinel is on.
    let sentinel_for_planner = if oversight::enabled() {
        match oversight::store::SentinelStore::new(&data_dir.join("sentinel.db")) {
            Ok(store) => Some(Arc::new(std::sync::Mutex::new(store))),
            Err(e) => {
                warn!("Planner: could not open sentinel.db, system changes won't be spoken: {}", e);
                None
            }
        }
    } else {
        None
    };
    // Shared with the permission gate: while it has a question open, the
    // next utterance is the answer, not something to plan.
    let awaiting = safety::SharedAwaiting::default();
    let awaiting_for_planner = awaiting.clone();
    let awaiting_for_router = awaiting.clone();
    let awaiting_for_stt = awaiting.clone();
    let tts_active_for_planner = tts_active.clone();
    let planner_handle = supervise("Planner", Arc::clone(&bus), move || {
        let mut planner = planner::Planner::new(
            Arc::clone(&bus_for_planner),
            working_memory.clone(),
            installed_apps.clone(),
            recall_for_planner.clone(),
            long_term_for_planner.clone(),
            entities_for_planner.clone(),
            sentinel_for_planner.clone(),
        )
        .with_confirmations(awaiting_for_planner.clone())
        .with_speaking(tts_active_for_planner.clone())
        .with_media(planner::Media::configured(data_dir));
        async move {
            planner.run().await;
        }
    });

    // Permission gate — sits between planner and executor. The executor
    // only ever sees plans that have passed through here.
    let bus_for_gate = Arc::clone(&bus);
    let audit_for_gate = audit.clone();
    // What the gate approves, sealed: the executor runs only those, once.
    let seals = Arc::new(safety::seal::Seals::default());
    let seals_for_gate = Arc::clone(&seals);
    let seals_for_exec = Arc::clone(&seals);
    let audit_for_exec = audit.clone();
    let gate_handle = supervise("PermissionGate", Arc::clone(&bus), move || {
        let mut gate = safety::PermissionGate::new(Arc::clone(&bus_for_gate), audit_for_gate.clone(), awaiting.clone())
            .with_bubble(ui::bubble::ready_flag())
            .with_seals(Arc::clone(&seals_for_gate))
            .with_sandbox(safety::sandbox_available());
        async move {
            gate.run().await;
        }
    });

    // Executor
    let bus_for_exec = Arc::clone(&bus);
    let tts_active_for_exec = tts_active.clone();
    let platform_for_exec = Arc::clone(&platform);
    let spoken = executor::SpokenLog::default();
    let spoken_for_exec = spoken.clone();
    let spoken_for_stt = spoken.clone();
    let backup_root = data_dir.join(".mavis-backup");
    let exec_handle = supervise("Executor", Arc::clone(&bus), move || {
        let mut executor = executor::Executor::new(
            Arc::clone(&bus_for_exec),
            tts_active_for_exec.clone(),
            backup_root.clone(),
        )
        .with_platform(Arc::clone(&platform_for_exec))
        .with_spoken_log(spoken_for_exec.clone())
        .with_seals(Arc::clone(&seals_for_exec))
        .with_audit(audit_for_exec.clone());
        async move {
            executor.run().await;
        }
    });

    // System Sentinel (Phase 8.5) — notices what changed on the machine.
    // Opt-in via MAVIS_SENTINEL=1; run() returns immediately when off.
    let bus_for_sentinel = Arc::clone(&bus);
    let sentinel_dir = data_dir.to_path_buf();
    let sentinel_handle = supervise("Sentinel", Arc::clone(&bus), move || {
        let bus = Arc::clone(&bus_for_sentinel);
        let dir = sentinel_dir.clone();
        async move {
            match oversight::Sentinel::new(bus, &dir) {
                Ok(mut s) => s.run().await,
                Err(e) => error!("Sentinel: could not start: {}", e),
            }
        }
    });

    // DBus Integration
    let bus_clone = Arc::clone(&bus);
    let mut dbus = system::dbus::DbusIntegration::new(bus_clone);
    let dbus_handle = tokio::spawn(async move {
        dbus.run().await;
    });

    // Hotkey Manager
    let bus_clone = Arc::clone(&bus);
    let mut hotkeys = system::hotkeys::HotkeyManager::new(bus_clone);
    let hotkeys_handle = tokio::spawn(async move {
        hotkeys.run().await;
    });

    // File Watcher
    let bus_clone = Arc::clone(&bus);
    let mut watcher = system::watcher::FileWatcher::new(bus_clone);
    let watcher_handle = tokio::spawn(async move {
        watcher.run().await;
    });

    // Worker Bridge
    let bus_clone = Arc::clone(&bus);
    let bridge_handle = tokio::spawn(async move {
        let bridge = bridge::worker_bridge::WorkerBridge::new();
        if let Err(e) = bridge.run(bus_clone).await {
            warn!("WorkerBridge error: {}", e);
        }
    });

    // Orb — created here so we can clone it for the energy task
    // How MAVIS listens: always, or push to talk (listen_mode in config.toml).
    let listen = Arc::new(listen::ListenGate::new(listen::ListenMode::configured()));
    info!("Listen mode: {:?}", listen.mode());

    // The window MAVIS was started from. Opening the orb takes keyboard
    // focus away from it, and until the user clicked elsewhere MAVIS would
    // know of no focused window at all.
    let started_from: Option<WindowInfo> = platform
        .windows()
        .and_then(|t| t.open_windows().ok())
        .and_then(|list| list.into_iter().find(|w| w.is_focused && !is_own_window(w)));

    // A tap on the orb answers "Shall I?", or in push mode starts listening.
    let bus_for_tap = Arc::clone(&bus);
    let bus_for_answer = Arc::clone(&bus);
    let orb = ui::Orb::new(
        move || {
            bus_for_tap.publish(Event {
                id: uuid::Uuid::new_v4(),
                timestamp: chrono::Utc::now(),
                source: "orb".to_string(),
                event_type: EventType::OrbTap,
                payload: serde_json::json!({}),
            });
        },
        // A button in the question bubble: the yes risky questions need.
        move |approved, question| {
            bus_for_answer.publish(Event {
                id: uuid::Uuid::new_v4(),
                timestamp: chrono::Utc::now(),
                source: "orb".to_string(),
                event_type: EventType::Confirmation,
                payload: serde_json::json!({ "approved": approved, "via": "bubble", "question": question }),
            });
        },
    );

    // The hotkey, or a tap that isn't answering a question: push to talk
    // opens a window; always listening switches off, or back on, with the
    // orb asleep while it's off.
    let listen_for_router = Arc::clone(&listen);
    let bus_for_listen = Arc::clone(&bus);
    tokio::spawn(async move {
        let mut rx = bus_for_listen.subscribe();
        loop {
            match rx.recv().await {
                Ok(event) => {
                    let toggle = match event.event_type {
                        EventType::ListenToggle => true,
                        // A tap answers an open question; otherwise it's push to talk.
                        EventType::OrbTap => !awaiting_for_router
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .is_open(),
                        _ => false,
                    };
                    if toggle {
                        let listening = listen_for_router.toggle();
                        if listen_for_router.mode() == listen::ListenMode::Always {
                            bus_for_listen.publish(Event {
                                id: uuid::Uuid::new_v4(),
                                timestamp: chrono::Utc::now(),
                                source: "listen".to_string(),
                                event_type: EventType::UiStateChange,
                                payload: serde_json::json!({ "state": if listening { "idle" } else { "asleep" } }),
                            });
                        }
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
            }
        }
    });
    let orb_for_energy = orb.clone();

    // STT Pipeline
    let bus_for_stt_start = Arc::clone(&bus);
    let (speech_start_tx, mut speech_start_rx) = mpsc::channel::<stt::Speech>(8);
    // Voice input is optional. If the microphone is missing or busy, MAVIS
    // runs without ears rather than refusing to start — memory, context and
    // the orb are all still useful, and the failure is stated plainly
    // instead of appearing as a silent non-response.
    let (stt_handle, mut utterance_rx, mut energy_rx) =
        match stt::SttManager::new(stt::SttConfig::default()).start(
            bus_for_stt_start,
            Some(speech_start_tx),
            tts_active.clone(),
            Arc::clone(&listen),
        ) {
            Ok(parts) => {
                let (h, u, e) = parts;
                (Some(h), u, e)
            }
            Err(e) => {
                warn!("Voice input unavailable: {}. MAVIS will run without listening.", e);
                // Dead channels: the downstream tasks below simply never
                // receive anything, rather than needing to be conditional.
                let (_utx, urx) = mpsc::channel::<stt::Utterance>(1);
                let (_etx, erx) = mpsc::channel::<f32>(1);
                (None, urx, erx)
            }
        };
    let bus_for_stt = Arc::clone(&bus);

    // Voice activity LED — pipe real-time VAD energy into the orb
    let energy_handle = tokio::spawn(async move {
        while let Some(energy) = energy_rx.recv().await {
            orb_for_energy.set_energy(energy);
        }
    });

    // Whether MAVIS's voice is playing is set by the speech queue alone, as
    // it starts and stops: a plan ending while it speaks doesn't clear it.

    // Intent router — interrupt TTS when user speaks during playback
    let tts_active_for_router = tts_active.clone();
    let bus_for_router = Arc::clone(&bus);
    let router_handle = tokio::spawn(async move {
        let mut rx = bus_for_router.subscribe();
        while let Ok(event) = rx.recv().await {
            if event.event_type == EventType::UserIntent
                && tts_active_for_router.load(Ordering::SeqCst)
            {
                info!("IntentRouter: user spoke during TTS — interrupting");
                bus_for_router.publish(Event {
                    id: uuid::Uuid::new_v4(),
                    timestamp: chrono::Utc::now(),
                    source: "intent_router".to_string(),
                    event_type: EventType::TtsInterrupt,
                    payload: serde_json::json!({}),
                });
                // Not cleared here: the speech queue clears it once
                // the voice has actually stopped.
            }
        }
    });

    // Speech starting and ending: the usage reading is marked at both, at
    // once, and a start asks for a warm-up unless one is still running.
    let (warmup_tx, mut warmup_rx) = mpsc::channel::<()>(1);
    tokio::spawn(async move {
        while let Some(speech) = speech_start_rx.recv().await {
            match speech {
                stt::Speech::Started => {
                    tokio::task::spawn_blocking(system::usage::heard_start);
                    let _ = warmup_tx.try_send(());
                }
                stt::Speech::Ended => system::usage::heard_end(),
            }
        }
    });

    // Parallel LLM warm-up
    let warmup_handle = tokio::spawn(async move {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::UnixStream;
        use tokio::time::{timeout, Duration};

        while warmup_rx.recv().await.is_some() {
            let request = serde_json::json!({
                "type": "WorkerRequest",
                "payload": {
                    "request_type": "warmup",
                }
            });
            let req_bytes = request.to_string().into_bytes();

            let _ = timeout(Duration::from_secs(10), async {
                let mut stream = UnixStream::connect(util::worker_socket()).await?;
                stream.write_all(&(req_bytes.len() as u32).to_le_bytes()).await?;
                stream.write_all(&req_bytes).await?;
                stream.flush().await?;
                // Read and discard response so the worker doesn't get BrokenPipeError
                // when it tries to write to a socket we've closed.
                let mut len_buf = [0u8; 4];
                let _ = timeout(Duration::from_secs(5), stream.read_exact(&mut len_buf)).await;
                let resp_len = u32::from_le_bytes(len_buf) as usize;
                if resp_len > 0 && resp_len < 10_000_000 {
                    let mut resp_buf = vec![0u8; resp_len];
                    let _ = timeout(Duration::from_secs(5), stream.read_exact(&mut resp_buf)).await;
                }
                Ok::<_, std::io::Error>(())
            }).await;
        }
    });

    let tts_active_for_stt = tts_active.clone();
    let listen_for_stt = Arc::clone(&listen);
    let platform_for_stt = Arc::clone(&platform);
    // When hearing failed and what MAVIS said about it, so it's said once.
    let mut told_about_failure: Option<(&'static str, std::time::Instant)> = None;
    // When the user last named MAVIS: with when it last spoke, that keeps a
    // conversation open for replies without its name. Replies don't extend
    // it themselves, so talk with someone else nearby lets it close.
    let mut last_heard: Option<std::time::Instant> = None;
    // When the last utterance ended, to spot the rest of a split sentence.
    let mut last_ended: Option<std::time::Instant> = None;
    // What was last passed on as said to MAVIS, while the next piece could
    // still be the rest of it.
    let mut last_passed: Option<String> = None;
    // When the user last said something to MAVIS, name or not: talking on
    // over its answer straight after is still talking to it.
    let mut last_addressed: Option<std::time::Instant> = None;
    let stt_task = tokio::spawn(async move {
        use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::UnixStream;
        use tokio::time::{sleep, timeout, Duration};

        // Measured from when speech was heard, not from the audio's length,
        // which includes the pre-roll before it.
        while let Some((audio, started, ended, over_voice)) = utterance_rx.recv().await {
            let fragment = last_ended.is_some_and(|prev| started.saturating_duration_since(prev) < FRAGMENT_GAP);
            last_ended = Some(ended);
            // The first part of a split sentence, if it was passed on.
            let first_part = if fragment { last_passed.take() } else { None };
            last_passed = None;
            let socket_ready = timeout(Duration::from_secs(30), async {
                while !util::worker_socket().exists() {
                    info!("STT: waiting for worker socket...");
                    sleep(Duration::from_millis(500)).await;
                }
            }).await;

            if socket_ready.is_err() {
                warn!("STT: worker socket never appeared — dropping utterance");
                continue;
            }

            let bytes: Vec<u8> = audio.iter().flat_map(|s| s.to_le_bytes()).collect();
            let audio_b64 = B64.encode(&bytes);

            // Asked for (push to talk): the worker shouldn't discard it as noise.
            let active_listen = listen_for_stt.take_explicit();
            // The apps open now come first: they're what gets talked about.
            let platform = Arc::clone(&platform_for_stt);
            let open_apps: Vec<String> = tokio::task::spawn_blocking(move || {
                platform
                    .windows()
                    .and_then(|t| t.open_windows().ok())
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|w| !is_own_window(w))
                    .map(|w| w.app_name)
                    .collect()
            })
            .await
            .unwrap_or_default();
            let stt_hints = speech_hints(&open_apps, &apps_for_stt);
            let request = serde_json::json!({
                "type": "WorkerRequest",
                "payload": {
                    "request_type": "stt",
                    "audio": audio_b64,
                    "active_listen": active_listen,
                    "hints": stt_hints,
                }
            });
            let req_str = request.to_string();
            let req_bytes = req_str.as_bytes();

            let mut response_text: Option<(String, f32)> = None;
            let mut worker_error: Option<String> = None;
            // The first try allows for the speech model loading; a worker
            // that doesn't answer mustn't hold up everything said after.
            for attempt in 1..=STT_TRIES {
                let attempt_timeout = if attempt == 1 {
                    Duration::from_secs(90)
                } else {
                    Duration::from_secs(20)
                };

                let result = timeout(attempt_timeout, async {
                    let mut stream = UnixStream::connect(util::worker_socket()).await?;
                    let len = req_bytes.len() as u32;
                    stream.write_all(&len.to_le_bytes()).await?;
                    stream.write_all(req_bytes).await?;
                    stream.flush().await?;

                    let mut len_buf = [0u8; 4];
                    stream.read_exact(&mut len_buf).await?;
                    let resp_len = u32::from_le_bytes(len_buf) as usize;
                    let mut resp_buf = vec![0u8; resp_len];
                    stream.read_exact(&mut resp_buf).await?;

                    let resp_str = String::from_utf8_lossy(&resp_buf);
                    if let Ok(resp_json) = serde_json::from_str::<serde_json::Value>(&resp_str) {
                        if let Some(error) = resp_json.pointer("/payload/error").and_then(|e| e.as_str()) {
                            return Ok(Err(error.to_string()));
                        }
                        if let Some(result) = resp_json
                            .get("payload")
                            .and_then(|p| p.get("result"))
                        {
                            if let Some(text) = result.get("text").and_then(|t| t.as_str()) {
                                let confidence = result
                                    .get("confidence")
                                    .and_then(|c| c.as_f64())
                                    .unwrap_or(1.0) as f32;
                                return Ok::<_, std::io::Error>(Ok(Some((
                                    text.to_string(),
                                    confidence,
                                ))));
                            }
                        }
                    }
                    Ok(Ok(None))
                }).await;

                match result {
                    Ok(Ok(Ok(Some(text)))) => {
                        response_text = Some(text);
                        break;
                    }
                    // The worker said why (a missing model, say): asking
                    // again gives the same answer.
                    Ok(Ok(Err(error))) => {
                        warn!("STT: the worker couldn't transcribe — {}", error);
                        worker_error = Some(error);
                        break;
                    }
                    Ok(Ok(Ok(None))) => {
                        warn!("STT: empty response (attempt {}/{})", attempt, STT_TRIES);
                        sleep(Duration::from_millis(500)).await;
                    }
                    Ok(Err(e)) => {
                        warn!("STT: I/O error (attempt {}/{}): {}", attempt, STT_TRIES, e);
                        sleep(Duration::from_millis(500)).await;
                    }
                    Err(_) => {
                        warn!("STT: timeout (attempt {}/{})", attempt, STT_TRIES);
                        sleep(Duration::from_millis(500)).await;
                    }
                }
            }

            // Playback the VAD paused when it heard this. If what it heard
            // turns out to be nothing worth answering — MAVIS's own voice
            // through the speakers, most often — the reply carries on
            // instead of being lost.
            let paused_playback = tts_active_for_stt.load(Ordering::SeqCst);
            let resume = |reason: &str| {
                info!("STT: {} — resuming playback", reason);
                bus_for_stt.publish(Event {
                    id: uuid::Uuid::new_v4(),
                    timestamp: chrono::Utc::now(),
                    source: "stt".to_string(),
                    event_type: EventType::TtsResume,
                    payload: serde_json::json!({}),
                });
                // Hearing it showed listening; MAVIS is talking again.
                bus_for_stt.publish(Event {
                    id: uuid::Uuid::new_v4(),
                    timestamp: chrono::Utc::now(),
                    source: "stt".to_string(),
                    event_type: EventType::UiStateChange,
                    payload: serde_json::json!({ "state": "speaking" }),
                });
            };

            if let Some((text, confidence)) = response_text {
                // Not for the answer to "Shall I?": a short "yes" scores low.
                let answering = awaiting_for_stt.lock().unwrap_or_else(|p| p.into_inner()).is_open();
                // Who it was said to. Its name, or a push to talk, always
                // counts. Without them: never during a call, and otherwise
                // only as an answer to its question, or just after it spoke
                // (timed from when it finished) or was called.
                // Timed to when they started speaking, so a long sentence and
                // its transcription don't use up the window.
                let since = |at: std::time::Instant| started.saturating_duration_since(at);
                let since_spoke = executor::last_spoke(&spoken_for_stt).map(since);
                // Begun before MAVIS started talking: not talking over it,
                // even if MAVIS started saying something meanwhile.
                let began_first = executor::last_spoke(&spoken_for_stt).is_some_and(|at| started < at);
                let since_named = last_heard.map(since);
                let addressed: Result<&str, String> = if active_listen {
                    Ok("asked")
                } else if planner::says_name(&text) {
                    Ok("named")
                } else if first_part.is_some() {
                    // The rest of what was just said to MAVIS.
                    Ok("reply")
                } else if let Some(app) = listen::other_app_recording().await {
                    Err(format!("{} is using the microphone", app))
                } else if listen::without_name(
                    answering,
                    paused_playback && !executor::saying_aside(&spoken_for_stt) && !began_first,
                    since_spoke,
                    since_named,
                    last_addressed.map(since),
                ) {
                    Ok("reply")
                } else {
                    Err("no name, and not a reply".to_string())
                };
                if matches!(addressed, Ok("asked" | "named")) {
                    last_heard = Some(ended);
                }
                let unclear = confidence < UNCLEAR_CONFIDENCE && !answering;
                // Without its name, heard poorly: most likely not for MAVIS,
                // or so misheard that answering it acts on words never said.
                let unsure_reply = matches!(addressed, Ok("reply"))
                    && first_part.is_none()
                    && !answering
                    && confidence < REPLY_CONFIDENCE;
                // Heard over MAVIS's voice, even if it has stopped since:
                // MAVIS heard back is never taken for the user.
                if (paused_playback || over_voice) && executor::is_echo(&text, &spoken_for_stt) {
                    info!("STT: that was my own voice — ignored: {}", text);
                    if paused_playback {
                        resume("my own voice");
                    } else {
                        bus_for_stt.publish(Event {
                            id: uuid::Uuid::new_v4(),
                            timestamp: chrono::Utc::now(),
                            source: "stt".to_string(),
                            event_type: EventType::UiStateChange,
                            payload: serde_json::json!({ "state": "idle" }),
                        });
                    }
                } else if text.is_empty() && paused_playback {
                    resume("nothing but noise");
                } else if text.is_empty() {
                    info!("STT: empty transcription (silence or no speech)");
                    bus_for_stt.publish(Event {
                        id: uuid::Uuid::new_v4(),
                        timestamp: chrono::Utc::now(),
                        source: "stt".to_string(),
                        event_type: EventType::UiStateChange,
                        payload: serde_json::json!({ "state": "idle" }),
                    });
                } else if let Err(why) = &addressed {
                    // Not said to MAVIS: not answered, not kept, and not
                    // written to the log either, as it may be someone's call.
                    info!("STT: not said to me ({}) — dropped", why);
                    if paused_playback {
                        resume("not said to me");
                    } else {
                        bus_for_stt.publish(Event {
                            id: uuid::Uuid::new_v4(),
                            timestamp: chrono::Utc::now(),
                            source: "stt".to_string(),
                            event_type: EventType::UiStateChange,
                            payload: serde_json::json!({ "state": "idle" }),
                        });
                    }
                } else if unsure_reply {
                    info!("STT: unclear, and without my name ({:.2}) — dropped", confidence);
                    if paused_playback {
                        resume("unclear, without my name");
                    } else {
                        bus_for_stt.publish(Event {
                            id: uuid::Uuid::new_v4(),
                            timestamp: chrono::Utc::now(),
                            source: "stt".to_string(),
                            event_type: EventType::UiStateChange,
                            payload: serde_json::json!({ "state": "idle" }),
                        });
                    }
                } else if unclear && paused_playback {
                    // Don't talk over a paused reply to say you didn't hear
                    // something — just carry on with it.
                    info!("STT: unclear during playback ({:.2}): {}", confidence, text);
                    resume("unclear");
                } else if unclear && fragment {
                    info!("STT: unclear piece right after the last ({:.2}) — dropped: {}", confidence, text);
                    bus_for_stt.publish(Event {
                        id: uuid::Uuid::new_v4(),
                        timestamp: chrono::Utc::now(),
                        source: "stt".to_string(),
                        event_type: EventType::UiStateChange,
                        payload: serde_json::json!({ "state": "idle" }),
                    });
                } else if unclear {
                    // Heard something, but not well enough to act on it.
                    // Answering a mangled transcript is worse than saying
                    // so: it gets a confident answer to something never
                    // asked.
                    info!(
                        "STT: unclear (confidence {:.2} < {:.2}): {}",
                        confidence, UNCLEAR_CONFIDENCE, text
                    );
                    // Said to MAVIS, if not clearly: saying it again over
                    // "say that again?" is still talking to it.
                    last_addressed = Some(ended);
                    bus_for_stt.publish(Event {
                        id: uuid::Uuid::new_v4(),
                        timestamp: chrono::Utc::now(),
                        source: "stt".to_string(),
                        event_type: EventType::Tell,
                        payload: serde_json::json!({
                            "fact": format!(
                                "The user said something too unclear to make out (it sounded like \"{}\"). Ask them to say it again.",
                                text
                            )
                        }),
                    });
                } else {
                    info!("STT transcription: {} (confidence {:.2})", text, confidence);
                    last_addressed = Some(ended);
                    // A sentence split by a pause goes on whole: answered
                    // in two halves, the first half was lost.
                    let text = match &first_part {
                        Some(first) => format!("{} {}", first, text),
                        None => text,
                    };
                    last_passed = Some(text.clone());
                    let event = Event {
                        id: uuid::Uuid::new_v4(),
                        timestamp: chrono::Utc::now(),
                        source: "stt".to_string(),
                        event_type: EventType::UserIntent,
                        payload: serde_json::json!({
                            "source": "voice",
                            "text": text,
                            "addressed": addressed.as_deref().unwrap_or_default(),
                            // Started just after the last: the rest of it.
                            "continues": first_part.is_some(),
                        }),
                    };
                    bus_for_stt.publish(event);
                }
            } else if paused_playback {
                resume("transcription failed");
            } else {
                warn!("STT: failed to get transcription after retries");
                bus_for_stt.publish(Event {
                    id: uuid::Uuid::new_v4(),
                    timestamp: chrono::Utc::now(),
                    source: "stt".to_string(),
                    event_type: EventType::UiStateChange,
                    payload: serde_json::json!({ "state": "error" }),
                });
                // Said out loud: a red orb alone leaves the user wondering
                // why MAVIS went quiet.
                let line = hearing_failure_line(worker_error.as_deref());
                let repeat = told_about_failure
                    .is_some_and(|(said, at)| said == line && at.elapsed() < Duration::from_secs(60));
                if !repeat {
                    told_about_failure = Some((line, std::time::Instant::now()));
                    bus_for_stt.publish(Event {
                        id: uuid::Uuid::new_v4(),
                        timestamp: chrono::Utc::now(),
                        source: "stt".to_string(),
                        event_type: EventType::PlanReady,
                        payload: serde_json::json!({ "plan": {"type": "say", "text": line} }),
                    });
                }
            }
        }
        info!("STT pipeline shut down");
    });

    // Orb UI task
    let bus_clone = Arc::clone(&bus);
    let listen_for_orb = Arc::clone(&listen);
    let orb_handle = tokio::spawn(async move {
        info!("Orb: initialized");

        let mut rx = bus_clone.subscribe();
        // True while the permission gate is waiting for a yes or no.
        let mut asking = false;
        // Red only while something is wrong: back to idle after a moment.
        let mut error_until: Option<tokio::time::Instant> = None;
        // A request is being worked out (the planner said so): resting
        // shows thinking until its answer is spoken, asked or fails, so
        // "one moment" or speech dropped meanwhile doesn't show idle.
        let mut working_since: Option<std::time::Instant> = None;
        loop {
            let received = match error_until {
                Some(at) => match tokio::time::timeout_at(at, rx.recv()).await {
                    Ok(received) => received,
                    Err(_) => {
                        error_until = None;
                        orb.set_state(ui::OrbState::from_event("idle", &mut asking));
                        continue;
                    }
                },
                None => rx.recv().await,
            };
            match received {
                Ok(event) => {
                    // A risky question opens the bubble; a closed one shuts it, and so
                    // does a newer question, which opens its own if it has one.
                    if event.source == "permission_gate" {
                        match event.event_type {
                            EventType::Tell if event.payload["ask"].is_object() => {
                                orb.ask(ui::bubble::Question::from_json(&event.payload["ask"]))
                            }
                            EventType::UiStateChange if matches!(event.payload["state"].as_str(), Some("answered" | "asking")) => {
                                orb.ask(None)
                            }
                            _ => {}
                        }
                    }
                    if let EventType::UiStateChange = event.event_type {
                        if let Some(state_str) =
                            event.payload.get("state").and_then(|v| v.as_str())
                        {
                            match state_str {
                                "thinking" if event.source == "planner" => working_since = Some(std::time::Instant::now()),
                                "celebrating" | "asking" | "error" => working_since = None,
                                // Stopped, or nothing to say.
                                "idle" if event.source == "planner" => working_since = None,
                                _ => {}
                            }
                            let mut state = ui::OrbState::from_event(state_str, &mut asking);
                            if state == ui::OrbState::Idle
                                && working_since.is_some_and(|at| at.elapsed() < ORB_WORKING_FOR)
                            {
                                state = ui::OrbState::Thinking;
                            }
                            // Switched off: resting means asleep, not ready.
                            if state == ui::OrbState::Idle && listen_for_orb.paused() {
                                state = ui::OrbState::Asleep;
                            }
                            error_until = (state == ui::OrbState::Error)
                                .then(|| tokio::time::Instant::now() + tokio::time::Duration::from_secs(4));
                            orb.set_state(state);
                        }
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                    warn!("Orb lagged by {} events", n);
                }
            }
        }
        orb.shutdown();
        info!("Orb: shutting down");
    });

    // Platform context polling
    //
    // Supervised too: this calls into compositor-specific parsing (niri,
    // MangoWC, sway, Hyprland, X11), which handles output formats that vary between
    // versions and distributions. A parse panic here would otherwise take
    // context awareness out silently for the rest of the session.
    let platform_for_poll = Arc::clone(&platform);
    let bus_for_poll = Arc::clone(&bus);
    let started_from_for_poll = started_from.clone();
    let orb_opened_at = std::time::Instant::now();
    let ctx_poll_handle = supervise("ContextPoller", Arc::clone(&bus), move || {
        let platform_ctx = Arc::clone(&platform_for_poll);
        let bus_ctx = Arc::clone(&bus_for_poll);
        let started_from = started_from_for_poll.clone();
        async move {
        let mut ticker = tokio::time::interval(tokio::time::Duration::from_secs(2));
        // The user's last real window, used while the orb has focus.
        let mut last_user_window: Option<WindowInfo> = started_from;
        // Focus is handed back at most once, when the orb opens.
        let mut handed_back = false;
        loop {
            ticker.tick().await;

            // Stop polling once the bus is closed, so shutdown doesn't wait
            // on a task that would otherwise tick forever.
            if !bus_ctx.is_open() {
                info!("ContextPoller: bus closed, shutting down");
                break;
            }

            let mut snapshot = ContextSnapshot {
                active_window: None,
                open_windows: Vec::new(),
                active_workspace: None,
                project: None,
                next_event: system::calendar::next_event(),
                captured_at: std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as u64,
            };

            if let Some(tracker) = platform_ctx.windows() {
                // The orb is a window too, and compositors happily report
                // it as focused, which would tell the model the user is
                // in MAVIS and take the project from MAVIS's own working
                // directory. Our own
                // windows are removed, and while the orb has focus the
                // user is taken to still be where they were before it.
                let mut own_focused = false;
                if let Ok(mut list) = tracker.open_windows() {
                    own_focused = list.iter().any(|w| w.is_focused && is_own_window(w));
                    list.retain(|w| !is_own_window(w));
                    // The focused entry already carries workspace + focus
                    // flags, so derive active_window from it rather than
                    // making a second compositor call.
                    if let Some(focused) = list.iter().find(|w| w.is_focused) {
                        snapshot.active_window = Some(focused.clone());
                    }
                    snapshot.open_windows = list;
                }

                // Fallback for compositors whose full-list path didn't
                // report a focused window.
                if snapshot.active_window.is_none() && !own_focused {
                    match tracker.active_window() {
                        Ok((app, title, pid)) => {
                            let w = WindowInfo {
                                app_name: app,
                                window_title: title,
                                pid: Some(pid),
                                workspace_id: None,
                                is_focused: true,
                                id: None,
                            };
                            if is_own_window(&w) {
                                own_focused = true;
                            } else {
                                snapshot.active_window = Some(w);
                            }
                        }
                        Err(e) => {
                            log::debug!("Window tracking error: {}", e);
                        }
                    }
                }

                if snapshot.active_window.is_none() && own_focused {
                    snapshot.active_window = last_user_window.clone();
                    if hand_focus_back(handed_back, orb_opened_at.elapsed()) {
                        handed_back = true;
                        if let Some(id) = last_user_window.as_ref().and_then(|w| w.id) {
                            if tracker.focus_window(id).is_ok() {
                                info!("Orb: gave keyboard focus back to the window MAVIS was started from");
                            }
                        }
                    }
                }
                if let Some(w) = &snapshot.active_window {
                    last_user_window = Some(w.clone());
                    snapshot.active_workspace = w.workspace_id;
                    if let Some(pid) = w.pid {
                        snapshot.project = tracker.current_project(pid);
                    }
                }
            }

            if !snapshot.is_empty() {
                match serde_json::to_value(&snapshot) {
                    Ok(payload) => {
                        let event = Event {
                            id: uuid::Uuid::new_v4(),
                            timestamp: chrono::Utc::now(),
                            source: "platform".to_string(),
                            event_type: EventType::ContextUpdate,
                            payload,
                        };
                        bus_ctx.publish(event);
                    }
                    Err(e) => {
                        log::warn!("Failed to serialize context snapshot: {}", e);
                    }
                }
            }
        }
        }
    });

    // Nightly consolidation — compress each completed day's important
    // memories into a single summary before decay removes the originals.
    //
    // Runs hourly rather than on a cron schedule: MAVIS isn't guaranteed to
    // be running at any particular time, so "check whether yesterday still
    // needs summarizing" is more robust than "fire at 3am". Already-summarized
    // days are skipped without an LLM call.
    let _consolidation_handle = tokio::spawn(async move {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::UnixStream;
        use tokio::time::{sleep, timeout, Duration};

        // Wait for the worker to be up before the first attempt.
        sleep(Duration::from_secs(60)).await;

        loop {
            // Look back a week so days MAVIS wasn't running still get picked up.
            for days_ago in 1..=7 {
                let date = (chrono::Local::now() - chrono::Duration::days(days_ago))
                    .format("%Y-%m-%d")
                    .to_string();

                let already = {
                    let lt = long_term_for_consolidation.lock().await;
                    lt.has_summary(&date).unwrap_or(false)
                };
                if already {
                    continue;
                }

                let memories = {
                    let recall = recall_for_consolidation.lock().await;
                    // Importance >= 4 skips MAVIS's own replies and passing
                    // questions — a summary of those would be noise.
                    recall.memories_for_day(&date, 4).unwrap_or_default()
                };
                // Not worth an LLM call for a couple of stray lines.
                if memories.len() < 3 {
                    continue;
                }

                let transcript: Vec<String> = memories
                    .iter()
                    .map(|m| format!("{}: {}", m.role, m.text))
                    .collect();
                let prompt = format!(
                    "Summarize what the user did and said on {} in two or three \
                     sentences. Focus on decisions, preferences, and what they \
                     worked on. Write plainly, no bullet points.\n\n{}",
                    date,
                    transcript.join("\n")
                );

                let request = serde_json::json!({
                    "type": "WorkerRequest",
                    "payload": {
                        "request_type": "chat",
                        "messages": [{"role": "user", "content": prompt}],
                        "max_tokens": 200,
                        "temperature": 0.3,
                    }
                });
                let req_bytes = request.to_string().into_bytes();

                let result = timeout(Duration::from_secs(120), async {
                    let mut stream = UnixStream::connect(util::worker_socket()).await?;
                    stream
                        .write_all(&(req_bytes.len() as u32).to_le_bytes())
                        .await?;
                    stream.write_all(&req_bytes).await?;
                    stream.flush().await?;

                    let mut len_buf = [0u8; 4];
                    stream.read_exact(&mut len_buf).await?;
                    let resp_len = u32::from_le_bytes(len_buf) as usize;
                    if resp_len == 0 || resp_len > 10_000_000 {
                        return Ok::<Option<String>, std::io::Error>(None);
                    }
                    let mut buf = vec![0u8; resp_len];
                    stream.read_exact(&mut buf).await?;
                    let text = String::from_utf8_lossy(&buf);
                    Ok(serde_json::from_str::<serde_json::Value>(&text)
                        .ok()
                        .and_then(|v| {
                            v.get("payload")
                                .and_then(|p| p.get("result"))
                                .and_then(|r| r.get("content"))
                                .and_then(|c| c.as_str())
                                .map(String::from)
                        }))
                })
                .await;

                match result {
                    Ok(Ok(Some(summary))) if !summary.trim().is_empty() => {
                        let lt = long_term_for_consolidation.lock().await;
                        if let Err(e) =
                            lt.store_summary(&date, summary.trim(), memories.len() as i64)
                        {
                            warn!("Consolidation: failed to store summary: {}", e);
                        }
                    }
                    Ok(Ok(_)) => {
                        info!("Consolidation: empty summary for {}, skipping", date);
                    }
                    Ok(Err(e)) => warn!("Consolidation: worker I/O error: {}", e),
                    Err(_) => warn!("Consolidation: worker timed out for {}", date),
                }

                // One day per pass — no reason to tie up the worker.
                break;
            }

            sleep(Duration::from_secs(3600)).await;
        }
    });

    // Startup event
    bus.publish(Event {
        id: uuid::Uuid::new_v4(),
        timestamp: chrono::Utc::now(),
        source: "mavis_core".to_string(),
        event_type: EventType::SystemWake,
        payload: serde_json::json!({ "status": "ready" }),
    });

    info!("MAVIS runtime ready. Close it with its key (scripts/mavis_power.sh), or Ctrl+C here.");

    wait_for_shutdown().await;

    // Out within a few seconds whatever happens, and at once on a second
    // Ctrl+C: a shutdown that waited on a busy worker kept the machine busy.
    tokio::spawn(async {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => warn!("Second Ctrl+C — leaving now"),
            _ = tokio::time::sleep(SHUTDOWN_LIMIT) => warn!("Shutdown taking too long — leaving now"),
        }
        bridge::worker_lifecycle::kill_own_worker(bridge::worker_bridge::WORKER_MODULE);
        std::process::exit(0);
    });
    // The worker goes first: it may be in the middle of a reply, and needs
    // nothing saved.
    bridge::worker_lifecycle::kill_own_worker(bridge::worker_bridge::WORKER_MODULE);

    // Final save
    if let Err(e) = memory_for_shutdown.save_working().await {
        warn!("Final working memory save failed: {}", e);
    }

    bus.close();
    info!("EventBus closed — signaling all subsystems to shut down");

    if let Some(h) = stt_handle {
        h.stop();
        drop(h);
    }

    let timeout = std::time::Duration::from_secs(2);
    let _ = tokio::join!(
        tokio::time::timeout(timeout, ctx_handle),
        tokio::time::timeout(timeout, planner_handle),
        tokio::time::timeout(timeout, exec_handle),
        tokio::time::timeout(timeout, gate_handle),
        tokio::time::timeout(timeout, dbus_handle),
        tokio::time::timeout(timeout, hotkeys_handle),
        tokio::time::timeout(timeout, watcher_handle),
        tokio::time::timeout(timeout, bridge_handle),
        tokio::time::timeout(timeout, stt_task),
        tokio::time::timeout(timeout, warmup_handle),
        tokio::time::timeout(timeout, orb_handle),
        tokio::time::timeout(timeout, router_handle),
        tokio::time::timeout(timeout, energy_handle),
        tokio::time::timeout(timeout, ctx_poll_handle),
        tokio::time::timeout(timeout, sentinel_handle),
    );

    info!("MAVIS shutdown complete.");
    Ok(())
}

/// What MAVIS says when it couldn't hear: the reason the worker gave, in
/// plain words.
fn hearing_failure_line(worker_error: Option<&str>) -> &'static str {
    match worker_error {
        Some(e) if e.contains("still loading") => {
            "I can't hear you yet. My speech model is still loading; give me a minute."
        }
        Some(e) if e.contains("isn't downloaded") => {
            "I can't hear you. My speech model isn't downloaded, and I couldn't fetch it."
        }
        _ => "Sorry, something went wrong with my hearing just then.",
    }
}

/// Whether to move focus off the orb. Only once, as it opens: that focus
/// was taken, not given. Later the user got there by switching window or
/// workspace, and moving focus back would drag them to where they had been.
fn hand_focus_back(already: bool, since_open: std::time::Duration) -> bool {
    !already && since_open <= std::time::Duration::from_secs(20)
}

/// Is this one of MAVIS's own windows (the orb)? By pid where the
/// compositor reports one; by title for backends that don't (minifb sets
/// no app_id, so it shows up as "unknown" with the title "MAVIS").
fn is_own_window(w: &WindowInfo) -> bool {
    w.pid == Some(std::process::id())
        || (w.window_title == "MAVIS" && (w.app_name.is_empty() || w.app_name == "unknown"))
}

/// Ctrl+C, or SIGTERM from `kill` or a service manager — either way the
/// working memory is saved on the way out.
async fn wait_for_shutdown() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => info!("Shutdown signal received."),
                _ = term.recv() => info!("Terminate signal received."),
                _ = util::quit_requested() => info!("Asked to close (the power key)."),
            }
            return;
        }
    }
    tokio::select! {
        _ = tokio::signal::ctrl_c() => info!("Shutdown signal received."),
        _ = util::quit_requested() => info!("Asked to close."),
    }
}

/// Installed app names for the speech recogniser's vocabulary, kept short:
/// Whisper only reads so much of its prompt.
fn speech_hints(open: &[String], apps: &[context_snapshot::AppEntry]) -> String {
    let mut installed: Vec<&str> = apps.iter().map(|a| a.name.as_str()).collect();
    installed.sort_unstable();
    // Open apps first, then the installed ones, each name once.
    let mut names: Vec<&str> = Vec::new();
    for name in open.iter().map(String::as_str).chain(installed) {
        if !names.iter().any(|n| n.eq_ignore_ascii_case(name)) {
            names.push(name);
        }
    }
    let mut out = String::new();
    for name in names {
        // Whisper reads this prompt again on every transcription, so it's
        // a cost each time; the names that fit, alphabetically.
        if out.len() + name.len() + 2 > 250 {
            break;
        }
        if !out.is_empty() {
            out.push_str(", ");
        }
        out.push_str(name);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn open_apps_come_first_in_the_speech_hints() {
        let apps: Vec<context_snapshot::AppEntry> = (0..40)
            .map(|i| context_snapshot::AppEntry { name: format!("Application {:02}", i), ..Default::default() })
            .chain(std::iter::once(context_snapshot::AppEntry { name: "zeta".into(), ..Default::default() }))
            .collect();
        let hints = speech_hints(&["zeta".into(), "zeta".into()], &apps);
        assert!(hints.starts_with("zeta, Application 00"), "{}", hints);
        assert_eq!(hints.matches("zeta").count(), 1);
        assert!(hints.len() <= 250);
        assert!(!speech_hints(&[], &apps).contains("zeta"), "an app that isn't open can fall off the end");
    }

    #[test]
    fn a_hearing_failure_is_explained() {
        assert!(hearing_failure_line(Some("speech model is still loading")).contains("still loading"));
        assert!(hearing_failure_line(Some("STT failed: speech model small.en isn't downloaded and couldn't be fetched")).contains("isn't downloaded"));
        assert!(hearing_failure_line(None).starts_with("Sorry"));
    }

    #[test]
    fn focus_is_handed_back_only_as_the_orb_opens() {
        assert!(hand_focus_back(false, Duration::from_secs(2)));
        assert!(!hand_focus_back(true, Duration::from_secs(4)));
        // Switching to the orb's workspace later is the user's own doing.
        assert!(!hand_focus_back(false, Duration::from_secs(300)));
    }
}