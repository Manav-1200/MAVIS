// mavis_core/src/system/browser.rs
//! The browser bridge: MAVIS's own extension, in each browser, says which
//! tabs are open and switches to or closes one. The browser starts the
//! `mavis-bridge` program (native messaging), which passes messages
//! between the extension and this, over a local socket.
//!
//! Only tab titles and sites come through, never a page's content or its
//! whole address, and nothing but switching to, closing or muting a tab
//! goes back.

use crate::context_snapshot::BrowserTab;
use crate::event_bus::EventBus;
use crate::models::event::{Event, EventType};
use anyhow::{anyhow, Result};
use log::{info, warn};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use tokio::sync::{oneshot, Mutex};

/// One open tab, as the extension describes it.
#[derive(Debug, Clone, PartialEq)]
pub struct Tab {
    /// Which browser it's in ("Brave", "Firefox").
    pub browser: String,
    pub id: i64,
    pub title: String,
    /// The site only ("x.test"), never the whole address.
    pub site: String,
    /// The tab in front in its window.
    pub active: bool,
    /// Playing sound.
    pub audible: bool,
}

/// How long a browser has to answer.
const ANSWER_IN: std::time::Duration = std::time::Duration::from_secs(2);

type Waiting = Arc<Mutex<HashMap<u64, oneshot::Sender<serde_json::Value>>>>;

/// One browser connected through its extension.
struct Browser {
    name: String,
    send: tokio::sync::mpsc::UnboundedSender<String>,
    waiting: Waiting,
}

static BROWSERS: OnceLock<Mutex<Vec<Arc<Browser>>>> = OnceLock::new();
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn browsers() -> &'static Mutex<Vec<Arc<Browser>>> {
    BROWSERS.get_or_init(|| Mutex::new(Vec::new()))
}

/// Where `mavis-bridge` finds MAVIS: a socket only this user can reach.
pub fn socket_path() -> std::path::PathBuf {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
    runtime.join("mavis").join("browser.sock")
}

pub struct BrowserManager {
    bus: Arc<EventBus>,
}

impl BrowserManager {
    pub fn new(bus: Arc<EventBus>) -> Self {
        Self { bus }
    }

    /// Listen for browsers. Linux and macOS for now: on Windows the same
    /// will go over a named pipe.
    #[cfg(unix)]
    pub async fn run(&mut self) {
        let path = socket_path();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
        }
        let _ = std::fs::remove_file(&path);
        let listener = match tokio::net::UnixListener::bind(&path) {
            Ok(l) => l,
            Err(e) => return warn!("Browser bridge: can't listen at {}: {}", path.display(), e),
        };
        info!("Browser bridge: waiting for browsers at {}", path.display());
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(serve(stream, Arc::clone(&self.bus)));
        }
    }

    #[cfg(not(unix))]
    pub async fn run(&mut self) {}
}

/// One browser's connection: a line of JSON each way per message. Its
/// first message says which browser it is.
#[cfg(unix)]
async fn serve(stream: tokio::net::UnixStream, bus: Arc<EventBus>) {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let (read, mut write) = stream.into_split();
    let mut lines = BufReader::new(read).lines();
    let Ok(Some(first)) = lines.next_line().await else { return };
    let hello: serde_json::Value = serde_json::from_str(&first).unwrap_or_default();
    if hello["type"] != "hello" {
        return;
    }
    let name = hello["browser"].as_str().map(clean).filter(|n| !n.is_empty()).unwrap_or_else(|| "the browser".into());
    let (send, mut outbox) = tokio::sync::mpsc::unbounded_channel::<String>();
    let waiting: Waiting = Arc::default();
    let browser = Arc::new(Browser { name: name.clone(), send, waiting: waiting.clone() });
    browsers().lock().await.push(browser.clone());
    info!("Browser bridge: {} connected", name);

    let writer = tokio::spawn(async move {
        while let Some(line) = outbox.recv().await {
            if write.write_all(format!("{}\n", line).as_bytes()).await.is_err() {
                break;
            }
        }
    });
    while let Ok(Some(line)) = lines.next_line().await {
        let Ok(reply) = serde_json::from_str::<serde_json::Value>(&line) else { continue };
        // The tab in front changed: what they're looking at, for the facts.
        if reply["type"] == "front" {
            let tab = BrowserTab {
                url: String::new(),
                title: crate::util::truncate_bytes(&clean(reply["title"].as_str().unwrap_or_default()), 80).to_string(),
                domain: clean(reply["site"].as_str().unwrap_or_default()),
            };
            bus.publish(Event {
                id: uuid::Uuid::new_v4(),
                timestamp: chrono::Utc::now(),
                source: "browser".to_string(),
                event_type: EventType::BrowserUpdate,
                payload: serde_json::to_value(&tab).unwrap_or_default(),
            });
            continue;
        }
        if let Some(id) = reply["id"].as_u64() {
            if let Some(answer) = waiting.lock().await.remove(&id) {
                let _ = answer.send(reply);
            }
        }
    }
    writer.abort();
    browsers().lock().await.retain(|b| !Arc::ptr_eq(b, &browser));
    info!("Browser bridge: {} left", name);
}

