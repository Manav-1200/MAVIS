// mavis_core/src/system/dbus.rs
// System controls: notifications, media (MPRIS), volume, brightness,
// Bluetooth, Wi-Fi, and the session (lock, log out, suspend, power off).
// Each control tries the usual tools in turn; none is required.

use crate::event_bus::EventBus;
use crate::models::event::{Event, EventType};
use anyhow::Result;
use log::{info, warn};
use std::sync::Arc;
use tokio::process::Command;

pub struct DbusIntegration {
    bus: Arc<EventBus>,
}

impl DbusIntegration {
    pub fn new(bus: Arc<EventBus>) -> Self {
        Self { bus }
    }

    pub async fn run(&mut self) {
        let mut rx = self.bus.subscribe();
        info!("DBusIntegration: listening for events");
        loop {
            match rx.recv().await {
                Ok(event) => {
                    if let Err(e) = self.handle_event(event).await {
                        warn!("DBusIntegration error: {}", e);
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                    warn!("DBusIntegration lagged by {} events", n);
                }
            }
        }
        info!("DBusIntegration: shutting down");
    }

    async fn handle_event(&self, event: Event) -> Result<()> {
        // The executor runs its own actions and marks them done, so it can
        // say when one fails; this handles the rest (e.g. notifications).
        if event.event_type == EventType::SystemAction && event.payload.get("done").is_none() {
            if let Err(e) = run_system_op(&event.payload).await {
                warn!("DBusIntegration: system action failed: {}", e);
            }
        }
        Ok(())
    }
}

/// Carry out one system action. The error says what went wrong in words
/// fit to be spoken ("brightnessctl isn't installed").
pub async fn run_system_op(payload: &serde_json::Value) -> Result<String> {
    let op = payload.get("op").and_then(|v| v.as_str()).unwrap_or("unknown");
    let level = payload.get("value").and_then(|v| v.as_u64()).map(|v| v.min(150));
    let session = std::env::var("XDG_SESSION_ID").unwrap_or_else(|_| "self".into());

    match op {
        "notify" => {
            let title = payload.get("title").and_then(|v| v.as_str()).unwrap_or("MAVIS");
            let message = payload.get("message").and_then(|v| v.as_str()).unwrap_or("");
            send_notification(title, message).await
        }
        "media_play_pause" => media_control("play-pause").await,
        "media_pause" => media_control("pause").await,
        "media_play" => media_control("play").await,
        "media_next" => media_control("next").await,
        "media_previous" => media_control("previous").await,
        "media_seek" => {
            let seconds = payload.get("seconds").and_then(|v| v.as_i64()).ok_or_else(|| anyhow::anyhow!("no time to move by given"))?;
            media_seek(seconds).await
        }
        // Never past 100%, however often it is turned up.
        "volume_up" => first_of(&[&["wpctl", "set-volume", "-l", "1.0", "@DEFAULT_AUDIO_SINK@", "5%+"], &["pactl", "set-sink-volume", "@DEFAULT_SINK@", "+5%"]]).await,
        "volume_down" => first_of(&[&["pactl", "set-sink-volume", "@DEFAULT_SINK@", "-5%"], &["wpctl", "set-volume", "@DEFAULT_AUDIO_SINK@", "5%-"]]).await,
        "volume_mute" => first_of(&[&["pactl", "set-sink-mute", "@DEFAULT_SINK@", "toggle"], &["wpctl", "set-mute", "@DEFAULT_AUDIO_SINK@", "toggle"]]).await,
        "volume_set" => {
            let pct = format!("{}%", level.ok_or_else(|| anyhow::anyhow!("no volume level given"))?.min(100));
            first_of(&[&["pactl", "set-sink-volume", "@DEFAULT_SINK@", &pct], &["wpctl", "set-volume", "@DEFAULT_AUDIO_SINK@", &pct]]).await
        }
        "brightness_up" => brightness(&["+10%"], Step::Up).await,
        "brightness_down" => brightness(&["10%-"], Step::Down).await,
        "brightness_set" => {
            let pct = level.ok_or_else(|| anyhow::anyhow!("no brightness level given"))?.clamp(5, 100);
            brightness(&[&format!("{}%", pct)], Step::To(pct)).await
        }
        "bluetooth_on" => first_of(&[&["bluetoothctl", "power", "on"], &["rfkill", "unblock", "bluetooth"]]).await,
        "bluetooth_off" => first_of(&[&["bluetoothctl", "power", "off"], &["rfkill", "block", "bluetooth"]]).await,
        "bluetooth_connect" | "bluetooth_disconnect" => {
            let address = payload.get("address").and_then(|v| v.as_str()).ok_or_else(|| anyhow::anyhow!("no device given"))?;
            let connect = op == "bluetooth_connect";
            if connect {
                let _ = first_of(&[&["bluetoothctl", "power", "on"]]).await;
            }
            bluetooth_link(if connect { "connect" } else { "disconnect" }, address).await
        }
        "bluetooth_forget" => {
            let address = payload.get("address").and_then(|v| v.as_str()).ok_or_else(|| anyhow::anyhow!("no device given"))?;
            bluetooth_link("remove", address).await
        }
        "wifi_on" => first_of(&[&["nmcli", "radio", "wifi", "on"], &["rfkill", "unblock", "wifi"]]).await,
        "wifi_off" => first_of(&[&["nmcli", "radio", "wifi", "off"], &["rfkill", "block", "wifi"]]).await,
        "lock" => first_of(&[&["loginctl", "lock-session"]]).await,
        "logout" => first_of(&[&["loginctl", "terminate-session", &session]]).await,
        "suspend" => first_of(&[&["systemctl", "suspend"]]).await,
        "poweroff" => first_of(&[&["systemctl", "poweroff"]]).await,
        "reboot" => first_of(&[&["systemctl", "reboot"]]).await,
        other => {
            warn!("DBusIntegration: unknown system op '{}'", other);
            Err(anyhow::anyhow!("I don't know how to do {} yet", other.replace('_', " ")))
        }
    }
}

enum Step {
    Up,
    Down,
    To(u64),
}

/// brightnessctl if it's there; otherwise systemd-logind, which lets the
/// logged-in user set the screen's brightness with nothing else installed.
async fn brightness(args: &[&str], step: Step) -> Result<String> {
    // Never quite off, here too: a black screen can't be turned back up by
    // eye. brightnessctl keeps to its minimum only when stepping.
    let least = backlight().map(|(_, _, max)| format!("--min-value={}", (max / 20).max(1)));
    let mut command = vec!["brightnessctl"];
    command.extend(least.as_deref());
    command.push("set");
    command.extend_from_slice(args);
    match first_of(&[&command]).await {
        Err(e) if e.to_string().ends_with("isn't installed") => {
            let Some((device, now, max)) = backlight() else { return Err(e) };
            let tenth = (max / 10).max(1);
            let target = match step {
                Step::Up => (now + tenth).min(max),
                // Never quite off: a black screen can't be turned back up by eye.
                Step::Down => now.saturating_sub(tenth).max(max / 20),
                Step::To(pct) => (max * pct / 100).max(max / 20),
            };
            let value = target.to_string();
            first_of(&[&[
                "busctl", "call", "org.freedesktop.login1", "/org/freedesktop/login1/session/auto",
                "org.freedesktop.login1.Session", "SetBrightness", "ssu", "backlight", &device, &value,
            ]])
            .await
        }
        other => other,
    }
}

/// The first backlight: its name, brightness and maximum.
pub(crate) fn backlight() -> Option<(String, u64, u64)> {
    let entry = std::fs::read_dir("/sys/class/backlight").ok()?.flatten().next()?;
    let read = |f: &str| std::fs::read_to_string(entry.path().join(f)).ok()?.trim().parse::<u64>().ok();
    Some((entry.file_name().to_string_lossy().to_string(), read("brightness")?, read("max_brightness")?))
}

// ---------------------------------------------------------------------
// Media players, over D-Bus (MPRIS) with busctl, which comes with systemd.
// ---------------------------------------------------------------------

const MPRIS_PREFIX: &str = "org.mpris.MediaPlayer2.";
const MPRIS_PATH: &str = "/org/mpris/MediaPlayer2";
const MPRIS_PLAYER: &str = "org.mpris.MediaPlayer2.Player";

async fn busctl(args: &[&str]) -> Result<std::process::Output> {
    let run = Command::new("busctl").arg("--user").args(args).output();
    match tokio::time::timeout(std::time::Duration::from_secs(2), run).await {
        Ok(Ok(out)) => Ok(out),
        Ok(Err(_)) => Err(anyhow::anyhow!("busctl isn't installed, so media players can't be reached")),
        Err(_) => Err(anyhow::anyhow!("the media players didn't answer in time")),
    }
}

/// Every media player on the session bus, by its bus name.
pub async fn media_players() -> Result<Vec<String>> {
    let out = busctl(&["list", "--no-legend", "--no-pager"]).await?;
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.split_whitespace().next())
        .filter(|n| n.starts_with(MPRIS_PREFIX))
        .map(String::from)
        .collect())
}

