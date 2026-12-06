// mavis_core/src/system/usage.rs
// What's using the processor, memory, disks and graphics card, and how hot
// they are: read from /proc, /sys and nvidia-smi while the user speaks, so
// every question is answered from the facts without waiting for a reading.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use tokio::process::Command;
use tokio::sync::watch;

/// Processor time needs at least this long between two readings.
const SAMPLE: Duration = Duration::from_millis(300);
/// A reading this old is no longer "now".
const FRESH_FOR: Duration = Duration::from_secs(30);
/// How long a question waits for the reading taken as it was spoken.
const WAIT_FOR: Duration = Duration::from_secs(3);
/// nvidia-smi gets this long; a sleeping card can be slow to answer.
const ASK_GPU_FOR: Duration = Duration::from_secs(2);
/// How many of the busiest apps are named.
const TOP: usize = 5;
/// x86_64 and arm64 Linux both use 4 KiB pages for statm.
const PAGE: u64 = 4096;
const GB: f64 = 1024.0 * 1024.0 * 1024.0;

/// Used and total.
type Used = (u64, u64);

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Usage {
    /// Percent of the whole processor, and its thread count.
    pub cpu: Option<(f32, usize)>,
    pub load: Option<f32>,
    /// Bytes used and total.
    pub memory: Option<(u64, u64)>,
    pub swap: Option<(u64, u64)>,
    /// App name and percent of the whole processor, busiest first.
    pub top_cpu: Vec<(String, f32)>,
    /// App name and bytes in memory, biggest first.
    pub top_memory: Vec<(String, u64)>,
    /// What a sensor is ("processor", "SSD") and degrees Celsius.
    pub temps: Vec<(String, f32)>,
    pub gpus: Vec<Gpu>,
    /// Where a disk is mounted, and bytes used and total.
    pub disks: Vec<(String, u64, u64)>,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Gpu {
    pub name: String,
    pub busy: Option<u8>,
    /// MiB used and total.
    pub memory: Option<(u64, u64)>,
    pub temp: Option<f32>,
    /// Apps using it and their MiB, where the driver says.
    pub apps: Vec<(String, u64)>,
}

/// Processor counters at one moment.
type Ticks = (Option<(u64, u64)>, HashMap<u32, (String, u64)>);

enum Reading {
    None,
    Taking,
    Ready(Instant, Box<Usage>),
}

/// Counters from when the user started speaking.
fn started() -> &'static Mutex<Option<(Instant, Ticks)>> {
    static STARTED: OnceLock<Mutex<Option<(Instant, Ticks)>>> = OnceLock::new();
    STARTED.get_or_init(|| Mutex::new(None))
}

fn reading() -> &'static watch::Sender<Reading> {
    static READING: OnceLock<watch::Sender<Reading>> = OnceLock::new();
    READING.get_or_init(|| watch::channel(Reading::None).0)
}

fn ticks() -> Ticks {
    (read_file("/proc/stat").and_then(|s| cpu_ticks(&s)), process_ticks())
}

/// The user started speaking: the processor is measured from here.
pub fn heard_start() {
    let now = (Instant::now(), ticks());
    *started().lock().unwrap_or_else(|p| p.into_inner()) = Some(now);
}

/// The user stopped speaking: measured up to here, before MAVIS's own
/// work on what was said shows up in it. Read alongside transcription.
pub fn heard_end() {
    let start = started().lock().unwrap_or_else(|p| p.into_inner()).take();
    let Some((_, first)) = start.filter(|(at, _)| at.elapsed() >= SAMPLE) else {
        return;
    };
    reading().send_replace(Reading::Taking);
    tokio::spawn(async move {
        let (sampled, nvidia, disks) =
            tokio::join!(tokio::task::spawn_blocking(move || measure(first, ticks())), nvidia(), disks());
        let mut usage = sampled.unwrap_or_default();
        usage.disks = disks;
        usage.gpus.extend(nvidia);
        usage.gpus.extend(amd_gpus());
        reading().send_replace(Reading::Ready(Instant::now(), Box::new(usage)));
    });
}

