// mavis_core/src/context_snapshot.rs
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowInfo {
    pub app_name: String,
    pub window_title: String,
    pub pid: Option<u32>,
    /// Compositor workspace this window sits on (niri workspace_id).
    #[serde(default)]
    pub workspace_id: Option<u64>,
    #[serde(default)]
    pub is_focused: bool,
    /// The compositor's id for this window, where it reports one — what
    /// "close <app>" acts on.
    #[serde(default)]
    pub id: Option<u64>,
}

/// Project the user appears to be working in, resolved from the focused
/// window's process tree: walk children for a cwd outside $HOME, then walk
/// up from there to the nearest .git directory.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectInfo {
    pub name: String,
    pub path: String,
    pub git_branch: Option<String>,
}

/// An installed application, discovered from whatever the platform uses
/// to register apps: .desktop files on Linux, Start Menu shortcuts on
/// Windows, .app bundles on macOS.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AppEntry {
    pub name: String,
    /// Command line to launch it, binary first then any fixed args.
    pub exec: String,
    /// It registers itself for web links, so "play X in <it>" can hand it
    /// the URL. Read from the app's own registration, never from its name.
    #[serde(default)]
    pub opens_links: bool,
    /// Everything it registers for (MimeType): "audio/mpeg",
    /// "x-scheme-handler/<its own link type>". What "play X in <it>" can do.
    #[serde(default)]
    pub opens: Vec<String>,
    /// What kind of app it is, as words: GenericName and Categories
    /// ("terminal", "emulator", "web", "browser"). "The terminal" finds it.
    #[serde(default)]
    pub kinds: Vec<String>,
    /// Its desktop file's id ("org.example.Filey"). A Wayland window's app
    /// id is this, so it says which app a window belongs to.
    #[serde(default)]
    pub id: String,
    /// StartupWMClass: the class it gives its windows when that isn't its id.
    #[serde(default)]
    pub window_class: String,
    /// Its own actions from the desktop file ("New Private Window"), each
    /// with the command that does it.
    #[serde(default)]
    pub actions: Vec<(String, String)>,
}

/// Next upcoming calendar event, read from Evolution's local .ics.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalendarEvent {
    pub summary: String,
    pub start: String,
    pub minutes_until: i64,
    pub all_day: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrowserTab {
    pub url: String,
    pub title: String,
    pub domain: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextSnapshot {
    pub active_window: Option<WindowInfo>,
    #[serde(default)]
    pub open_windows: Vec<WindowInfo>,
    #[serde(default)]
    pub active_workspace: Option<u64>,
    #[serde(default)]
    pub project: Option<ProjectInfo>,
    #[serde(default)]
    pub next_event: Option<CalendarEvent>,
    pub captured_at: u64,
}

impl ContextSnapshot {
    pub fn is_empty(&self) -> bool {
        self.active_window.is_none() && self.open_windows.is_empty()
    }
}