/// "Playing", "Paused" or "Stopped".
pub async fn player_status(player: &str) -> Option<String> {
    let out = busctl(&["get-property", player, MPRIS_PATH, MPRIS_PLAYER, "PlaybackStatus"]).await.ok()?;
    // `s "Playing"`
    let text = String::from_utf8_lossy(&out.stdout);
    text.split('"').nth(1).map(String::from)
}

/// What's playing (or paused), for the facts: "playing \"Song\" by Band in
/// firefox". A player playing comes before one paused.
pub async fn now_playing() -> Option<String> {
    let mut found: Option<(bool, String)> = None;
    for player in media_players().await.ok()? {
        let status = player_status(&player).await;
        let playing = match status.as_deref() {
            Some("Playing") => true,
            Some("Paused") => false,
            _ => continue,
        };
        if found.as_ref().is_some_and(|(p, _)| *p || !playing) {
            continue;
        }
        let out = busctl(&["--json=short", "get-property", &player, MPRIS_PATH, MPRIS_PLAYER, "Metadata"]).await.ok()?;
        let Some(track) = describe_track(&String::from_utf8_lossy(&out.stdout)) else { continue };
        let how = if playing { "playing" } else { "paused on" };
        // How far in, where the player says: "12:03 of 24:00".
        let position = busctl(&["get-property", &player, MPRIS_PATH, MPRIS_PLAYER, "Position"])
            .await
            .ok()
            .and_then(|o| String::from_utf8_lossy(&o.stdout).split_whitespace().nth(1).and_then(|n| n.parse::<i64>().ok()));
        let at = match (position, track_length(&String::from_utf8_lossy(&out.stdout))) {
            (Some(at), Some(length)) if length > 0 => format!(", {} of {}", clock(at), clock(length)),
            (Some(at), _) if at > 0 => format!(", {} in", clock(at)),
            _ => String::new(),
        };
        found = Some((playing, format!("{} {} in {}{}", how, track, player_name(&player), at)));
    }
    found.map(|(_, line)| line)
}