/// The reading taken while the question was spoken; else, for typed
/// requests, what can be read at once: no processor percent or graphics
/// card, which need time.
pub async fn latest() -> Usage {
    let mut rx = reading().subscribe();
    let fresh = match tokio::time::timeout(WAIT_FOR, rx.wait_for(|r| !matches!(r, Reading::Taking))).await {
        Ok(Ok(r)) => match &*r {
            Reading::Ready(at, usage) if at.elapsed() < FRESH_FOR => Some(Usage::clone(usage)),
            _ => None,
        },
        _ => None,
    };
    if let Some(usage) = fresh {
        return usage;
    }
    let (sampled, disks) = tokio::join!(tokio::task::spawn_blocking(|| measure((None, HashMap::new()), ticks())), disks());
    let mut usage = sampled.unwrap_or_default();
    usage.disks = disks;
    usage.gpus.extend(amd_gpus());
    usage
}

/// One fact for the model.
pub fn describe(u: &Usage) -> String {
    let gb = |b: u64| format!("{:.1}", b as f64 / GB);
    let mut parts = Vec::new();
    if let Some((pct, threads)) = u.cpu {
        let load = u.load.map(|l| format!(" (load {:.2})", l)).unwrap_or_default();
        let hot = u.temps.iter().find(|(what, _)| what == "processor").map(|(_, t)| format!(", at {:.0}°C", t)).unwrap_or_default();
        parts.push(format!("The processor is {:.0}% busy across {} threads{}{}.", pct, threads, load, hot));
    }
    if let Some((used, total)) = u.memory {
        let swap = match u.swap {
            Some((s, t)) if t > 0 => format!("; swap {} of {} GB", gb(s), gb(t)),
            _ => String::new(),
        };
        parts.push(format!("Memory: {} of {} GB in use ({:.0}%){}.", gb(used), gb(total), used as f64 * 100.0 / total.max(1) as f64, swap));
    }
    if !u.disks.is_empty() {
        let list: Vec<String> = u
            .disks
            .iter()
            .map(|(at, used, total)| format!("{} has {} GB free of {} GB", at, gb(total.saturating_sub(*used)), gb(*total)))
            .collect();
        parts.push(format!("Disk space: {}.", list.join("; ")));
    }
    if !u.top_cpu.is_empty() {
        let list: Vec<String> = u.top_cpu.iter().map(|(n, p)| format!("{} {:.0}%", n, p)).collect();
        parts.push(format!("Using the most processor: {}.", list.join(", ")));
    }
    if !u.top_memory.is_empty() {
        let list: Vec<String> = u.top_memory.iter().map(|(n, b)| format!("{} {}", n, size(*b))).collect();
        parts.push(format!("Using the most memory: {}.", list.join(", ")));
    }
    for g in &u.gpus {
        let mut bits = Vec::new();
        if let Some(b) = g.busy {
            bits.push(format!("{}% busy", b));
        }
        if let Some((used, total)) = g.memory {
            bits.push(format!("{:.1} of {:.1} GB of its memory", used as f64 / 1024.0, total as f64 / 1024.0));
        }
        if let Some(t) = g.temp {
            bits.push(format!("{:.0}°C", t));
        }
        let apps = if g.apps.is_empty() {
            String::new()
        } else {
            let list: Vec<String> = g.apps.iter().map(|(n, m)| format!("{} {}", n, size(m * 1024 * 1024))).collect();
            format!("; the apps using it: {}", list.join(", "))
        };
        parts.push(format!("Graphics, {}: {}{}.", g.name, bits.join(", "), apps));
    }
    let others: Vec<String> = u.temps.iter().filter(|(w, _)| w != "processor").map(|(w, t)| format!("{} {:.0}°C", w, t)).collect();
    if !others.is_empty() {
        parts.push(format!("Other temperatures: {}.", others.join(", ")));
    }
    if parts.is_empty() {
        return "The system's usage couldn't be read.".into();
    }
    parts.join(" ")
}

/// "2.1 GB", or "340 MB" below a gigabyte.
fn size(bytes: u64) -> String {
    if bytes as f64 >= GB {
        format!("{:.1} GB", bytes as f64 / GB)
    } else {
        format!("{} MB", bytes / (1024 * 1024))
    }
}

