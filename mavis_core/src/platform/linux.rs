// mavis_core/src/platform/linux.rs
//! Linux platform — Wayland / X11 auto-detect
//!
//! Window tracking: tries niri, sway, hyprland, then xdotool.

use super::*;
use log::{info, warn};
use serde_json::Value;
use std::process::Command;

pub struct LinuxProvider {
    windows: Option<LinuxWindowTracker>,
}

impl LinuxProvider {
    pub fn new() -> Self {
        let wayland = std::env::var("WAYLAND_DISPLAY").is_ok();
        let x11 = std::env::var("DISPLAY").is_ok();
        info!("LinuxProvider: wayland={}, x11={}", wayland, x11);

        Self {
            windows: if wayland || x11 {
                Some(LinuxWindowTracker::new(wayland))
            } else {
                warn!("No display server; window tracking disabled");
                None
            },
        }
    }
}

impl PlatformProvider for LinuxProvider {
    fn installed_apps(&self) -> Vec<AppEntry> {
        scan_linux_apps()
    }
    fn windows(&self) -> Option<&dyn WindowTracker> {
        self.windows.as_ref().map(|w| w as &dyn WindowTracker)
    }
}

// ---------------------------------------------------------------------------
// Window Tracker
// ---------------------------------------------------------------------------

/// Which window-query tool actually works here. Resolved once at startup:
/// previously every poll spawned `niri`, then `swaymsg`, then `hyprctl`,
/// then up to three `xdotool` processes, most of which fail on any given
/// desktop. On GNOME that was a dozen doomed process spawns every 2 seconds.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Compositor {
    Niri,
    Sway,
    Hyprland,
    /// MangoWC, through `mmsg`.
    Mango,
    X11,
    None,
}

struct LinuxWindowTracker {
    compositor: Compositor,
}

impl LinuxWindowTracker {
    fn new(wayland: bool) -> Self {
        let compositor = Self::detect(wayland);
        info!("LinuxWindowTracker: using {:?}", compositor);
        Self { compositor }
    }

    /// Probe each backend once, at startup.
    ///
    /// Environment variables are used only to decide what to *try first* —
    /// never as proof. `NIRI_SOCKET` and friends leak into other sessions
    /// (a GNOME login can inherit `NIRI_SOCKET`), and trusting them would
    /// commit to the wrong compositor and fail every poll. Each candidate
    /// is confirmed by actually running it.
    fn detect(wayland: bool) -> Compositor {
        if wayland {
            // Order the attempts by what the environment hints at, then
            // verify. A hint that turns out wrong just costs one failed
            // spawn at startup rather than one every 2 seconds thereafter.
            let mut candidates: Vec<Compositor> = Vec::new();
            if std::env::var("NIRI_SOCKET").is_ok() {
                candidates.push(Compositor::Niri);
            }
            if std::env::var("HYPRLAND_INSTANCE_SIGNATURE").is_ok() {
                candidates.push(Compositor::Hyprland);
            }
            if std::env::var("SWAYSOCK").is_ok() {
                candidates.push(Compositor::Sway);
            }
            for c in [Compositor::Niri, Compositor::Hyprland, Compositor::Sway, Compositor::Mango] {
                if !candidates.contains(&c) {
                    candidates.push(c);
                }
            }

            for candidate in candidates {
                let works = match candidate {
                    Compositor::Niri => {
                        Self::run_cmd(&["niri", "msg", "--json", "windows"])
                            .filter(|o| o.starts_with('[') || o.starts_with('{'))
                            .is_some()
                    }
                    Compositor::Hyprland => {
                        Self::run_cmd(&["hyprctl", "activewindow", "-j"])
                            .filter(|o| o.starts_with('{'))
                            .is_some()
                    }
                    Compositor::Sway => Self::run_cmd(&["swaymsg", "-t", "get_tree"])
                        .filter(|o| o.starts_with('{'))
                        .is_some(),
                    Compositor::Mango => Self::run_cmd(&["mmsg", "get", "all-clients"])
                        .and_then(|o| Self::parse_mango_clients(&o))
                        .is_some(),
                    _ => false,
                };
                if works {
                    return candidate;
                }
            }
        }

        if std::env::var("DISPLAY").is_ok()
            && Self::run_cmd(&["xdotool", "getactivewindow"])
                .filter(|o| !o.is_empty())
                .is_some()
        {
            return Compositor::X11;
        }

        // On mango but mmsg didn't answer as expected: say what it gave, so
        // the next log shows why.
        if std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.to_lowercase().contains("mango")) {
            let said = Command::new("mmsg").args(["get", "all-clients"]).output();
            match said {
                Ok(out) => warn!(
                    "Window tracker: `mmsg get all-clients` exited {:?}: {:?} {:?}",
                    out.status.code(),
                    String::from_utf8_lossy(&out.stdout).chars().take(200).collect::<String>(),
                    String::from_utf8_lossy(&out.stderr).chars().take(200).collect::<String>()
                ),
                Err(e) => warn!("Window tracker: mmsg couldn't run: {}", e),
            }
        }

