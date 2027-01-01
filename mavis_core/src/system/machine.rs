// mavis_core/src/system/machine.rs
//! How this machine fits together, and how it's changed from boot to boot:
//! the running kernel against what's installed, its modules and headers,
//! DKMS, the NVIDIA module against its driver, CUDA, the initramfs tool,
//! the bootloader, and services that failed. Everything is read, never
//! changed, and found on the system rather than known in advance.

use anyhow::Result;
use chrono::{DateTime, Utc};
use log::{info, warn};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

/// What was found, at one moment.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Facts {
    pub boot_id: String,
    /// The kernel running now.
    pub kernel: String,
    /// Kernels with a modules folder.
    pub installed_kernels: Vec<String>,
    /// The running kernel still has its modules folder (an update can remove it).
    pub modules_present: bool,
    /// Headers for the running kernel, which DKMS builds against.
    pub headers: bool,
    /// DKMS modules and their state for the running kernel: (module/version, state).
    pub dkms: Vec<(String, String)>,
    /// The NVIDIA module loaded now, and the one installed for this kernel.
    pub nvidia_loaded: Option<String>,
    pub nvidia_installed: Option<String>,
    /// The driver version nvidia-smi reports, or why it couldn't.
    pub nvidia_driver: Option<String>,
    pub nvidia_error: Option<String>,
    /// The newest CUDA the driver supports, and the CUDA toolkit installed.
    pub cuda_driver: Option<String>,
    pub cuda_toolkit: Option<String>,
    pub initramfs: Option<String>,
    pub bootloader: Option<String>,
    pub failed_units: Vec<String>,
}

/// One thing that doesn't fit, and why it matters.
#[derive(Debug, Clone, PartialEq)]
pub struct Finding {
    pub what: String,
}

const MODULES: &[&str] = &["/usr/lib/modules", "/lib/modules"];

/// How long any one tool may take.
const QUICK: Duration = Duration::from_secs(5);

/// Look at the machine now. Linux for now; elsewhere nothing is found.
pub async fn gather() -> Facts {
    #[cfg(target_os = "linux")]
    {
        let kernel = read("/proc/sys/kernel/osrelease").unwrap_or_default();
        let modules_root = MODULES.iter().map(PathBuf::from).find(|p| p.is_dir()).unwrap_or_else(|| PathBuf::from(MODULES[0]));
        let mut installed_kernels: Vec<String> = std::fs::read_dir(&modules_root)
            .map(|d| d.flatten().filter(|e| e.path().join("modules.dep").exists() || e.path().join("kernel").is_dir()).map(|e| e.file_name().to_string_lossy().into_owned()).collect())
            .unwrap_or_default();
        installed_kernels.sort();
        let running = modules_root.join(&kernel);

        let (nvidia_driver, cuda_driver, nvidia_error) = match tool("nvidia-smi", &[]).await {
            Some((true, out)) => (
                tool("nvidia-smi", &["--query-gpu=driver_version", "--format=csv,noheader"]).await.and_then(|(ok, v)| ok.then(|| first_line(&v))),
                cuda_supported(&out),
                None,
            ),
            Some((false, out)) => (None, None, Some(first_line(&out))),
            None => (None, None, None),
        };
        Facts {
            boot_id: read("/proc/sys/kernel/random/boot_id").unwrap_or_default(),
            modules_present: running.is_dir(),
            headers: running.join("build").exists(),
            installed_kernels,
            dkms: tool("dkms", &["status"]).await.map(|(_, out)| dkms_for(&out, &kernel)).unwrap_or_default(),
            nvidia_loaded: read("/sys/module/nvidia/version"),
            nvidia_installed: tool("modinfo", &["-F", "version", "nvidia"]).await.and_then(|(ok, v)| ok.then(|| first_line(&v))).filter(|v| !v.is_empty()),
            nvidia_driver,
            nvidia_error,
            cuda_driver,
            cuda_toolkit: cuda_toolkit().await,
            initramfs: ["mkinitcpio", "dracut", "booster", "update-initramfs"].iter().find(|t| on_path(t)).map(|t| t.to_string()),
            bootloader: bootloader(),
            failed_units: tool("systemctl", &["--failed", "--plain", "--no-legend"]).await.map(|(ok, out)| failed_from(ok, &out)).unwrap_or_default(),
            kernel,
        }
    }
    #[cfg(not(target_os = "linux"))]
    Facts::default()
}