/// Processor time between two readings, and the rest as it is now.
fn measure(first: Ticks, second: Ticks) -> Usage {
    let mut usage = Usage::default();
    let threads = read_file("/proc/stat").map(|s| s.lines().filter(|l| l.starts_with("cpu") && !l.starts_with("cpu ")).count()).unwrap_or(1);
    let mut elapsed = 0;
    if let (Some((idle_a, total_a)), Some((idle_b, total_b))) = (first.0, second.0) {
        elapsed = total_b.saturating_sub(total_a);
        let busy = elapsed.saturating_sub(idle_b.saturating_sub(idle_a));
        if elapsed > 0 {
            usage.cpu = Some((busy as f32 * 100.0 / elapsed as f32, threads.max(1)));
        }
    }
    if elapsed > 0 {
        let mut by_name: HashMap<String, u64> = HashMap::new();
        for (pid, (name, ticks)) in &second.1 {
            let before = first.1.get(pid).map(|(_, t)| *t).unwrap_or(*ticks);
            *by_name.entry(name.clone()).or_default() += ticks.saturating_sub(before);
        }
        usage.top_cpu = top(by_name.into_iter().map(|(n, t)| (n, t as f32 * 100.0 / elapsed as f32)).filter(|(_, p)| *p >= 0.5).collect());
    }
    usage.load = read_file("/proc/loadavg").and_then(|s| s.split_whitespace().next()?.parse().ok());
    if let Some(info) = read_file("/proc/meminfo") {
        let (memory, swap) = meminfo(&info);
        usage.memory = memory;
        usage.swap = swap;
    }
    usage.top_memory = top(resident().into_iter().filter(|(_, b)| *b >= 20 * 1024 * 1024).collect());
    usage.temps = temperatures();
    usage
}

fn read_file(path: impl AsRef<Path>) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

/// The busiest TOP, biggest first.
fn top<T: PartialOrd + Copy>(mut items: Vec<(String, T)>) -> Vec<(String, T)> {
    items.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    items.truncate(TOP);
    items
}

/// The "cpu" line of /proc/stat: (idle, total) ticks.
fn cpu_ticks(stat: &str) -> Option<(u64, u64)> {
    let line = stat.lines().find(|l| l.starts_with("cpu "))?;
    let fields: Vec<u64> = line.split_whitespace().skip(1).filter_map(|f| f.parse().ok()).collect();
    // idle + iowait count as idle.
    let idle = fields.get(3)? + fields.get(4).unwrap_or(&0);
    Some((idle, fields.iter().take(8).sum()))
}

/// Every process's app name and processor ticks so far.
fn process_ticks() -> HashMap<u32, (String, u64)> {
    let mut out = HashMap::new();
    for (pid, dir) in processes() {
        let Some(stat) = read_file(dir.join("stat")) else { continue };
        let Some(ticks) = pid_ticks(&stat) else { continue };
        if let Some(name) = app_name(&dir) {
            out.insert(pid, (name, ticks));
        }
    }
    out
}

/// Memory held by each app, its processes added together.
fn resident() -> HashMap<String, u64> {
    let mut out: HashMap<String, u64> = HashMap::new();
    for (_, dir) in processes() {
        let Some(pages) = read_file(dir.join("statm")).and_then(|s| s.split_whitespace().nth(1)?.parse::<u64>().ok()) else { continue };
        if let Some(name) = app_name(&dir) {
            *out.entry(name).or_default() += pages * PAGE;
        }
    }
    out
}

fn processes() -> Vec<(u32, std::path::PathBuf)> {
    let Ok(entries) = std::fs::read_dir("/proc") else { return Vec::new() };
    entries
        .flatten()
        .filter_map(|e| Some((e.file_name().to_str()?.parse::<u32>().ok()?, e.path())))
        .collect()
}

/// utime + stime from /proc/<pid>/stat. The name in brackets may hold
/// spaces, so fields are counted after its closing bracket.
fn pid_ticks(stat: &str) -> Option<u64> {
    let rest = &stat[stat.rfind(')')? + 1..];
    let fields: Vec<&str> = rest.split_whitespace().collect();
    Some(fields.get(11)?.parse::<u64>().ok()? + fields.get(12)?.parse::<u64>().ok()?)
}

/// What an app is called: the program it runs, or for an interpreter the
/// script. Kernel threads have no command line and are left out.
fn app_name(dir: &Path) -> Option<String> {
    let cmdline = std::fs::read(dir.join("cmdline")).ok()?;
    name_from_cmdline(&cmdline)
}