        // GNOME Wayland and other unsupported compositors land here. Window
        // tracking is simply unavailable rather than retried forever.
        warn!("No supported window tracker found; window context disabled");
        Compositor::None
    }

    /// Run a command and return its stdout, or None if it failed.
    ///
    /// Checks the exit status: previously a command that existed but errored
    /// (niri outside a niri session, say) returned `Some("")`, which reads
    /// as success to every caller.
    fn run_cmd(args: &[&str]) -> Option<String> {
        let output = Command::new(args[0]).args(&args[1..]).output().ok()?;
        if !output.status.success() {
            return None;
        }
        let s = String::from_utf8(output.stdout).ok()?.trim().to_string();
        if s.is_empty() {
            None
        } else {
            Some(s)
        }
    }

    fn parse_niri_windows(json: &str) -> Option<(String, String, u32)> {
        let v: Value = serde_json::from_str(json).ok()?;
        let wins = v.as_array()?;
        for w in wins {
            if w.get("is_focused")?.as_bool()? {
                let title = w.get("title")?.as_str()?.to_string();
                let app = w.get("app_id")?.as_str().unwrap_or("unknown").to_string();
                let pid = w.get("pid")?.as_u64()? as u32;
                return Some((app, title, pid));
            }
        }
        None
    }

    /// Same niri call as above, but keeps every window instead of only the
    /// focused one — niri already returns the full list (with workspace and
    /// focus flags), we were discarding it.
    fn parse_niri_all_windows(json: &str, workspaces: Option<&str>) -> Option<Vec<WindowInfo>> {
        let v: Value = serde_json::from_str(json).ok()?;
        let wins = v.as_array()?;
        // niri's workspace_id is an internal id; the number the user sees
        // is the workspace's idx.
        let shown = Self::niri_workspace_numbers(workspaces.unwrap_or("[]"));
        let mut out = Vec::new();
        for w in wins {
            let id = w.get("workspace_id").and_then(|x| x.as_u64());
            out.push(WindowInfo {
                app_name: w
                    .get("app_id")
                    .and_then(|a| a.as_str())
                    .unwrap_or("unknown")
                    .to_string(),
                window_title: w.get("title").and_then(|t| t.as_str()).unwrap_or("").to_string(),
                pid: w.get("pid").and_then(|p| p.as_u64()).map(|p| p as u32),
                workspace_id: id.map(|id| shown.get(&id).copied().unwrap_or(id)),
                is_focused: w.get("is_focused").and_then(|x| x.as_bool()).unwrap_or(false),
                id: w.get("id").and_then(|x| x.as_u64()),
            });
        }
        Some(out)
    }

    /// `niri msg --json workspaces` → internal id to the number shown.
    fn niri_workspace_numbers(json: &str) -> std::collections::HashMap<u64, u64> {
        let v: Value = serde_json::from_str(json).unwrap_or(Value::Null);
        v.as_array()
            .map(|list| {
                list.iter()
                    .filter_map(|w| Some((w.get("id")?.as_u64()?, w.get("idx")?.as_u64()?)))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// `mmsg get all-clients`: each client's id, appid, title, pid, tags
    /// (the first is its workspace) and is_focused.
    fn parse_mango_clients(json: &str) -> Option<Vec<WindowInfo>> {
        let v: Value = serde_json::from_str(json).ok()?;
        // A list, or an object holding one ({"clients": [...]}).
        let list = match &v {
            Value::Array(list) => list,
            Value::Object(map) => map.values().find_map(|x| x.as_array())?,
            _ => return None,
        };
        Some(
            list.iter()
                .map(|c| WindowInfo {
                    app_name: c.get("appid").and_then(|a| a.as_str()).unwrap_or("unknown").to_string(),
                    window_title: c.get("title").and_then(|t| t.as_str()).unwrap_or("").to_string(),
                    pid: c.get("pid").and_then(|p| p.as_u64()).map(|p| p as u32),
                    workspace_id: c.get("tags").and_then(|t| t.as_array()).and_then(|t| t.first()).and_then(|t| t.as_u64()),
                    is_focused: c.get("is_focused").and_then(|f| f.as_bool()).unwrap_or(false),
                    id: c.get("id").and_then(|i| i.as_u64()),
                })
                .collect(),
        )
    }

    fn mango_clients() -> Option<Vec<WindowInfo>> {
        Self::run_cmd(&["mmsg", "get", "all-clients"]).and_then(|j| Self::parse_mango_clients(&j))
    }

    fn parse_sway_tree(json: &str) -> Option<(String, String, u32)> {
        let v: Value = serde_json::from_str(json).ok()?;
        Self::sway_find_focused(&v)
    }

    fn sway_find_focused(v: &Value) -> Option<(String, String, u32)> {
        if v.get("focused")?.as_bool()? {
            let app = v.get("app_id")?.as_str()?.to_string();
            let title = v.get("name")?.as_str()?.to_string();
            let pid = v.get("pid")?.as_u64()? as u32;
            return Some((app, title, pid));
        }
        for node in v.get("nodes")?.as_array()? {
            if let Some(r) = Self::sway_find_focused(node) {
                return Some(r);
            }
        }
        for node in v.get("floating_nodes")?.as_array()? {
            if let Some(r) = Self::sway_find_focused(node) {
                return Some(r);
            }
        }
        None
    }

    fn parse_hypr_active(json: &str) -> Option<(String, String, u32)> {
        let v: Value = serde_json::from_str(json).ok()?;
        let app = v.get("class")?.as_str()?.to_string();
        let title = v.get("title")?.as_str()?.to_string();
        let pid = v.get("pid")?.as_u64()? as u32;
        Some((app, title, pid))
    }

    fn xdotool_active() -> Option<(String, String, u32)> {
        let id = Self::run_cmd(&["xdotool", "getactivewindow"])?;
        let title = Self::run_cmd(&["xdotool", "getwindowname", &id]).unwrap_or_default();
        let pid = Self::run_cmd(&["xdotool", "getwindowpid", &id])
            .and_then(|s| s.parse().ok())?;
        Some(("unknown".to_string(), title, pid))
    }
}

impl WindowTracker for LinuxWindowTracker {
    fn active_window(&self) -> Result<(String, String, u32), PlatformError> {
        match self.compositor {
            Compositor::Niri => Self::run_cmd(&["niri", "msg", "--json", "windows"])
                .and_then(|j| Self::parse_niri_windows(&j)),
            Compositor::Sway => Self::run_cmd(&["swaymsg", "-t", "get_tree"])
                .and_then(|j| Self::parse_sway_tree(&j)),
            Compositor::Hyprland => Self::run_cmd(&["hyprctl", "activewindow", "-j"])
                .and_then(|j| Self::parse_hypr_active(&j)),
            Compositor::Mango => Self::mango_clients()
                .and_then(|list| list.into_iter().find(|w| w.is_focused))
                .map(|w| (w.app_name, w.window_title, w.pid.unwrap_or(0))),
            Compositor::X11 => Self::xdotool_active(),
            Compositor::None => None,
        }
        .ok_or_else(|| PlatformError("No window tracker available".into()))
    }

    fn open_windows(&self) -> Result<Vec<WindowInfo>, PlatformError> {
        if self.compositor == Compositor::Niri {
            if let Some(json) = Self::run_cmd(&["niri", "msg", "--json", "windows"]) {
                let workspaces = Self::run_cmd(&["niri", "msg", "--json", "workspaces"]);
                if let Some(list) = Self::parse_niri_all_windows(&json, workspaces.as_deref()) {
                    if !list.is_empty() {
                        return Ok(list);
                    }
                }
            }
        }
        if self.compositor == Compositor::Mango {
            return Ok(Self::mango_clients().unwrap_or_default());
        }
        if self.compositor == Compositor::None {
            return Ok(Vec::new());
        }
        // Other compositors don't have an equivalent full-list parser yet;
        // fall back to the focused window so callers still get something
        // rather than an error.
        self.active_window().map(|(app, title, pid)| {
            vec![WindowInfo {
                app_name: app,
                window_title: title,
                pid: Some(pid),
                workspace_id: None,
                is_focused: true,
                id: None,
            }]
        })
    }

    fn close_window(&self, id: u64) -> Result<(), PlatformError> {
        match self.compositor {
            Compositor::Niri => {
                let id = id.to_string();
                let ok = Command::new("niri")
                    .args(["msg", "action", "close-window", "--id", &id])
                    .status()
                    .map(|s| s.success())
                    .unwrap_or(false);
                if ok {
                    Ok(())
                } else {
                    Err(PlatformError(format!("niri could not close window {}", id)))
                }
            }
            Compositor::Mango if mango_ok(&["dispatch", "killclient", &format!("client,{}", id)]) => Ok(()),
            Compositor::Mango => Err(PlatformError(format!("mango could not close window {}", id))),
            _ => Err(PlatformError("closing windows isn't supported on this desktop yet".into())),
        }
    }

    fn focus_window(&self, id: u64) -> Result<(), PlatformError> {
        if self.compositor != Compositor::Niri {
            return Err(PlatformError("focusing windows isn't supported on this desktop yet".into()));
        }
        let id = id.to_string();
        match Command::new("niri").args(["msg", "action", "focus-window", "--id", &id]).status() {
            Ok(s) if s.success() => Ok(()),
            _ => Err(PlatformError(format!("niri could not focus window {}", id))),
        }
    }

    fn focus_workspace(&self, index: u64) -> Result<(), PlatformError> {
        let n = index.to_string();
        let ran = match self.compositor {
            Compositor::Niri => run_ok("niri", &["msg", "action", "focus-workspace", &n]),
            Compositor::Sway => run_ok("swaymsg", &["workspace", "number", &n]),
            Compositor::Hyprland => run_ok("hyprctl", &["dispatch", "workspace", &n]),
            // Workspaces are tags in mango.
            Compositor::Mango => mango_ok(&["dispatch", &format!("view,{},0", n)]),
            _ => return Err(PlatformError("switching workspaces isn't supported on this desktop yet".into())),
        };
        ran.then_some(()).ok_or_else(|| PlatformError(format!("couldn't switch to workspace {}", index)))
    }

    fn fullscreen_window(&self, id: u64) -> Result<(), PlatformError> {
        // Focus it first, then the compositor's own full-screen toggle,
        // which acts on the focused window everywhere.
        let ran = match self.compositor {
            Compositor::Niri => {
                self.focus_window(id)?;
                run_ok("niri", &["msg", "action", "fullscreen-window"])
            }
            Compositor::Mango => mango_ok(&["dispatch", "togglefullscreen", &format!("client,{}", id)]),
            _ => return Err(PlatformError("full screen isn't supported on this desktop yet".into())),
        };
        ran.then_some(()).ok_or_else(|| PlatformError("couldn't make it full screen".into()))
    }

    fn move_window_to_workspace(&self, id: u64, index: u64) -> Result<(), PlatformError> {
        let n = index.to_string();
        let ran = match self.compositor {
            // Focused first; the window is followed to its new workspace.
            Compositor::Niri => {
                self.focus_window(id)?;
                run_ok("niri", &["msg", "action", "move-window-to-workspace", &n])
            }
            Compositor::Sway => run_ok("swaymsg", &[&format!("[con_id={}]", id), "move", "container", "to", "workspace", "number", &n]),
            Compositor::Mango => mango_ok(&["dispatch", &format!("tag,{},0", n), &format!("client,{}", id)]),
            _ => return Err(PlatformError("moving windows between workspaces isn't supported on this desktop yet".into())),
        };
        ran.then_some(()).ok_or_else(|| PlatformError(format!("couldn't move it to workspace {}", index)))
    }

    /// Resolve the project for a window by walking its process tree.
    /// Verified against real /proc output: a GUI editor's own cwd is
    /// usually just $HOME, but its shell children sit in the real project
    /// directory. Browser subprocesses report junk paths under /proc/*,
    /// which the filter below discards.
    fn current_project(&self, pid: u32) -> Option<ProjectInfo> {
        use std::sync::Mutex;
        use std::time::{Duration, Instant};
        // Even with a single /proc pass this is the most expensive thing in
        // the poll. The answer changes when the user switches window, not
        // every 2 s, so cache per-pid and refresh at most every 30 s.
        static CACHE: Mutex<Option<(u32, Instant, Option<ProjectInfo>)>> = Mutex::new(None);
        if let Ok(cache) = CACHE.lock() {
            if let Some((cached_pid, at, result)) = cache.as_ref() {
                if *cached_pid == pid && at.elapsed() < Duration::from_secs(30) {
                    return result.clone();
                }
            }
        }

        let home = std::env::var("HOME").unwrap_or_default();
        let tree = build_process_tree();
        let mut candidates = vec![pid];
        candidates.extend(descendants_from_tree(&tree, pid));

        for p in candidates {
            let cwd = match std::fs::read_link(format!("/proc/{}/cwd", p)) {
                Ok(c) => c,
                Err(_) => continue,
            };
            let cwd_str = cwd.to_string_lossy().to_string();
            if cwd_str.starts_with("/proc/") || cwd_str == home || cwd_str == "/" {
                continue;
            }
            if let Some(root) = find_git_root(&cwd) {
                let name = root
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| root.to_string_lossy().to_string());
                let found = Some(ProjectInfo {
                    name,
                    path: root.to_string_lossy().to_string(),
                    git_branch: read_git_branch(&root),
                });
                if let Ok(mut cache) = CACHE.lock() {
                    *cache = Some((pid, Instant::now(), found.clone()));
                }
                return found;
            }
        }
        // Cache the negative too — otherwise a browser window (which never
        // has a project) would redo the whole walk on every poll.
        if let Ok(mut cache) = CACHE.lock() {
            *cache = Some((pid, Instant::now(), None));
        }
        None
    }

}

// ---------------------------------------------------------------------------
// Project detection helpers (Linux /proc)
// ---------------------------------------------------------------------------

/// Snapshot of every process's parent, built from one pass over /proc.
///
/// This replaces a recursive `collect_children` that rescanned all of /proc
/// for each descendant: at depth 3 with a few hundred processes that meant
/// well over a hundred full directory walks and tens of thousands of file
/// reads — every 2 seconds. It was survivable on a light compositor and
/// took down a GNOME session, which runs far more processes.
///
/// One scan, O(processes). The map is then walked in memory.
fn build_process_tree() -> std::collections::HashMap<u32, Vec<u32>> {
    let mut tree: std::collections::HashMap<u32, Vec<u32>> = std::collections::HashMap::new();
    let entries = match std::fs::read_dir("/proc") {
        Ok(e) => e,
        Err(_) => return tree,
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let pid: u32 = match name.parse() {
            Ok(p) => p,
            Err(_) => continue,
        };
        let stat = match std::fs::read_to_string(format!("/proc/{}/stat", pid)) {
            Ok(s) => s,
            Err(_) => continue,
        };
        // The comm field can contain spaces and is parenthesised, so split
        // on the LAST ") " to reach the fields after it; ppid is the 2nd.
        if let Some((_, after)) = stat.rsplit_once(") ") {
            let mut fields = after.split_whitespace();
            let _state = fields.next();
            if let Some(ppid) = fields.next().and_then(|p| p.parse::<u32>().ok()) {
                tree.entry(ppid).or_default().push(pid);
            }
        }
    }
    tree
}

/// Descendants of `pid` from a prebuilt tree, breadth-first, bounded in both
/// depth and total count so a pathological process tree can't stall the poll.
fn descendants_from_tree(
    tree: &std::collections::HashMap<u32, Vec<u32>>,
    pid: u32,
) -> Vec<u32> {
    const MAX_DEPTH: u8 = 3;
    const MAX_NODES: usize = 64;

    let mut out = Vec::new();
    let mut frontier = vec![pid];
    for _ in 0..MAX_DEPTH {
        let mut next = Vec::new();
        for p in frontier {
            if let Some(children) = tree.get(&p) {
                for &c in children {
                    if out.len() >= MAX_NODES {
                        return out;
                    }
                    out.push(c);
                    next.push(c);
                }
            }
        }
        if next.is_empty() {
            break;
        }
        frontier = next;
    }
    out
}

/// Walk upward from `start` looking for a .git directory.
fn find_git_root(start: &std::path::Path) -> Option<std::path::PathBuf> {
    let mut current = start.to_path_buf();
    for _ in 0..20 {
        if current.join(".git").is_dir() {
            return Some(current);
        }
        if !current.pop() {
            return None;
        }
    }
    None
}

/// Branch name from .git/HEAD, or a short commit hash if detached.
fn read_git_branch(git_root: &std::path::Path) -> Option<String> {
    let head = std::fs::read_to_string(git_root.join(".git").join("HEAD")).ok()?;
    let head = head.trim();
    if let Some(branch) = head.strip_prefix("ref: refs/heads/") {
        Some(branch.to_string())
    } else {
        Some(head.chars().take(8).collect())
    }
}

// ---------------------------------------------------------------------------
// Installed application discovery (freedesktop .desktop files)
// ---------------------------------------------------------------------------

/// Drop freedesktop field codes (%U, %F, %i ...) from an Exec line.
fn strip_field_codes(exec: &str) -> String {
    exec.split_whitespace()
        .filter(|t| !(t.len() == 2 && t.starts_with('%')))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Parse one .desktop file. Returns None for anything that isn't a
/// launchable application: hidden entries, non-Application types, and
/// sub-actions (the `[Desktop Action ...]` sections that give a browser
/// its "New Incognito Window" entries — those aren't separate apps).
///
/// `id` is the file's desktop id; `installed` says whether a program is
/// there, for TryExec: an entry left behind by an uninstalled app is skipped.
fn parse_desktop_file(content: &str, id: &str, installed: impl Fn(&str) -> bool) -> Option<AppEntry> {
    let mut name: Option<String> = None;
    let mut exec: Option<String> = None;
    let mut opens: Vec<String> = Vec::new();
    let mut kinds: Vec<String> = Vec::new();
    let mut window_class = String::new();
    let mut listed: Vec<String> = Vec::new();
    // Each [Desktop Action x] section: (its key, name, command).
    let mut actions: Vec<(String, Option<String>, Option<String>)> = Vec::new();
    let mut in_entry = false;
    let mut in_action = false;

    for line in content.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            in_action = false;
            if let Some(key) = line.strip_prefix("[Desktop Action ").and_then(|l| l.strip_suffix(']')) {
                actions.push((key.to_string(), None, None));
                in_action = true;
            }
            continue;
        }
        if !in_entry {
            if let Some((_, action_name, action_exec)) = actions.last_mut().filter(|_| in_action) {
                if let Some(v) = line.strip_prefix("Name=") {
                    action_name.get_or_insert_with(|| v.to_string());
                } else if let Some(v) = line.strip_prefix("Exec=") {
                    action_exec.get_or_insert_with(|| strip_field_codes(v));
                }
            }
            continue;
        }
        if let Some(v) = line.strip_prefix("TryExec=") {
            if !installed(v.trim()) {
                return None;
            }
        } else if let Some(v) = line.strip_prefix("StartupWMClass=") {
            window_class = v.trim().to_string();
        } else if let Some(v) = line.strip_prefix("Actions=") {
            listed = v.split(';').filter(|a| !a.is_empty()).map(String::from).collect();
        } else if let Some(v) = line.strip_prefix("Keywords=") {
            kinds.extend(v.split(';').flat_map(|k| k.split_whitespace()).map(str::to_lowercase));
        } else if let Some(v) = line.strip_prefix("Name=") {
            if name.is_none() {
                name = Some(v.to_string());
            }
        } else if let Some(v) = line.strip_prefix("Exec=") {
            if exec.is_none() {
                exec = Some(v.to_string());
            }
        } else if let Some(v) = line.strip_prefix("MimeType=") {
            opens = v.split(';').filter(|m| !m.is_empty()).map(String::from).collect();
        } else if let Some(v) = line.strip_prefix("GenericName=") {
            kinds.extend(v.split_whitespace().map(str::to_lowercase));
        } else if let Some(v) = line.strip_prefix("Categories=") {
            kinds.extend(v.split(';').flat_map(category_words));
        } else if let Some(v) = line.strip_prefix("NoDisplay=") {
            if v.eq_ignore_ascii_case("true") {
                return None;
            }
        } else if let Some(v) = line.strip_prefix("Hidden=") {
            if v.eq_ignore_ascii_case("true") {
                return None;
            }
        } else if let Some(v) = line.strip_prefix("Type=") {
            if v != "Application" {
                return None;
            }
        }
    }

    match (name, exec) {
        (Some(n), Some(e)) if !n.is_empty() && !e.is_empty() => Some(AppEntry {
            name: n,
            exec: strip_field_codes(&e),
            opens_links: opens.iter().any(|m| m == "x-scheme-handler/http" || m == "x-scheme-handler/https"),
            opens,
            kinds,
            id: id.to_string(),
            window_class,
            // Only the actions the entry lists, in its order.
            actions: listed
                .iter()
                .filter_map(|key| actions.iter().find(|(k, _, _)| k == key))
                .filter_map(|(_, n, e)| Some((n.clone()?, e.clone().filter(|e| !e.is_empty())?)))
                .collect(),
        }),
        _ => None,
    }
}

