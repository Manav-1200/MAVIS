// mavis_core/src/system/state.rs
// What the computer's battery, sound, screen, Wi-Fi and Bluetooth are at,
// read when the model is asked something, so questions about them are
// answered from the facts instead of a command.

use std::time::Duration;

use tokio::process::Command;

/// Each reading gets this long; a tool that hangs (bluetoothctl with no
/// daemon) is left out rather than slowing the reply.
const READ_FOR: Duration = Duration::from_millis(500);

#[derive(Debug, Default, Clone, PartialEq)]
pub struct State {
    /// Percent, and "charging", "discharging", "full" or "not charging".
    pub battery: Option<(u8, String)>,
    /// Minutes until empty while discharging, or until full while
    /// charging, at the power drawn right now.
    pub battery_minutes: Option<u32>,
    /// Percent, and whether muted.
    pub volume: Option<(u8, bool)>,
    pub brightness: Option<u8>,
    /// Radio on, and connected.
    pub wifi: Option<(bool, bool)>,
    /// The Wi-Fi network connected to, by its connection's name.
    pub wifi_name: Option<String>,
    /// Powered, and the names of connected devices.
    pub bluetooth: Option<(bool, Vec<String>)>,
    /// Names of paired devices, which can be connected by name.
    pub paired: Vec<String>,
    /// What's playing: "playing \"Song\" by Band in firefox".
    pub media: Option<String>,
}

/// Everything at once; each part is missing if it couldn't be read.
pub async fn read() -> State {
    let media = async { tokio::time::timeout(READ_FOR, super::dbus::now_playing()).await.ok().flatten() };
    let (volume, wifi, wifi_name, bluetooth, paired, media) =
        tokio::join!(volume(), wifi(), wifi_name(), bluetooth(), paired_devices(), media);
    let paired = paired.into_iter().map(|(_, name)| name).collect();
    State {
        battery: battery(),
        battery_minutes: battery_minutes(),
        volume,
        brightness: brightness(),
        wifi,
        wifi_name,
        bluetooth,
        paired,
        media,
    }
}

/// One fact line for the model, or None when nothing could be read.
pub fn describe(state: &State) -> Option<String> {
    let on = |b: bool| if b { "on" } else { "off" };
    let mut parts = Vec::new();
    if let Some((pct, status)) = &state.battery {
        // Time left is given only when measured: asked how long it would
        // last, the model made up "a few more hours".
        let time = match (state.battery_minutes, status.as_str()) {
            (Some(m), "discharging") => format!(", about {} left at the current use", hours(m)),
            (Some(m), "charging") => format!(", about {} until full", hours(m)),
            _ => String::new(),
        };
        parts.push(format!("Battery: {}%, {}{}.", pct, status, time));
    }
    if let Some((pct, muted)) = state.volume {
        parts.push(format!("Speaker volume: {}%, {}.", pct, if muted { "muted" } else { "not muted" }));
    }
    if let Some(pct) = state.brightness {
        parts.push(format!("Screen brightness: {}%.", pct));
    }
    if let Some((radio, connected)) = state.wifi {
        let link = match (radio, connected, &state.wifi_name) {
            (false, _, _) => String::new(),
            (true, true, Some(name)) => format!(", connected to the network \"{}\"", name),
            (true, true, None) => ", connected".to_string(),
            (true, false, _) => ", not connected".to_string(),
        };
        parts.push(format!("Wi-Fi: {}{}.", on(radio), link));
    }
    if let Some((powered, devices)) = &state.bluetooth {
        let link = match (powered, devices.is_empty()) {
            (false, _) => String::new(),
            (true, true) => ", nothing connected".to_string(),
            (true, false) => format!(", connected to {}", devices.join(", ")),
        };
        // Paired but not connected, said apart: the small model took the
        // whole paired list for the connected one.
        let others: Vec<&str> = state.paired.iter().filter(|p| !devices.contains(p)).map(String::as_str).collect();
        let paired = if others.is_empty() { String::new() } else { format!("; also paired, not connected: {}", others.join(", ")) };
        parts.push(format!("Bluetooth: {}{}{}.", on(*powered), link, paired));
    }
    if let Some(media) = &state.media {
        parts.push(format!("Media: {}.", media));
    }
    (!parts.is_empty()).then(|| parts.join(" "))
}