fn name_from_cmdline(cmdline: &[u8]) -> Option<String> {
    let args: Vec<String> = cmdline.split(|b| *b == 0).filter(|a| !a.is_empty()).map(|a| String::from_utf8_lossy(a).to_string()).collect();
    // Some apps put all their arguments in one: "/opt/app/app --type=x".
    let base = |s: &str| {
        let program = s.split(" -").next().unwrap_or(s).trim();
        program.rsplit('/').next().unwrap_or(program).to_string()
    };
    let program = base(args.first()?);
    let interpreter = program.starts_with("python") || matches!(program.as_str(), "node" | "bash" | "sh" | "java" | "perl" | "ruby");
    if interpreter {
        if let Some(script) = args.iter().skip(1).find(|a| !a.starts_with('-')) {
            return Some(format!("{} ({})", program, base(script)));
        }
    }
    (!program.is_empty()).then_some(program)
}

/// (used, total) memory and swap from /proc/meminfo, in bytes.
fn meminfo(info: &str) -> (Option<Used>, Option<Used>) {
    let kb = |key: &str| {
        info.lines().find_map(|l| l.strip_prefix(key)?.trim().trim_end_matches("kB").trim().parse::<u64>().ok()).map(|v| v * 1024)
    };
    let memory = match (kb("MemTotal:"), kb("MemAvailable:")) {
        (Some(t), Some(a)) => Some((t.saturating_sub(a), t)),
        _ => None,
    };
    let swap = match (kb("SwapTotal:"), kb("SwapFree:")) {
        (Some(t), Some(f)) => Some((t.saturating_sub(f), t)),
        _ => None,
    };
    (memory, swap)
}

/// The hottest reading of each kind of sensor, in plain words.
fn temperatures() -> Vec<(String, f32)> {
    let mut hottest: Vec<(String, f32)> = Vec::new();
    let Ok(entries) = std::fs::read_dir("/sys/class/hwmon") else { return hottest };
    for entry in entries.flatten() {
        let dir = entry.path();
        let Some(chip) = read_file(dir.join("name")) else { continue };
        let Some(what) = sensor_kind(chip.trim()) else { continue };
        let Ok(files) = std::fs::read_dir(&dir) else { continue };
        for file in files.flatten() {
            let name = file.file_name().to_string_lossy().to_string();
            if !(name.starts_with("temp") && name.ends_with("_input")) {
                continue;
            }
            let Some(milli) = read_file(file.path()).and_then(|s| s.trim().parse::<f32>().ok()) else { continue };
            let c = milli / 1000.0;
            if !(1.0..=130.0).contains(&c) {
                continue;
            }
            match hottest.iter_mut().find(|(w, _)| w == what) {
                Some(entry) if entry.1 < c => entry.1 = c,
                Some(_) => {}
                None => hottest.push((what.to_string(), c)),
            }
        }
    }
    hottest
}

/// hwmon chip names, as the user would say them.
fn sensor_kind(chip: &str) -> Option<&'static str> {
    Some(match chip {
        "k10temp" | "coretemp" | "zenpower" | "cpu_thermal" => "processor",
        "amdgpu" | "radeon" | "i915" | "xe" => "built-in graphics",
        "nvme" | "drivetemp" => "SSD",
        "acpitz" | "thinkpad" | "asus" | "dell_smm" => "laptop body",
        "iwlwifi_1" | "iwlwifi" | "mt7921_phy0" | "ath11k_hwmon" => "Wi-Fi card",
        "BAT0" | "BAT1" => "battery",
        _ => return None,
    })
}

/// Real disks, through df: no memory-backed or read-only image mounts.
async fn disks() -> Vec<(String, u64, u64)> {
    let args = ["-B1", "--output=target,used,size", "-x", "tmpfs", "-x", "devtmpfs", "-x", "efivarfs", "-x", "squashfs", "-x", "overlay"];
    output("df", &args).await.map(|out| parse_df(&out)).unwrap_or_default()
}