/// Failed units, one per line; when systemctl itself fails, its error
/// isn't a list of units.
fn failed_from(ok: bool, out: &str) -> Vec<String> {
    match ok {
        true => out.lines().filter_map(|l| l.split_whitespace().next().filter(|u| u.contains('.')).map(String::from)).collect(),
        false => Vec::new(),
    }
}

/// What doesn't fit. Only facts found count: a missing tool proves nothing.
pub fn problems(f: &Facts) -> Vec<Finding> {
    let mut found = Vec::new();
    let mut say = |what: String| found.push(Finding { what });
    if !f.kernel.is_empty() && !f.modules_present {
        say(format!(
            "The running kernel ({}) has no modules folder any more: the kernel was updated since this boot, so new drivers and devices can't load until a restart.",
            f.kernel
        ));
    }
    let unbuilt: Vec<&str> = f.dkms.iter().filter(|(_, state)| !state.starts_with("installed")).map(|(m, _)| m.as_str()).collect();
    if !unbuilt.is_empty() {
        let headers = if f.headers { "" } else { " Headers for this kernel aren't installed, which DKMS needs to build them." };
        say(format!("DKMS modules not built for the running kernel: {}.{}", unbuilt.join(", "), headers));
    }
    match (&f.nvidia_loaded, &f.nvidia_installed) {
        (Some(loaded), Some(installed)) if loaded != installed => say(format!(
            "The NVIDIA module loaded now ({}) isn't the one installed ({}): the driver was updated since this boot, and the graphics card won't work properly until a restart.",
            loaded, installed
        )),
        (None, Some(installed)) => say(format!("The NVIDIA module ({}) is installed but not loaded.", installed)),
        _ => {}
    }
    if let (Some(loaded), Some(driver)) = (&f.nvidia_loaded, &f.nvidia_driver) {
        if loaded != driver {
            say(format!("The NVIDIA module ({}) and its driver libraries ({}) don't match: a restart loads the matching module.", loaded, driver));
        }
    }
    if let Some(error) = &f.nvidia_error {
        say(format!("nvidia-smi can't reach the graphics card: \"{}\".", error));
    }
    if let (Some(toolkit), Some(driver)) = (&f.cuda_toolkit, &f.cuda_driver) {
        if newer(toolkit, driver) {
            say(format!("The CUDA toolkit ({}) is newer than the driver supports (CUDA {}): programs built with it won't run on the card until the driver is updated.", toolkit, driver));
        }
    }
    if !f.failed_units.is_empty() {
        say(format!("Services that failed: {}.", f.failed_units.join(", ")));
    }
    found
}

/// The whole account, as the model is told it: what was checked, what
/// doesn't fit, what changed since the last boot, and what last worked.
pub fn report(f: &Facts, history: &[Boot]) -> String {
    let mut parts = Vec::new();
    let mut checked = vec![format!("the running kernel ({})", if f.kernel.is_empty() { "unknown" } else { &f.kernel })];
    checked.push("its modules and headers".into());
    if !f.dkms.is_empty() {
        checked.push("DKMS".into());
    }
    if f.nvidia_installed.is_some() || f.nvidia_loaded.is_some() || f.nvidia_error.is_some() {
        checked.push("the NVIDIA module against its driver".into());
    }
    if f.cuda_toolkit.is_some() || f.cuda_driver.is_some() {
        checked.push("CUDA".into());
    }
    checked.push("failed services".into());
    parts.push(format!("Checked: {}.", checked.join(", ")));

    let found = problems(f);
    if found.is_empty() {
        parts.push("Nothing found out of place.".into());
    } else {
        parts.extend(found.into_iter().map(|p| p.what));
    }
    let mut known = Vec::new();
    if let Some(driver) = &f.nvidia_driver {
        known.push(format!("NVIDIA driver {}", driver));
    }
    if let Some(cuda) = &f.cuda_driver {
        known.push(format!("supports CUDA up to {}", cuda));
    }
    if let Some(tool) = &f.initramfs {
        known.push(format!("initramfs made by {}", tool));
    }
    if let Some(boot) = &f.bootloader {
        known.push(format!("boots with {}", boot));
    }
    if !known.is_empty() {
        parts.push(format!("Also: {}.", known.join(", ")));
    }
    if let Some(change) = since_last_boot(f, history) {
        parts.push(change);
    }
    if let Some(worked) = last_worked(f, history) {
        parts.push(worked);
    }
    parts.join(" ")
}

/// One boot, as it was found.
#[derive(Debug, Clone, PartialEq)]
pub struct Boot {
    pub boot_id: String,
    pub at: DateTime<Utc>,
    pub kernel: String,
    pub nvidia: Option<String>,
    /// The graphics card answered (None without an NVIDIA card).
    pub gpu_ok: Option<bool>,
    pub failed: usize,
}