/// MPRIS metadata as busctl prints it in JSON: "\"Song\" by Band", and
/// the site it's on when the player gives its address ("on x.test").
fn describe_track(json: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    let data = &value["data"];
    let title = data["xesam:title"]["data"].as_str().map(str::trim).filter(|t| !t.is_empty())?;
    let artists: Vec<&str> = data["xesam:artist"]["data"].as_array().map(|a| a.iter().filter_map(|v| v.as_str()).filter(|a| !a.trim().is_empty()).collect()).unwrap_or_default();
    let site = data["xesam:url"]["data"]
        .as_str()
        .filter(|u| u.starts_with("http"))
        .and_then(|u| u.split("://").nth(1))
        .and_then(|rest| rest.split('/').next())
        .map(|host| host.trim_start_matches("www.").to_string());
    let mut line = match artists.as_slice() {
        [] => format!("\"{}\"", title),
        names => format!("\"{}\" by {}", title, names.join(", ")),
    };
    if let Some(site) = site {
        line = format!("{} on {}", line, site);
    }
    Some(line)
}

/// The track's length in microseconds, from the same metadata.
fn track_length(json: &str) -> Option<i64> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    let length = &value["data"]["mpris:length"]["data"];
    length.as_i64().or_else(|| length.as_u64().map(|n| n as i64))
}