/// Why an action would change nothing, if it wouldn't: setting what
/// already is. Asked "is Bluetooth on?", the model sometimes calls
/// bluetooth_on; this answers that too.
pub fn already(op: &str, value: Option<u64>, state: &State) -> Option<String> {
    let same = |now: u8| value.is_some_and(|v| v == now as u64);
    let fact = match op {
        "bluetooth_on" if state.bluetooth.as_ref().is_some_and(|b| b.0) => "Bluetooth is already on".to_string(),
        "bluetooth_off" if state.bluetooth.as_ref().is_some_and(|b| !b.0) => "Bluetooth is already off".to_string(),
        "wifi_on" if state.wifi.is_some_and(|w| w.0) => "Wi-Fi is already on".to_string(),
        "wifi_off" if state.wifi.is_some_and(|w| !w.0) => "Wi-Fi is already off".to_string(),
        "volume_set" if state.volume.is_some_and(|v| same(v.0)) => format!("the volume is already at {}%", value?),
        "brightness_set" if state.brightness.is_some_and(same) => format!("the brightness is already at {}%", value?),
        _ => return None,
    };
    Some(format!("Nothing was done: {}.", fact))
}

async fn output(program: &str, args: &[&str]) -> Option<String> {
    let mut command = Command::new(program);
    command.args(args).kill_on_drop(true);
    let out = tokio::time::timeout(READ_FOR, command.output()).await.ok()?.ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).to_string())
}

fn battery() -> Option<(u8, String)> {
    for entry in std::fs::read_dir("/sys/class/power_supply").ok()?.flatten() {
        let read = |f: &str| std::fs::read_to_string(entry.path().join(f)).ok().map(|s| s.trim().to_string());
        if read("type").as_deref() != Some("Battery") {
            continue;
        }
        let pct = read("capacity")?.parse().ok()?;
        return Some((pct, read("status").unwrap_or_default().to_lowercase()));
    }
    None
}

/// Minutes left (to empty, or to full while charging), from the energy or
/// charge now and the rate it's going at.
fn battery_minutes() -> Option<u32> {
    for entry in std::fs::read_dir("/sys/class/power_supply").ok()?.flatten() {
        let read = |f: &str| std::fs::read_to_string(entry.path().join(f)).ok().and_then(|s| s.trim().parse::<f64>().ok());
        let kind = std::fs::read_to_string(entry.path().join("type")).unwrap_or_default();
        if kind.trim() != "Battery" {
            continue;
        }
        let status = std::fs::read_to_string(entry.path().join("status")).unwrap_or_default().trim().to_lowercase();
        let (now, full, rate) = match (read("energy_now"), read("energy_full"), read("power_now")) {
            (Some(n), Some(f), Some(r)) => (n, f, r),
            _ => (read("charge_now")?, read("charge_full")?, read("current_now")?),
        };
        return minutes_left(&status, now, full, rate);
    }
    None
}

fn minutes_left(status: &str, now: f64, full: f64, rate: f64) -> Option<u32> {
    if rate <= 0.0 {
        return None;
    }
    let hours = match status {
        "discharging" => now / rate,
        "charging" => (full - now).max(0.0) / rate,
        _ => return None,
    };
    // Past two days the reading is noise, not a forecast.
    (hours < 48.0).then(|| (hours * 60.0).round() as u32)
}

/// "2 hours 10 minutes", "45 minutes".
fn hours(minutes: u32) -> String {
    let (h, m) = (minutes / 60, minutes % 60);
    let plural = |n: u32, word: &str| format!("{} {}{}", n, word, if n == 1 { "" } else { "s" });
    match (h, m) {
        (0, m) => plural(m, "minute"),
        (h, 0) => plural(h, "hour"),
        (h, m) => format!("{} {}", plural(h, "hour"), plural(m, "minute")),
    }
}

fn brightness() -> Option<u8> {
    let (_, now, max) = super::dbus::backlight()?;
    (max > 0).then(|| ((now * 100 + max / 2) / max) as u8)
}

async fn volume() -> Option<(u8, bool)> {
    if let Some(out) = output("wpctl", &["get-volume", "@DEFAULT_AUDIO_SINK@"]).await {
        return parse_wpctl(&out);
    }
    let level = output("pactl", &["get-sink-volume", "@DEFAULT_SINK@"]).await?;
    let mute = output("pactl", &["get-sink-mute", "@DEFAULT_SINK@"]).await.unwrap_or_default();
    Some((parse_pactl(&level)?, mute.contains("yes")))
}