impl Boot {
    fn of(f: &Facts, at: DateTime<Utc>) -> Self {
        let nvidia = f.nvidia_loaded.is_some() || f.nvidia_installed.is_some() || f.nvidia_error.is_some();
        Boot {
            boot_id: f.boot_id.clone(),
            at,
            kernel: f.kernel.clone(),
            nvidia: f.nvidia_loaded.clone().or_else(|| f.nvidia_installed.clone()),
            gpu_ok: nvidia.then(|| f.nvidia_error.is_none() && f.nvidia_loaded.is_some()),
            failed: f.failed_units.len(),
        }
    }

    fn healthy(&self) -> bool {
        self.gpu_ok != Some(false) && self.failed == 0
    }

    fn pair(&self) -> String {
        match &self.nvidia {
            Some(driver) => format!("kernel {} with NVIDIA {}", self.kernel, driver),
            None => format!("kernel {}", self.kernel),
        }
    }
}

/// What changed between the boot before this one and this one.
fn since_last_boot(f: &Facts, history: &[Boot]) -> Option<String> {
    let before = history.iter().filter(|b| b.boot_id != f.boot_id).max_by_key(|b| b.at)?;
    let now = Boot::of(f, Utc::now());
    let mut changed = Vec::new();
    if before.kernel != now.kernel {
        changed.push(format!("the kernel went from {} to {}", before.kernel, now.kernel));
    }
    if before.nvidia != now.nvidia {
        changed.push(format!(
            "the NVIDIA driver went from {} to {}",
            before.nvidia.as_deref().unwrap_or("none"),
            now.nvidia.as_deref().unwrap_or("none")
        ));
    }
    (!changed.is_empty()).then(|| format!("Since the boot before ({}): {}.", before.at.format("%Y-%m-%d"), changed.join("; ")))
}

/// When this boot isn't healthy: the latest one that was, if it ran
/// something different.
fn last_worked(f: &Facts, history: &[Boot]) -> Option<String> {
    let now = Boot::of(f, Utc::now());
    if now.healthy() {
        return None;
    }
    let worked = history.iter().filter(|b| b.boot_id != f.boot_id && b.healthy()).max_by_key(|b| b.at)?;
    (worked.pair() != now.pair()).then(|| format!("Last worked: {}, on {}.", worked.pair(), worked.at.format("%Y-%m-%d")))
}

/// Where boots are kept.
static DB: OnceLock<PathBuf> = OnceLock::new();

/// Note this boot once, a minute after starting (drivers settle first).
pub fn start(data_dir: &Path) {
    let path = data_dir.join("machine.db");
    let _ = DB.set(path.clone());
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(60)).await;
        let facts = gather().await;
        if facts.boot_id.is_empty() {
            return;
        }
        let boot = Boot::of(&facts, Utc::now());
        let saved = tokio::task::spawn_blocking(move || record(&path, &boot)).await;
        match saved {
            Ok(Ok(true)) => info!("Machine: this boot noted ({})", facts.kernel),
            Ok(Ok(false)) => {}
            Ok(Err(e)) => warn!("Machine: couldn't note this boot: {}", e),
            Err(e) => warn!("Machine: couldn't note this boot: {}", e),
        }
    });
}

fn open(path: &Path) -> Result<rusqlite::Connection> {
    let db = rusqlite::Connection::open(path)?;
    db.execute(
        "CREATE TABLE IF NOT EXISTS boots (
            boot_id TEXT PRIMARY KEY, at TEXT NOT NULL, kernel TEXT NOT NULL,
            nvidia TEXT, gpu_ok INTEGER, failed INTEGER NOT NULL)",
        [],
    )?;
    Ok(db)
}

/// Keep a boot, once. True when it was new.
fn record(path: &Path, boot: &Boot) -> Result<bool> {
    let db = open(path)?;
    let added = db.execute(
        "INSERT OR IGNORE INTO boots (boot_id, at, kernel, nvidia, gpu_ok, failed) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        rusqlite::params![boot.boot_id, boot.at, boot.kernel, boot.nvidia, boot.gpu_ok, boot.failed as i64],
    )?;
    Ok(added > 0)
}