/// Microseconds as a clock: "4:05", "1:02:03".
fn clock(micros: i64) -> String {
    let total = (micros.max(0) / 1_000_000) as u64;
    let (h, m, s) = (total / 3600, total / 60 % 60, total % 60);
    if h > 0 {
        format!("{}:{:02}:{:02}", h, m, s)
    } else {
        format!("{}:{:02}", m, s)
    }
}

/// Move what's playing forward (or back, negative) by some seconds.
async fn media_seek(seconds: i64) -> Result<String> {
    let player = active_player().await?;
    let micros = (seconds.clamp(-86_400, 86_400) * 1_000_000).to_string();
    // "--" first: a negative number is otherwise read as an option.
    let out = busctl(&["call", "--", &player, MPRIS_PATH, MPRIS_PLAYER, "Seek", "x", &micros]).await?;
    if out.status.success() {
        Ok(format!("moved {} {} seconds in {}", if seconds < 0 { "back" } else { "forward" }, seconds.abs(), player_name(&player)))
    } else {
        Err(anyhow::anyhow!("{} can't skip within what's playing", player_name(&player)))
    }
}

/// The player that's playing, or the first one open.
async fn active_player() -> Result<String> {
    let players = media_players().await?;
    for player in &players {
        if player_status(player).await.as_deref() == Some("Playing") {
            return Ok(player.clone());
        }
    }
    players.into_iter().next().ok_or_else(|| anyhow::anyhow!("no media player is open"))
}

/// Ask a player to Pause, Play, PlayPause, Next or Previous.
pub async fn player_call(player: &str, method: &str) -> bool {
    busctl(&["call", player, MPRIS_PATH, MPRIS_PLAYER, method]).await.is_ok_and(|o| o.status.success())
}

/// A player's name as people say it: "org.mpris.MediaPlayer2.vlc.instance42" → "vlc".
fn player_name(player: &str) -> &str {
    let name = player.trim_start_matches(MPRIS_PREFIX);
    name.split('.').next().unwrap_or(name)
}