/// Whether a program is installed: a path that exists, or a name on PATH.
fn on_path(program: &str) -> bool {
    if program.contains('/') {
        return std::path::Path::new(program).exists();
    }
    std::env::var_os("PATH").is_some_and(|paths| std::env::split_paths(&paths).any(|dir| dir.join(program).is_file()))
}

fn scan_linux_apps() -> Vec<AppEntry> {
    // Read the spec-defined locations *in addition to* the usual defaults,
    // not instead of them. XDG_DATA_DIRS varies between desktop sessions and
    // is sometimes narrower than reality, so relying on it alone can find
    // fewer applications than a plain hardcoded list would.
    let mut dirs: Vec<std::path::PathBuf> = Vec::new();

    if let Ok(data_dirs) = std::env::var("XDG_DATA_DIRS") {
        for d in data_dirs.split(':').filter(|d| !d.is_empty()) {
            dirs.push(std::path::PathBuf::from(d).join("applications"));
        }
    }
    if let Ok(data_home) = std::env::var("XDG_DATA_HOME") {
        dirs.push(std::path::PathBuf::from(data_home).join("applications"));
    }

    for fallback in [
        "/usr/share/applications",
        "/usr/local/share/applications",
        "/var/lib/flatpak/exports/share/applications",
        "/snap/bin",
    ] {
        dirs.push(std::path::PathBuf::from(fallback));
    }
    if let Ok(home) = std::env::var("HOME") {
        let home = std::path::PathBuf::from(&home);
        dirs.push(home.join(".local/share/applications"));
        dirs.push(home.join(".local/share/flatpak/exports/share/applications"));
        dirs.push(home.join(".nix-profile/share/applications"));
    }

    dirs.sort();
    dirs.dedup();

    let mut apps = Vec::new();
    // Dedupe by .desktop filename: the same app often appears in several
    // directories, and a user override should shadow the system copy.
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();

    for dir in &dirs {
        let entries = match std::fs::read_dir(dir) {
            Ok(e) => e,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("desktop") {
                continue;
            }
            let stem = match path.file_stem().and_then(|s| s.to_str()) {
                Some(s) => s.to_string(),
                None => continue,
            };
            let stem_id = stem.clone();
            if !seen.insert(stem) {
                continue;
            }
            if let Ok(content) = std::fs::read_to_string(&path) {
                if let Some(app) = parse_desktop_file(&content, &stem_id, on_path) {
                    apps.push(app);
                }
            }
        }
    }
    info!(
        "LinuxProvider: discovered {} applications across {} directories",
        apps.len(),
        dirs.len()
    );
    apps
}