/// "/home  120000  500000" per mount, after the header; the system's own
/// small mounts (/boot, /efi and the like, under a gigabyte) are left out.
fn parse_df(out: &str) -> Vec<(String, u64, u64)> {
    out.lines()
        .skip(1)
        .filter_map(|line| {
            let mut f = line.split_whitespace();
            let (at, used, total) = (f.next()?, f.next()?.parse().ok()?, f.next()?.parse::<u64>().ok()?);
            (total >= GB as u64).then(|| (at.to_string(), used, total))
        })
        .take(4)
        .collect()
}

/// NVIDIA cards, through nvidia-smi.
async fn nvidia() -> Vec<Gpu> {
    let query = ["--query-gpu=name,utilization.gpu,memory.used,memory.total,temperature.gpu", "--format=csv,noheader,nounits"];
    let Some(out) = output("nvidia-smi", &query).await else { return Vec::new() };
    let mut gpus = parse_nvidia(&out);
    let apps = ["--query-compute-apps=process_name,used_memory", "--format=csv,noheader,nounits"];
    if let (Some(first), Some(out)) = (gpus.first_mut(), output("nvidia-smi", &apps).await) {
        first.apps = parse_nvidia_apps(&out);
    }
    gpus
}

async fn output(program: &str, args: &[&str]) -> Option<String> {
    let mut command = Command::new(program);
    command.args(args).kill_on_drop(true);
    let out = tokio::time::timeout(ASK_GPU_FOR, command.output()).await.ok()?.ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).to_string())
}

/// "NVIDIA GeForce RTX 4050 Laptop GPU, 12, 1800, 6141, 48" per card.
fn parse_nvidia(out: &str) -> Vec<Gpu> {
    out.lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split(',').map(str::trim).collect();
            let num = |i: usize| f.get(i).and_then(|v| v.parse::<f64>().ok());
            Some(Gpu {
                name: f.first().filter(|n| !n.is_empty())?.to_string(),
                busy: num(1).map(|v| v as u8),
                memory: num(2).zip(num(3)).map(|(u, t)| (u as u64, t as u64)),
                temp: num(4).map(|v| v as f32),
                apps: Vec::new(),
            })
        })
        .collect()
}

/// "/usr/bin/python3, 1520" per app, added up by name.
fn parse_nvidia_apps(out: &str) -> Vec<(String, u64)> {
    let mut by_name: HashMap<String, u64> = HashMap::new();
    for line in out.lines() {
        let Some((path, mib)) = line.rsplit_once(',') else { continue };
        let Ok(mib) = mib.trim().parse::<u64>() else { continue };
        let name = path.trim().rsplit('/').next().unwrap_or("").to_string();
        if !name.is_empty() {
            *by_name.entry(name).or_default() += mib;
        }
    }
    top(by_name.into_iter().collect())
}