/// Run the first of these commands that's installed. A missing tool moves
/// on to the next; one that runs and fails is the answer.
async fn first_of(commands: &[&[&str]]) -> Result<String> {
    for command in commands {
        let (program, args) = command.split_first().expect("a command");
        let run = Command::new(program).args(args).kill_on_drop(true).output();
        let Ok(ran) = tokio::time::timeout(std::time::Duration::from_secs(10), run).await else {
            return Err(anyhow::anyhow!("{} didn't answer", program));
        };
        match ran {
            Ok(out) if out.status.success() => return Ok(format!("{} {}", program, args.join(" "))),
            Ok(out) => {
                let stderr = String::from_utf8_lossy(&out.stderr);
                let reason = stderr.lines().next().unwrap_or("").trim();
                return Err(anyhow::anyhow!("{} failed{}", program, if reason.is_empty() { String::new() } else { format!(": {}", reason) }));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(anyhow::anyhow!("{} couldn't start: {}", program, e)),
        }
    }
    let names: Vec<&str> = commands.iter().map(|c| c[0]).collect();
    Err(anyhow::anyhow!("{} isn't installed", names.join(" or ")))
}

/// Connecting can take several seconds; a device that's off or out of
/// range fails within this.
const LINK_FOR: std::time::Duration = std::time::Duration::from_secs(20);

/// bluetoothctl connect/disconnect, which some versions end with 0 even
/// when it failed, so its words are read too.
async fn bluetooth_link(verb: &str, address: &str) -> Result<String> {
    let mut command = Command::new("bluetoothctl");
    command.args([verb, address]).kill_on_drop(true);
    let out = match tokio::time::timeout(LINK_FOR, command.output()).await {
        Err(_) => return Err(anyhow::anyhow!("the device didn't answer; it may be off or out of range")),
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => return Err(anyhow::anyhow!("bluetoothctl isn't installed")),
        Ok(Err(e)) => return Err(anyhow::anyhow!("bluetoothctl couldn't start: {}", e)),
        Ok(Ok(out)) => out,
    };
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    match said.lines().find(|l| l.contains("Failed") || l.contains("not available")) {
        Some(reason) => Err(anyhow::anyhow!("{}", why_not(reason))),
        None if out.status.success() => Ok(format!("bluetoothctl {} {}", verb, address)),
        None => Err(anyhow::anyhow!("bluetoothctl {} failed", verb)),
    }
}

/// bluez's reason in words: "br-connection-page-timeout" told the user
/// nothing, and the model made up a reason when asked why.
fn why_not(line: &str) -> String {
    let reasons = [
        ("page-timeout", "the device didn't answer; it may be off, out of range, or connected to something else"),
        ("profile-unavailable", "the device didn't offer anything this computer can use; it may be connected to something else"),
        ("NotReady", "Bluetooth isn't ready; it may be off"),
        ("not available", "Bluetooth no longer knows that device; it may need pairing again"),
        ("InProgress", "it's already in the middle of connecting"),
        ("AuthenticationFailed", "the device refused; it may need pairing again"),
    ];
    reasons
        .iter()
        .find(|(code, _)| line.contains(code))
        .map(|(_, words)| words.to_string())
        .unwrap_or_else(|| format!("Bluetooth said: {}", line.trim()))
}

async fn send_notification(title: &str, body: &str) -> Result<String> {
    first_of(&[&["notify-send", title, body]]).await
}

/// Play, pause, skip: sent to the player that's playing, or the first one.
async fn media_control(action: &str) -> Result<String> {
    let method = match action {
        "play-pause" => "PlayPause",
        "next" => "Next",
        "previous" => "Previous",
        "pause" => "Pause",
        "play" => "Play",
        other => return Err(anyhow::anyhow!("no media action called {}", other)),
    };
    let player = active_player().await?;
    let player = &player;
    if player_call(player, method).await {
        Ok(format!("{} sent to {}", method, player_name(player)))
    } else {
        Err(anyhow::anyhow!("{} didn't accept {}", player_name(player), method))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_track_is_named_with_its_artist() {
        let json = r#"{"type":"a{sv}","data":{"xesam:title":{"type":"s","data":"Song One"},"xesam:artist":{"type":"as","data":["Band X"]}}}"#;
        assert_eq!(describe_track(json).unwrap(), "\"Song One\" by Band X");
        assert!(describe_track(r#"{"type":"a{sv}","data":{}}"#).is_none());
    }

    /// What's playing says its site when the player gives the address, and
    /// how far in it is, in a clock people read.
    #[test]
    fn whats_playing_says_its_site_and_length() {
        let json = r#"{"type":"a{sv}","data":{"xesam:title":{"type":"s","data":"Episode 3"},"xesam:artist":{"type":"as","data":[""]},"xesam:url":{"type":"s","data":"https://www.x.test/watch?v=alpha"},"mpris:length":{"type":"x","data":1445000000}}}"#;
        assert_eq!(describe_track(json).unwrap(), "\"Episode 3\" on x.test", "an empty artist isn't one");
        assert_eq!(track_length(json), Some(1_445_000_000));
        assert_eq!((clock(1_445_000_000), clock(3_723_000_000), clock(5_000_000)), ("24:05".into(), "1:02:03".into(), "0:05".into()));
    }

    #[test]
    fn bluetooth_failures_are_said_in_words() {
        assert!(why_not("Failed to connect: org.bluez.Error.Failed br-connection-page-timeout").contains("didn't answer"));
        assert_eq!(why_not("Failed to connect: something new"), "Bluetooth said: Failed to connect: something new");
    }

    #[test]
    fn a_player_is_named_as_people_say_it() {
        assert_eq!(player_name("org.mpris.MediaPlayer2.tunes.instance42"), "tunes");
    }
}