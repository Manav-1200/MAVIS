// mavis_core/src/bridge/worker_bridge.rs
//! Bridges WorkerRequest events to the Python worker over UDS.
//! Protocol: length-prefixed JSON, both directions.

use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use log::{error, info, warn};
use tokio::sync::broadcast;
use tokio::time::interval;

use crate::bridge::worker_lifecycle::{exchange, WorkerLifecycle};
use crate::event_bus::EventBus;
use crate::models::event::{Event, EventType};

const HEALTH_INTERVAL: Duration = Duration::from_secs(30);
const UNHEALTHY_RESTART: u32 = 3;
/// The Python module the worker runs as.
pub const WORKER_MODULE: &str = "mavis.worker";

/// The project's own environment, from mavis_core where MAVIS runs.
const PROJECT_PYTHON: &str = "../.venv/bin/python3";

/// The Python to run the worker with: MAVIS_PYTHON_PATH, else the project's
/// environment, else the system's. Started without the variable, the
/// system's Python has none of the worker's libraries.
pub fn worker_python() -> String {
    pick_python(std::env::var("MAVIS_PYTHON_PATH").ok(), std::path::Path::new(PROJECT_PYTHON).exists())
}

fn pick_python(configured: Option<String>, project_exists: bool) -> String {
    match configured.filter(|p| !p.trim().is_empty()) {
        Some(path) => path,
        None if project_exists => PROJECT_PYTHON.to_string(),
        None => "python3".to_string(),
    }
}

pub struct WorkerBridge {
    lifecycle: Arc<tokio::sync::Mutex<WorkerLifecycle>>,
}

impl Default for WorkerBridge {
    fn default() -> Self {
        Self::new()
    }
}

impl WorkerBridge {
    pub fn new() -> Self {
        let python_path = worker_python();
        info!("WorkerBridge using Python interpreter: {}", python_path);
        Self {
            lifecycle: Arc::new(tokio::sync::Mutex::new(WorkerLifecycle::new(&python_path, WORKER_MODULE))),
        }
    }

    pub async fn run(self, bus: Arc<EventBus>) -> Result<()> {
        info!("WorkerBridge starting");

        // Eagerly spawn the worker so the socket is ready before any requests
        if let Err(e) = self.lifecycle.lock().await.ensure_running().await {
            error!("Failed to spawn worker at startup: {}", e);
            // Continue anyway — health check will retry
        }

        let mut rx = bus.subscribe();
        let mut health_tick = interval(HEALTH_INTERVAL);
        // Checks failed in a row: a worker that's alive but stuck is
        // restarted after a few, not on the first (it may just be busy).
        let mut unhealthy = 0;

        loop {
            tokio::select! {
                bus_result = rx.recv() => {
                    match bus_result {
                        Ok(event) => {
                            // Each on its own, so a reply being worked out never
                            // holds up what comes after it, "stop" included.
                            if event.event_type == EventType::WorkerRequest {
                                let lifecycle = Arc::clone(&self.lifecycle);
                                let bus = Arc::clone(&bus);
                                let event = event.clone();
                                tokio::spawn(async move {
                                    if let Err(e) = handle_event(&lifecycle, &event, &bus).await {
                                        error!("Worker request failed: {}", e);
                                        let resp = Event {
                                            id: uuid::Uuid::new_v4(),
                                            timestamp: chrono::Utc::now(),
                                            source: "worker_bridge".to_string(),
                                            event_type: EventType::WorkerResponse,
                                            payload: serde_json::json!({
                                                "request_id": event.id.to_string(),
                                                "request_type": event.payload["request_type"].clone(),
                                                "intent_id": event.payload["intent_id"].clone(),
                                                "error": e.to_string(),
                                                "type": "error"
                                            }),
                                        };
                                        bus.publish(resp);
                                    }
                                });
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(n)) => {
                            warn!("WorkerBridge lagged by {} events", n);
                        }
                        Err(broadcast::error::RecvError::Closed) => {
                            info!("WorkerBridge: event bus closed");
                            break;
                        }
                    }
                }
                _ = health_tick.tick() => {
                    let running = self.lifecycle.lock().await.is_running();
                    // Asked without holding the worker's lock, and briefly:
                    // a busy worker mustn't hold up requests, "stop" included.
                    let healthy = running && healthy().await;
                    let mut lifecycle = self.lifecycle.lock().await;
                    if running {
                        if !healthy {
                            unhealthy += 1;
                            warn!("Worker didn't answer its health check ({} in a row)", unhealthy);
                            if unhealthy >= UNHEALTHY_RESTART {
                                warn!("Worker stuck; restarting it");
                                lifecycle.record_crash();
                                unhealthy = 0;
                            }
                        } else {
                            // The worker unloads its own models when idle,
                            // keeping speech recognition loaded.
                            unhealthy = 0;
                        }
                    } else {
                        // Try to respawn if not running
                        if let Err(e) = lifecycle.ensure_running().await {
                            warn!("Worker respawn failed: {}", e);
                        }
                    }
                }
            }
        }

        info!("WorkerBridge shutting down");
        self.lifecycle.lock().await.shutdown().await;
        Ok(())
    }
}

/// How long a health check waits for its answer.
const HEALTH_WAIT: Duration = Duration::from_secs(10);

/// Whether the worker answers its health check in time.
async fn healthy() -> bool {
    match tokio::time::timeout(HEALTH_WAIT, exchange(r#"{"type":"health"}"#)).await {
        Ok(Ok(resp)) => serde_json::from_str::<serde_json::Value>(&resp)
            .ok()
            .and_then(|v| v.pointer("/payload/status").and_then(|s| s.as_str()).map(|s| s == "ok"))
            .unwrap_or(false),
        Ok(Err(e)) => {
            warn!("Health check failed: {}", e);
            false
        }
        Err(_) => false,
    }
}

/// Send one request, and publish its answer. The lifecycle is locked only
/// to make sure the worker runs, or to count it gone, never while waiting.
async fn handle_event(lifecycle: &tokio::sync::Mutex<WorkerLifecycle>, event: &Event, bus: &Arc<EventBus>) -> Result<()> {
    let request_json = serde_json::json!({
        "type": "WorkerRequest",
        "payload": event.payload
    })
    .to_string();

    let mut attempt = 1;
    let response_str = loop {
        lifecycle.lock().await.ensure_running().await?;
        match exchange(&request_json).await {
            Ok(resp) => break resp,
            Err(e) => {
                if !lifecycle.lock().await.lost(&e, attempt).await {
                    return Err(e.into());
                }
                attempt += 1;
            }
        }
    };

    let mut resp_event: Event = serde_json::from_str(&response_str).unwrap_or_else(|_| Event {
        id: uuid::Uuid::new_v4(),
        timestamp: chrono::Utc::now(),
        source: "worker_bridge".to_string(),
        event_type: EventType::WorkerResponse,
        payload: serde_json::json!({
            "request_id": event.id.to_string(),
            "raw": response_str,
        }),
    });

    // Which request this answers, so the planner can drop a stale one.
    if let (Some(id), true) = (event.payload.get("intent_id"), resp_event.payload.is_object()) {
        resp_event.payload["intent_id"] = id.clone();
    }
    bus.publish(resp_event);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_python_prefers_the_setting_then_the_project() {
        assert_eq!(pick_python(Some("/alpha/bin/python3".into()), true), "/alpha/bin/python3");
        assert_eq!(pick_python(None, true), PROJECT_PYTHON);
        assert_eq!(pick_python(Some("  ".into()), true), PROJECT_PYTHON);
        assert_eq!(pick_python(None, false), "python3");
    }
}