/// The boots kept, newest first.
fn boots(path: &Path) -> Result<Vec<Boot>> {
    let db = open(path)?;
    let mut query = db.prepare("SELECT boot_id, at, kernel, nvidia, gpu_ok, failed FROM boots ORDER BY at DESC LIMIT 200")?;
    let rows = query.query_map([], |r| {
        Ok(Boot { boot_id: r.get(0)?, at: r.get(1)?, kernel: r.get(2)?, nvidia: r.get(3)?, gpu_ok: r.get(4)?, failed: r.get::<_, i64>(5)? as usize })
    })?;
    Ok(rows.flatten().collect())
}

/// Check the machine now, for an answer.
pub async fn check() -> String {
    if cfg!(not(target_os = "linux")) {
        return "Checking how the system fits together works on Linux so far.".into();
    }
    let facts = gather().await;
    let history = match DB.get().cloned() {
        Some(path) => tokio::task::spawn_blocking(move || boots(&path).unwrap_or_default()).await.unwrap_or_default(),
        None => Vec::new(),
    };
    report(&facts, &history)
}

fn read(path: &str) -> Option<String> {
    std::fs::read_to_string(path).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn first_line(text: &str) -> String {
    text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default().to_string()
}

fn on_path(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|paths| std::env::split_paths(&paths).any(|dir| dir.join(program).is_file()))
}

/// Run a tool that only reports: (succeeded, what it printed). None when it
/// isn't installed or took too long.
async fn tool(program: &str, args: &[&str]) -> Option<(bool, String)> {
    if !on_path(program) {
        return None;
    }
    let run = tokio::process::Command::new(program).args(args).stdin(std::process::Stdio::null()).kill_on_drop(true).output();
    let out = tokio::time::timeout(QUICK, run).await.ok()?.ok()?;
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    Some((out.status.success(), text))
}

/// "CUDA Version: 13.0" from nvidia-smi's table.
fn cuda_supported(table: &str) -> Option<String> {
    let after = table.split("CUDA Version:").nth(1)?;
    after.split_whitespace().next().map(|v| v.trim_end_matches('|').to_string()).filter(|v| !v.is_empty())
}

/// The CUDA toolkit's version, from nvcc where it's on PATH or in its usual
/// folder.
async fn cuda_toolkit() -> Option<String> {
    let nvcc = ["nvcc", "/opt/cuda/bin/nvcc", "/usr/local/cuda/bin/nvcc"].into_iter().find(|p| if p.contains('/') { Path::new(p).exists() } else { on_path(p) })?;
    let run = tokio::process::Command::new(nvcc).arg("--version").stdin(std::process::Stdio::null()).kill_on_drop(true).output();
    let out = tokio::time::timeout(QUICK, run).await.ok()?.ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let after = text.split("release ").nth(1)?;
    after.split([',', ' ']).next().map(String::from)
}

/// DKMS modules and their state for one kernel, from `dkms status`:
/// "nvidia/560.35, 6.12.1-arch1-1, x86_64: installed".
fn dkms_for(status: &str, kernel: &str) -> Vec<(String, String)> {
    status
        .lines()
        .filter_map(|line| {
            let (name, state) = line.rsplit_once(':')?;
            let mut fields = name.split(',').map(str::trim);
            let module = fields.next()?.to_string();
            let for_kernel = fields.next()?;
            (for_kernel == kernel).then(|| (module, state.trim().to_string()))
        })
        .collect()
}

/// Which bootloader, from what's on the disk.
fn bootloader() -> Option<String> {
    let found = |p: &str| Path::new(p).exists();
    if found("/boot/grub/grub.cfg") || found("/boot/grub2/grub.cfg") {
        Some("GRUB".into())
    } else if found("/boot/limine.conf") || found("/boot/limine/limine.conf") || found("/boot/EFI/limine") {
        Some("Limine".into())
    } else if found("/boot/loader/loader.conf") || found("/efi/loader/loader.conf") {
        Some("systemd-boot".into())
    } else if found("/boot/refind_linux.conf") {
        Some("rEFInd".into())
    } else {
        None
    }
}