/// "TerminalEmulator" → ["terminal", "emulator"]. Toolkit and desktop
/// names say nothing about what an app is for, so they're left out.
fn category_words(category: &str) -> Vec<String> {
    if matches!(category, "" | "GTK" | "Qt" | "KDE" | "GNOME" | "XFCE" | "X-XFCE" | "LXQt" | "Application") {
        return Vec::new();
    }
    let mut words = Vec::new();
    let mut current = String::new();
    for c in category.chars() {
        if c.is_uppercase() && !current.is_empty() {
            words.push(std::mem::take(&mut current));
        }
        if c.is_alphanumeric() {
            current.extend(c.to_lowercase());
        }
    }
    if !current.is_empty() {
        words.push(current);
    }
    words
}

/// Run a command; true when it ran and succeeded.
fn run_ok(program: &str, args: &[&str]) -> bool {
    Command::new(program).args(args).status().is_ok_and(|s| s.success())
}

/// An mmsg command that worked. mmsg exits 0 even when it fails
/// ({"error":"no client found"}), so its answer decides.
fn mango_ok(args: &[&str]) -> bool {
    Command::new("mmsg").args(args).output().is_ok_and(|out| out.status.success() && mango_succeeded(&out.stdout))
}

fn mango_succeeded(answer: &[u8]) -> bool {
    serde_json::from_slice::<Value>(answer).is_ok_and(|v| v["success"] == true)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// mmsg says whether it worked in its answer, not its exit code.
    /// A desktop entry says which app it is (its id and window class), what
    /// it can do (its own actions), and whether it's still installed.
    #[test]
    fn desktop_entries_name_their_app_its_actions_and_windows() {
        let entry = "[Desktop Entry]\nType=Application\nName=Surfy\nExec=surfy %u\nTryExec=surfy\nStartupWMClass=SurfyMain\nKeywords=Internet;WWW;\nActions=new-window;private;\n\n[Desktop Action private]\nName=New Private Window\nName[de]=Neues privates Fenster\nExec=surfy --private %u\n\n[Desktop Action new-window]\nName=New Window\nExec=surfy --new-window\n\n[X-Other]\nName=Not an action\n";
        let app = parse_desktop_file(entry, "org.example.Surfy", |p| p == "surfy").unwrap();
        assert_eq!((app.id.as_str(), app.window_class.as_str()), ("org.example.Surfy", "SurfyMain"));
        assert_eq!(
            app.actions,
            [("New Window".to_string(), "surfy --new-window".to_string()), ("New Private Window".to_string(), "surfy --private".to_string())],
            "listed order, field codes gone, other sections left out"
        );
        assert!(app.kinds.contains(&"internet".to_string()), "keywords say what kind of app");
        // Its program gone: an entry left behind isn't an app any more.
        assert!(parse_desktop_file(entry, "org.example.Surfy", |_| false).is_none());
    }

    #[test]
    fn a_mango_failure_is_read_from_its_answer() {
        assert!(mango_succeeded(br#"{"success":true}"#));
        assert!(!mango_succeeded(br#"{"error":"no client found"}"#));
        assert!(!mango_succeeded(b""));
    }

    /// mango's list as it comes: an object holding the clients.
    #[test]
    fn mango_clients_in_an_object_are_read() {
        let json = r#"{"clients":[{"id":8,"pid":40,"title":"A page","appid":"alpha-browser","monitor":"eDP-1","tags":[1],"is_focused":false}]}"#;
        let list = LinuxWindowTracker::parse_mango_clients(json).unwrap();
        assert_eq!((list[0].app_name.as_str(), list[0].workspace_id, list[0].id), ("alpha-browser", Some(1), Some(8)));
    }

    /// mango's client list: workspace from the first tag, focus, ids.
    #[test]
    fn mango_clients_are_read() {
        let json = r#"[{"id":36,"pid":84,"title":"~","appid":"kitty","monitor":"eDP-1","tags":[3],"is_focused":true},
                       {"id":40,"pid":90,"title":"New Tab","appid":"firefox","tags":[1],"is_focused":false}]"#;
        let list = LinuxWindowTracker::parse_mango_clients(json).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!((list[0].app_name.as_str(), list[0].workspace_id, list[0].is_focused, list[0].id), ("kitty", Some(3), true, Some(36)));
        assert_eq!((list[1].app_name.as_str(), list[1].workspace_id, list[1].id), ("firefox", Some(1), Some(40)));
    }

    #[test]
    fn launcher_categories_become_words() {
        assert_eq!(category_words("TerminalEmulator"), vec!["terminal", "emulator"]);
        assert_eq!(category_words("WebBrowser"), vec!["web", "browser"]);
        assert!(category_words("GTK").is_empty());
        let entry = "[Desktop Entry]\nType=Application\nName=termy\nGenericName=Terminal emulator\nExec=termy\nCategories=System;TerminalEmulator;\n";
        let app = parse_desktop_file(entry, "termy", |_| true).unwrap();
        assert!(app.kinds.contains(&"terminal".to_string()));
    }

    #[test]
    fn workspaces_are_numbered_as_the_user_sees_them() {
        let windows = r#"[{"app_id":"a","title":"x","pid":1,"workspace_id":7,"is_focused":true},
                          {"app_id":"b","title":"y","pid":2,"workspace_id":9,"is_focused":false}]"#;
        let workspaces = r#"[{"id":7,"idx":1},{"id":9,"idx":2}]"#;
        let list = LinuxWindowTracker::parse_niri_all_windows(windows, Some(workspaces)).unwrap();
        assert_eq!(list[0].workspace_id, Some(1));
        assert_eq!(list[1].workspace_id, Some(2));
        // Without the workspace list, the id is still better than nothing.
        let list = LinuxWindowTracker::parse_niri_all_windows(windows, None).unwrap();
        assert_eq!(list[1].workspace_id, Some(9));
    }

    #[test]
    fn apps_that_handle_web_links_are_marked() {
        let browser = "[Desktop Entry]\nType=Application\nName=Some Browser\nExec=sb %u\nMimeType=text/html;x-scheme-handler/https;\n";
        let viewer = "[Desktop Entry]\nType=Application\nName=Viewer\nExec=viewer %f\nMimeType=image/png;\n";
        assert!(parse_desktop_file(browser, "b", |_| true).unwrap().opens_links);
        assert!(!parse_desktop_file(viewer, "v", |_| true).unwrap().opens_links);
    }
}