/// "Volume: 0.40 [MUTED]" -> (40, true)
fn parse_wpctl(out: &str) -> Option<(u8, bool)> {
    let level: f32 = out.split_whitespace().nth(1)?.parse().ok()?;
    Some(((level * 100.0).round() as u8, out.contains("[MUTED]")))
}

/// The first "40%" in pactl's volume line.
fn parse_pactl(out: &str) -> Option<u8> {
    out.split_whitespace().find_map(|w| w.strip_suffix('%')?.parse().ok())
}

async fn wifi() -> Option<(bool, bool)> {
    parse_nmcli(&output("nmcli", &["-t", "-f", "WIFI,STATE", "general"]).await?)
}

/// "enabled:connected" -> (true, true)
fn parse_nmcli(out: &str) -> Option<(bool, bool)> {
    let (radio, state) = out.trim().split_once(':')?;
    Some((radio == "enabled", state.starts_with("connected")))
}

/// The active Wi-Fi connection's name (usually the network's), without
/// scanning: "dev wifi" can rescan and take seconds.
async fn wifi_name() -> Option<String> {
    parse_active_wifi(&output("nmcli", &["-t", "-f", "NAME,TYPE", "connection", "show", "--active"]).await?)
}

/// "Home\\:5G:802-11-wireless" -> "Home:5G"; nmcli escapes colons in names.
fn parse_active_wifi(out: &str) -> Option<String> {
    out.lines().find_map(|line| {
        let (name, kind) = line.rsplit_once(':')?;
        (kind == "802-11-wireless").then(|| name.replace("\\:", ":"))
    })
}

async fn bluetooth() -> Option<(bool, Vec<String>)> {
    let show = output("bluetoothctl", &["show"]).await?;
    let powered = parse_powered(&show)?;
    let devices = if powered {
        output("bluetoothctl", &["devices", "Connected"]).await.map(|o| parse_devices(&o)).unwrap_or_default()
    } else {
        Vec::new()
    };
    Some((powered, devices))
}

/// Paired devices: (address, name). Older bluetoothctl has paired-devices.
pub async fn paired_devices() -> Vec<(String, String)> {
    let out = match output("bluetoothctl", &["devices", "Paired"]).await {
        Some(out) => out,
        None => output("bluetoothctl", &["paired-devices"]).await.unwrap_or_default(),
    };
    parse_addressed(&out)
}

/// "Device AA:BB:CC:DD:EE:FF Headphones" -> ("AA:BB:CC:DD:EE:FF", "Headphones")
fn parse_addressed(out: &str) -> Vec<(String, String)> {
    out.lines()
        .filter_map(|l| {
            let (address, name) = l.strip_prefix("Device ")?.split_once(' ')?;
            let name = name.trim();
            (!name.is_empty()).then(|| (address.to_string(), name.to_string()))
        })
        .collect()
}

pub(crate) fn squash(s: &str) -> String {
    s.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect()
}

/// How alike two strings are, 0 to 1, by edit distance.
pub(crate) fn likeness(a: &str, b: &str) -> f32 {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = (above + 1).min(row[j] + 1).min(diagonal + usize::from(ca != cb));
            diagonal = above;
        }
    }
    1.0 - row[b.len()] as f32 / a.len().max(b.len()) as f32
}

/// A word close enough to be the same word misheard ("kickbird" for "kick").
const MISHEARD: f32 = 0.7;

/// A whole name close enough to be the device misheard ("Kidbird S Pro"
/// for "Kick Buds S Pro"), when it is also clearly closer than the rest.
const MISHEARD_NAME: f32 = 0.55;
const CLEARLY_CLOSER: f32 = 0.15;

