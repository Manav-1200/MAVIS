// mavis_core/src/system/hotkeys.rs
// Wayland-compatible hotkey activation via Unix domain socket.
// Bind a key to scripts/toggle_listen.sh, which writes "toggle_listen" here;
// the power key (mavis-key, or scripts/mavis_power.sh) writes "quit" to close MAVIS.

use crate::event_bus::EventBus;
use crate::models::event::{Event, EventType};
use anyhow::Result;
use log::{info, warn};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::net::UnixListener;

pub struct HotkeyManager {
    bus: Arc<EventBus>,
}

impl HotkeyManager {
    pub fn new(bus: Arc<EventBus>) -> Self {
        Self { bus }
    }

    pub async fn run(&mut self) {
        let socket = crate::util::hotkey_socket();
        let _ = tokio::fs::remove_file(&socket).await;

        let listener = match UnixListener::bind(&socket) {
            Ok(l) => l,
            Err(e) => {
                warn!("HotkeyManager: failed to bind socket at {}: {}", socket.display(), e);
                return;
            }
        };
        // What's typed here is taken as the user speaking: only they may.
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600));
        }

        let mut rx = self.bus.subscribe();
        info!("HotkeyManager: listening on {}", socket.display());

        loop {
            tokio::select! {
                accept_result = listener.accept() => {
                    match accept_result {
                        Ok((stream, _addr)) => {
                            let bus = Arc::clone(&self.bus);
                            tokio::spawn(async move {
                                if let Err(e) = handle_connection(stream, bus).await {
                                    warn!("HotkeyManager: connection error: {}", e);
                                }
                            });
                        }
                        Err(e) => {
                            warn!("HotkeyManager: accept error: {}", e);
                        }
                    }
                }
                bus_event = rx.recv() => {
                    if let Err(tokio::sync::broadcast::error::RecvError::Closed) = bus_event {
                        info!("HotkeyManager: bus closed, shutting down");
                        break;
                    }
                }
            }
        }
    }
}

async fn handle_connection(stream: tokio::net::UnixStream, bus: Arc<EventBus>) -> Result<()> {
    let reader = BufReader::new(stream);
    let mut lines = reader.lines();

    while let Ok(Some(line)) = lines.next_line().await {
        if line.trim().is_empty() {
            continue;
        }

        let intent = if line.starts_with('{') {
            match serde_json::from_str::<serde_json::Value>(&line) {
                Ok(json) => json
                    .get("intent")
                    .and_then(|v| v.as_str())
                    .unwrap_or("unknown")
                    .to_string(),
                Err(_) => line.trim().to_string(),
            }
        } else {
            line.trim().to_string()
        };

        info!("HotkeyManager: received intent '{}'", intent);

        // The power key: closed as on Ctrl+C, memory saved. Only the user
        // can write here (the socket is 0600).
        if intent == "quit" {
            crate::util::request_quit();
            continue;
        }

        // `toggle_listen` controls listening; anything else is typed speech.
        let event_type = if intent == "toggle_listen" {
            EventType::ListenToggle
        } else {
            EventType::UserIntent
        };
        let event = Event {
            id: uuid::Uuid::new_v4(),
            timestamp: chrono::Utc::now(),
            source: "hotkey_manager".to_string(),
            event_type,
            // "text" as speech has it: typed requests were missing from
            // the conversation the model sees.
            payload: serde_json::json!({
                "intent": intent,
                "text": intent,
                "trigger": "hotkey",
            }),
        };
        bus.publish(event);
    }

    Ok(())
}