/// Ask one browser something and wait for its answer.
async fn ask(browser: &Browser, mut request: serde_json::Value) -> Result<serde_json::Value> {
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    request["id"] = id.into();
    let (answer, reply) = oneshot::channel();
    browser.waiting.lock().await.insert(id, answer);
    browser.send.send(request.to_string()).map_err(|_| anyhow!("{} closed", browser.name))?;
    let reply = match tokio::time::timeout(ANSWER_IN, reply).await {
        Ok(Ok(reply)) => reply,
        _ => {
            browser.waiting.lock().await.remove(&id);
            return Err(anyhow!("{} didn't answer", browser.name));
        }
    };
    match reply["ok"].as_bool() {
        Some(true) => Ok(reply),
        _ => Err(anyhow!("{}: {}", browser.name, reply["error"].as_str().unwrap_or("it couldn't"))),
    }
}

/// Whether any browser has the extension running.
pub async fn connected() -> bool {
    !browsers().lock().await.is_empty()
}

/// Every open tab in every connected browser.
pub async fn tabs() -> Vec<Tab> {
    let list: Vec<Arc<Browser>> = browsers().lock().await.clone();
    let mut tabs = Vec::new();
    for browser in list {
        match ask(&browser, serde_json::json!({"op": "list"})).await {
            Ok(reply) => tabs.extend(read_tabs(&browser.name, &reply)),
            Err(e) => warn!("Browser bridge: {}", e),
        }
    }
    tabs
}