/// The paired device a spoken name means: the same name, one name inside
/// the other ("X2" for "Earbuds X2"), or else the one clearly closest to
/// it, ignoring case and spaces.
pub fn device_named<'a>(said: &str, devices: &'a [(String, String)]) -> Option<&'a (String, String)> {
    let said = squash(said);
    if said.is_empty() {
        return None;
    }
    let exact = devices.iter().find(|(_, n)| squash(n) == said);
    let inside = || {
        devices.iter().find(|(_, n)| (said.len() >= 2 && squash(n).contains(&said)) || said.contains(&squash(n)))
    };
    exact.or_else(inside).or_else(|| {
        let mut scored: Vec<(f32, &(String, String))> = devices.iter().map(|d| (likeness(&said, &squash(&d.1)), d)).collect();
        scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        match scored.as_slice() {
            [(best, d), rest @ ..] if *best >= MISHEARD_NAME && rest.first().is_none_or(|r| r.0 <= *best - CLEARLY_CLOSER) => {
                Some(*d)
            }
            _ => None,
        }
    })
}

/// Whether what the user said names this device, a word of it at least
/// ("connect my earbuds" for "Earbuds X2"), allowing for mishearing. The
/// model sometimes picks a device nobody mentioned.
pub fn names_device(said: &str, device: &str) -> bool {
    let heard: Vec<String> = said.split_whitespace().map(squash).filter(|w| !w.is_empty()).collect();
    if squash(said).contains(&squash(device)) {
        return true;
    }
    // Word by word, so "pro" isn't found inside "properly". Short parts
    // must be said exactly; longer ones may sit in a word or be misheard.
    device.split_whitespace().map(squash).filter(|p| p.len() >= 2).any(|part| {
        heard.iter().any(|w| {
            *w == part || (part.len() >= 4 && (w.contains(&part) || likeness(w, &part) >= MISHEARD))
        })
    })
}

/// "\tPowered: yes" -> true; None without a controller.
fn parse_powered(out: &str) -> Option<bool> {
    out.lines().find_map(|l| l.trim().strip_prefix("Powered:")).map(|v| v.trim() == "yes")
}