/// Whether version `a` is newer than `b`, number by number ("12.8" > "12.4").
fn newer(a: &str, b: &str) -> bool {
    let parts = |v: &str| v.split('.').map(|n| n.parse::<u32>().unwrap_or(0)).collect::<Vec<_>>();
    parts(a) > parts(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// systemctl's own error isn't read as failed units.
    #[test]
    fn failed_units_are_only_units() {
        assert_eq!(failed_from(true, "alphad.service loaded failed failed Alpha\nbeta.mount loaded failed failed Beta\n"), ["alphad.service", "beta.mount"]);
        assert!(failed_from(false, "System has not been booted with systemd as init system (PID 1). Can't operate.\nFailed to connect to bus: Host is down\n").is_empty());
        assert!(failed_from(true, "").is_empty());
    }

    fn healthy() -> Facts {
        Facts {
            boot_id: "alpha".into(),
            kernel: "6.12.1-alpha".into(),
            installed_kernels: vec!["6.12.1-alpha".into()],
            modules_present: true,
            headers: true,
            dkms: vec![("nvidia/560.35".into(), "installed".into())],
            nvidia_loaded: Some("560.35".into()),
            nvidia_installed: Some("560.35".into()),
            nvidia_driver: Some("560.35".into()),
            cuda_driver: Some("12.6".into()),
            cuda_toolkit: Some("12.4".into()),
            ..Default::default()
        }
    }

    /// The tool outputs read the way the tools print them.
    #[test]
    fn tool_outputs_are_read() {
        assert_eq!(cuda_supported("| NVIDIA-SMI 560.35   Driver Version: 560.35   CUDA Version: 12.6     |"), Some("12.6".into()));
        let status = "nvidia/560.35, 6.12.1-alpha, x86_64: installed\nnvidia/560.35, 6.11.0-beta, x86_64: built\nbeta/1.0: added";
        assert_eq!(dkms_for(status, "6.12.1-alpha"), [("nvidia/560.35".to_string(), "installed".to_string())]);
        assert!(newer("12.8", "12.6") && !newer("12.4", "12.6") && !newer("12.6", "12.6"));
    }

    /// A healthy machine says what was checked and that nothing's wrong.
    #[test]
    fn a_healthy_machine_says_what_was_checked() {
        let said = report(&healthy(), &[]);
        assert!(problems(&healthy()).is_empty());
        assert!(said.contains("Checked: the running kernel (6.12.1-alpha)") && said.contains("Nothing found out of place"), "{}", said);
    }

    /// The usual breakages after an update are each found, with what to do.
    #[test]
    fn breakages_after_an_update_are_found() {
        let mut updated = healthy();
        updated.modules_present = false;
        updated.nvidia_installed = Some("565.10".into());
        updated.cuda_toolkit = Some("12.8".into());
        updated.dkms = vec![("nvidia/565.10".into(), "added".into())];
        updated.headers = false;
        updated.failed_units = vec!["alphad.service".into()];
        let found: Vec<String> = problems(&updated).into_iter().map(|p| p.what).collect();
        assert_eq!(found.len(), 5, "{:#?}", found);
        assert!(found[0].contains("no modules folder"));
        assert!(found[1].contains("not built") && found[1].contains("Headers"));
        assert!(found[2].contains("560.35") && found[2].contains("565.10") && found[2].contains("restart"));
        assert!(found[3].contains("newer than the driver supports"));
        assert!(found[4].contains("alphad.service"));
    }

    /// Boots are compared: what changed since the one before, and when the
    /// graphics card stopped answering, what last worked.
    #[test]
    fn boots_say_what_changed_and_what_last_worked() {
        let day = |d: u32| chrono::NaiveDate::from_ymd_opt(2026, 1, d).unwrap().and_hms_opt(9, 0, 0).unwrap().and_utc();
        let history = [
            Boot { boot_id: "beta".into(), at: day(1), kernel: "6.11.0-beta".into(), nvidia: Some("555.10".into()), gpu_ok: Some(true), failed: 0 },
            Boot { boot_id: "gamma".into(), at: day(2), kernel: "6.11.0-beta".into(), nvidia: Some("560.35".into()), gpu_ok: Some(false), failed: 0 },
        ];
        let mut broken = healthy();
        broken.nvidia_error = Some("NVIDIA-SMI has failed".into());
        let said = report(&broken, &history);
        assert!(said.contains("the kernel went from 6.11.0-beta to 6.12.1-alpha"), "{}", said);
        assert!(said.contains("Last worked: kernel 6.11.0-beta with NVIDIA 555.10, on 2026-01-01"), "{}", said);
        assert!(!report(&healthy(), &history).contains("Last worked"), "nothing to compare while it works");
    }

    /// A boot is kept once, and read back.
    #[test]
    fn a_boot_is_kept_once() {
        let path = std::env::temp_dir().join(format!("mavis_machine_{}.db", std::process::id()));
        let boot = Boot::of(&healthy(), Utc::now());
        assert!(record(&path, &boot).unwrap());
        assert!(!record(&path, &boot).unwrap(), "the same boot again");
        let kept = boots(&path).unwrap();
        assert_eq!((kept.len(), kept[0].kernel.as_str(), kept[0].gpu_ok), (1, "6.12.1-alpha", Some(true)));
        let _ = std::fs::remove_file(&path);
    }
}