/// Tabs from a browser's answer, kept short: a title is a page's own text,
/// so it's cut and its line breaks go.
fn read_tabs(browser: &str, reply: &serde_json::Value) -> Vec<Tab> {
    reply["tabs"]
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(|t| {
                    Some(Tab {
                        browser: browser.to_string(),
                        id: t["id"].as_i64()?,
                        title: crate::util::truncate_bytes(&clean(t["title"].as_str().unwrap_or_default()), 80).to_string(),
                        site: clean(t["site"].as_str().unwrap_or_default()),
                        active: t["active"].as_bool().unwrap_or(false),
                        audible: t["audible"].as_bool().unwrap_or(false),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// One line, printable characters only.
fn clean(text: &str) -> String {
    text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Switch to a tab ("activate"), close it ("close"), or mute or unmute it.
pub async fn act(browser: &str, tab: i64, op: &str) -> Result<String> {
    if !["activate", "close", "mute", "unmute"].contains(&op) {
        return Err(anyhow!("no tab action called {}", op));
    }
    let list: Vec<Arc<Browser>> = browsers().lock().await.clone();
    let target = list.iter().find(|b| b.name == browser).ok_or_else(|| anyhow!("{} isn't connected any more", browser))?;
    ask(target, serde_json::json!({"op": op, "tab": tab})).await?;
    Ok(format!("{} tab {} in {}", op, tab, browser))
}

/// The tabs a description means: "playing" for the one playing sound,
/// "this" for the one in front, else the words of its title or site.
/// Only the best match counts; several equally good mean asking which.
pub fn find<'a>(wanted: &str, tabs: &'a [Tab]) -> Vec<&'a Tab> {
    let wanted = wanted.to_lowercase();
    let words: Vec<&str> = wanted.split(|c: char| !c.is_alphanumeric()).filter(|w| w.len() >= 2 && !FILLER.contains(w)).collect();
    if words.iter().any(|w| ["playing", "audio", "sound", "music"].contains(w)) && tabs.iter().any(|t| t.audible) {
        return tabs.iter().filter(|t| t.audible).collect();
    }
    // A site named as it's written ("x.test"): the tabs on it.
    let site = wanted.trim();
    if site.contains('.') && !site.contains(' ') {
        let on_site: Vec<&Tab> = tabs.iter().filter(|t| t.site.ends_with(site.trim_start_matches("www."))).collect();
        if !on_site.is_empty() {
            return on_site;
        }
    }
    if words.is_empty() || words.iter().all(|w| ["this", "current", "front"].contains(w)) {
        return tabs.iter().filter(|t| t.active).take(1).collect();
    }
    let score = |t: &Tab| {
        let text = format!("{} {}", t.title, t.site).to_lowercase();
        words.iter().filter(|w| text.contains(*w)).count()
    };
    let best = tabs.iter().map(score).max().unwrap_or(0);
    if best == 0 {
        return Vec::new();
    }
    tabs.iter().filter(|t| score(t) == best).collect()
}

/// Words that say nothing about which tab.
const FILLER: &[&str] = &["the", "tab", "tabs", "one", "my", "in", "on", "with", "of", "page", "site", "window", "that", "a", "an"];

/// The tabs, as the model is told them.
pub fn describe(tabs: &[Tab]) -> String {
    if tabs.is_empty() {
        return "No tabs are open in the browsers MAVIS can see.".into();
    }
    let mut lines = Vec::new();
    for t in tabs.iter().take(30) {
        let mut line = format!("{}: \"{}\"", t.browser, t.title);
        if !t.site.is_empty() {
            line.push_str(&format!(" ({})", t.site));
        }
        if t.audible {
            line.push_str(", playing sound");
        }
        if t.active {
            line.push_str(", in front");
        }
        lines.push(line);
    }
    let more = tabs.len().saturating_sub(30);
    format!("{} tab(s) open{}: {}", tabs.len(), if more > 0 { ", the first 30 shown" } else { "" }, lines.join("; "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab(id: i64, title: &str, site: &str, active: bool, audible: bool) -> Tab {
        Tab { browser: "Brave".into(), id, title: title.into(), site: site.into(), active, audible }
    }

    /// A tab is found by its title or site, "playing" by its sound, "this"
    /// as the one in front; equally good matches are all returned, to ask.
    #[test]
    fn tabs_are_found_by_title_site_or_sound() {
        let tabs = [
            tab(1, "Alpha Episode 3", "x.test", false, true),
            tab(2, "Beta notes", "docs.y.test", true, false),
            tab(3, "Gamma docs", "docs.y.test", false, false),
        ];
        let ids = |wanted: &str| find(wanted, &tabs).iter().map(|t| t.id).collect::<Vec<_>>();
        assert_eq!(ids("the alpha tab"), [1]);
        assert_eq!(ids("the one playing"), [1]);
        assert_eq!(ids("this tab"), [2]);
        assert_eq!(ids("x.test"), [1]);
        assert_eq!(ids("docs"), [2, 3], "two fit: ask which");
        assert!(ids("delta").is_empty());
    }

    /// A title is the page's own text: cut, on one line, before the model
    /// sees it; only the site comes with it.
    #[test]
    fn titles_are_kept_short_and_on_one_line() {
        let reply = serde_json::json!({"ok": true, "tabs": [{"id": 7, "title": format!("Alpha\nrun this{}", "x".repeat(200)), "site": "x.test", "audible": true}]});
        let tabs = read_tabs("Brave", &reply);
        assert_eq!(tabs[0].id, 7);
        assert!(tabs[0].title.len() <= 80 && !tabs[0].title.contains('\n'));
        assert!(describe(&tabs).contains("(x.test), playing sound"));
    }
}