/// "Device AA:BB:CC:DD:EE:FF Headphones" -> "Headphones"
fn parse_devices(out: &str) -> Vec<String> {
    out.lines()
        .filter_map(|l| l.strip_prefix("Device ")?.split_once(' ').map(|(_, name)| name.trim().to_string()))
        .filter(|n| !n.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {

    #[test]
    fn battery_time_is_given_only_when_measured() {
        assert_eq!(minutes_left("discharging", 30.0, 60.0, 12.0), Some(150));
        assert_eq!(minutes_left("charging", 30.0, 60.0, 15.0), Some(120));
        assert_eq!(minutes_left("full", 60.0, 60.0, 0.0), None);
        assert_eq!(minutes_left("discharging", 30.0, 60.0, 0.0), None);
        let on = State { battery: Some((75, "discharging".into())), battery_minutes: Some(130), ..Default::default() };
        assert_eq!(describe(&on).unwrap(), "Battery: 75%, discharging, about 2 hours 10 minutes left at the current use.");
        let unknown = State { battery: Some((75, "discharging".into())), ..Default::default() };
        assert_eq!(describe(&unknown).unwrap(), "Battery: 75%, discharging.");
    }
    use super::*;

    fn state() -> State {
        State {
            battery: Some((64, "discharging".into())),
            battery_minutes: None,
            volume: Some((40, false)),
            brightness: Some(70),
            wifi: Some((true, true)),
            bluetooth: Some((true, vec![])),
            paired: vec![],
            wifi_name: None,
            media: None,
        }
    }

    #[test]
    fn misheard_device_names_still_find_the_device() {
        let devices = parse_addressed("Device AA:BB:CC:DD:EE:01 Kick Buds S Pro\nDevice AA:BB:CC:DD:EE:02 Airbeat 520\n");
        assert_eq!(device_named("Kickbird S Pro", &devices).unwrap().1, "Kick Buds S Pro");
        assert_eq!(device_named("Kidbird S Pro", &devices).unwrap().1, "Kick Buds S Pro");
        assert!(device_named("toaster", &devices).is_none());
        assert!(names_device("connect my airbeat", "Airbeat 520"));
        assert!(names_device("connect the 520", "Airbeat 520"));
        assert!(names_device("remove kickbird s pro", "Kick Buds S Pro"));
        assert!(!names_device("can you connect to your pipe", "Airbeat 520"), "a device nobody named");
        assert!(!names_device("connect it properly", "Kick Buds S Pro"), "not inside another word");
        assert!(names_device("connect my earbuds", "Earbuds X2"));
        assert!(names_device("connect the kickbuds", "Kick Buds S Pro"));
    }

    #[test]
    fn the_wifi_network_is_named_without_a_scan() {
        let out = "Wired connection 1:802-3-ethernet\nHome\\:5G:802-11-wireless\n";
        assert_eq!(parse_active_wifi(out).as_deref(), Some("Home:5G"));
        assert_eq!(parse_active_wifi("lo:loopback\n"), None);
        let s = State { wifi: Some((true, true)), wifi_name: Some("Home".into()), ..Default::default() };
        assert_eq!(describe(&s).unwrap(), "Wi-Fi: on, connected to the network \"Home\".");
    }

    #[test]
    fn paired_devices_are_found_by_what_was_said() {
        let devices = parse_addressed("Device AA:BB:CC:DD:EE:01 Earbuds X2\nDevice AA:BB:CC:DD:EE:02 Desk Keyboard\n");
        assert_eq!(devices.len(), 2);
        assert_eq!(device_named("X2", &devices).unwrap().0, "AA:BB:CC:DD:EE:01");
        assert_eq!(device_named("desk keyboard", &devices).unwrap().1, "Desk Keyboard");
        assert_eq!(device_named("the earbuds x2", &devices).unwrap().1, "Earbuds X2");
        assert!(device_named("mouse", &devices).is_none());
        assert!(device_named("", &devices).is_none());
    }

    #[test]
    fn the_state_reads_as_one_fact() {
        assert_eq!(
            describe(&state()).unwrap(),
            "Battery: 64%, discharging. Speaker volume: 40%, not muted. Screen brightness: 70%. Wi-Fi: on, connected. Bluetooth: on, nothing connected."
        );
        let off = State { wifi: Some((false, false)), bluetooth: Some((true, vec!["Headphones".into()])), ..Default::default() };
        assert_eq!(describe(&off).unwrap(), "Wi-Fi: off. Bluetooth: on, connected to Headphones.");
        let paired = State { bluetooth: Some((true, vec!["Headphones".into()])), paired: vec!["Headphones".into(), "Keyboard".into()], ..Default::default() };
        assert_eq!(describe(&paired).unwrap(), "Bluetooth: on, connected to Headphones; also paired, not connected: Keyboard.");
        assert_eq!(describe(&State::default()), None);
    }

    #[test]
    fn setting_what_already_is_does_nothing() {
        let s = state();
        assert_eq!(already("bluetooth_on", None, &s).unwrap(), "Nothing was done: Bluetooth is already on.");
        assert_eq!(already("bluetooth_off", None, &s), None);
        assert_eq!(already("wifi_on", None, &s).unwrap(), "Nothing was done: Wi-Fi is already on.");
        assert_eq!(already("volume_set", Some(40), &s).unwrap(), "Nothing was done: the volume is already at 40%.");
        assert_eq!(already("volume_set", Some(30), &s), None);
        assert_eq!(already("brightness_set", Some(70), &s).unwrap(), "Nothing was done: the brightness is already at 70%.");
        // Unknown state: go ahead.
        assert_eq!(already("bluetooth_on", None, &State::default()), None);
        // A toggle or a step always changes something.
        assert_eq!(already("volume_mute", None, &s), None);
    }

    #[test]
    fn tool_output_is_read() {
        assert_eq!(parse_wpctl("Volume: 0.40\n"), Some((40, false)));
        assert_eq!(parse_wpctl("Volume: 0.55 [MUTED]\n"), Some((55, true)));
        assert_eq!(parse_pactl("Volume: front-left: 26214 /  40% / -23.88 dB,   front-right: 26214 /  40% / -23.88 dB"), Some(40));
        assert_eq!(parse_nmcli("enabled:connected\n"), Some((true, true)));
        assert_eq!(parse_nmcli("enabled:connected (site only)\n"), Some((true, true)));
        assert_eq!(parse_nmcli("disabled:disconnected\n"), Some((false, false)));
        assert_eq!(parse_powered("Controller AA:BB Laptop [default]\n\tPowered: yes\n\tDiscoverable: no\n"), Some(true));
        assert_eq!(parse_powered("No default controller available\n"), None);
        assert_eq!(parse_devices("Device AA:BB:CC:DD:EE:FF Headphones\nDevice 11:22:33:44:55:66 My Mouse\n"), vec!["Headphones", "My Mouse"]);
    }
}