/// AMD graphics, from the driver's own files.
fn amd_gpus() -> Vec<Gpu> {
    let Ok(entries) = std::fs::read_dir("/sys/class/drm") else { return Vec::new() };
    let mut gpus = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.starts_with("card") || name.contains('-') {
            continue;
        }
        let device = entry.path().join("device");
        let Some(busy) = read_file(device.join("gpu_busy_percent")).and_then(|s| s.trim().parse::<u8>().ok()) else { continue };
        let mib = |f: &str| read_file(device.join(f)).and_then(|s| s.trim().parse::<u64>().ok()).map(|b| b / (1024 * 1024));
        let temp = std::fs::read_dir(device.join("hwmon"))
            .ok()
            .and_then(|mut d| d.next()?.ok())
            .and_then(|h| read_file(h.path().join("temp1_input")))
            .and_then(|s| s.trim().parse::<f32>().ok())
            .map(|m| m / 1000.0);
        gpus.push(Gpu {
            name: "AMD built-in graphics".into(),
            busy: Some(busy),
            memory: mib("mem_info_vram_used").zip(mib("mem_info_vram_total")),
            temp,
            apps: Vec::new(),
        });
    }
    gpus
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn processor_ticks_count_iowait_as_idle() {
        let stat = "cpu  100 0 50 800 50 0 0 0 0 0\ncpu0 50 0 25 400 25 0 0 0 0 0\n";
        assert_eq!(cpu_ticks(stat), Some((850, 1000)));
    }

    #[test]
    fn a_process_name_with_spaces_and_brackets_is_skipped_over() {
        let stat = "1234 (Web Content (x)) S 1 1 1 0 -1 4194560 100 0 0 0 70 30 0 0 20 0";
        assert_eq!(pid_ticks(stat), Some(100));
    }

    #[test]
    fn apps_are_named_by_program_or_script() {
        assert_eq!(name_from_cmdline(b"/usr/lib/firefox/firefox\0-contentproc\0"), Some("firefox".into()));
        assert_eq!(name_from_cmdline(b"/usr/bin/python3\0-u\0/opt/app/worker.py\0"), Some("python3 (worker.py)".into()));
        assert_eq!(name_from_cmdline(b"/opt/editor/editor --type=renderer --dir=/home/u\0"), Some("editor".into()));
        assert_eq!(name_from_cmdline(b""), None);
    }

    #[test]
    fn memory_in_use_is_total_less_available() {
        let info = "MemTotal:       16000000 kB\nMemFree: 1000 kB\nMemAvailable:    6000000 kB\nSwapTotal: 8000000 kB\nSwapFree: 7000000 kB\n";
        let (memory, swap) = meminfo(info);
        assert_eq!(memory, Some((10_000_000 * 1024, 16_000_000 * 1024)));
        assert_eq!(swap, Some((1_000_000 * 1024, 8_000_000 * 1024)));
    }

    #[test]
    fn nvidia_smi_lines_become_cards_and_apps() {
        let gpus = parse_nvidia("Card One, 12, 1800, 6144, 48\n");
        assert_eq!(gpus[0].name, "Card One");
        assert_eq!((gpus[0].busy, gpus[0].memory, gpus[0].temp), (Some(12), Some((1800, 6144)), Some(48.0)));
        let apps = parse_nvidia_apps("/usr/bin/python3, 1000\n/usr/bin/python3, 500\n/opt/game/game, 700\n");
        assert_eq!(apps, vec![("python3".into(), 1500), ("game".into(), 700)]);
    }

    #[test]
    fn the_description_names_the_busiest_and_the_heat() {
        let u = Usage {
            cpu: Some((23.0, 8)),
            load: Some(1.2),
            memory: Some((9 * 1024 * 1024 * 1024, 16 * 1024 * 1024 * 1024)),
            swap: Some((0, 0)),
            top_cpu: vec![("alpha".into(), 12.0)],
            top_memory: vec![("beta".into(), 2 * 1024 * 1024 * 1024), ("gamma".into(), 300 * 1024 * 1024)],
            temps: vec![("processor".into(), 61.0), ("SSD".into(), 41.0)],
            gpus: vec![Gpu { name: "Card One".into(), busy: Some(5), memory: Some((1024, 6144)), temp: Some(48.0), apps: vec![] }],
            disks: vec![],
        };
        let line = describe(&u);
        for part in ["23% busy across 8 threads", "at 61°C", "9.0 of 16.0 GB in use (56%)", "alpha 12%", "beta 2.0 GB, gamma 300 MB", "Card One: 5% busy, 1.0 of 6.0 GB of its memory, 48°C", "SSD 41°C"] {
            assert!(line.contains(part), "{} in {}", part, line);
        }
        assert!(!line.contains("swap"), "no swap, not mentioned");
    }

    #[test]
    fn disks_come_from_df_without_small_system_mounts() {
        let out = "Mounted on  Used  1B-blocks\n/  50000000000  250000000000\n/boot  100000000  500000000\n/home  1000000000  2000000000\n";
        let disks = parse_df(out);
        assert_eq!(disks, vec![("/".into(), 50_000_000_000, 250_000_000_000), ("/home".into(), 1_000_000_000, 2_000_000_000)]);
        let line = describe(&Usage { disks, ..Default::default() });
        assert!(line.contains("Disk space: / has 186.3 GB free of 232.8 GB; /home has 0.9 GB free of 1.9 GB."), "{}", line);
    }

    /// Measured between the start and end of speech, and read back at once.
    #[tokio::test]
    async fn the_reading_taken_while_speaking_is_the_one_used() {
        heard_start();
        tokio::time::sleep(SAMPLE + Duration::from_millis(50)).await;
        heard_end();
        let usage = latest().await;
        assert!(usage.cpu.is_some(), "{:?}", usage);
        assert!(usage.memory.is_some());
    }

    #[test]
    fn nothing_read_says_so() {
        assert_eq!(describe(&Usage::default()), "The system's usage couldn't be read.");
    }
}