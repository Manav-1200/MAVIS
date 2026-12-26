// mavis_core/src/bin/mavis-key.rs
//! MAVIS's power key. Started at login, it only listens for the key and
//! starts or closes MAVIS (src/power.rs); no models, no microphone. On
//! Wayland the key goes through the desktop's shortcuts portal, which asks
//! once to allow it; on X11 it's grabbed directly.

#[cfg(target_os = "linux")]
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    use log::{info, warn};
    use mavis_core::power::{self, Key};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    // For the installer: whether a key can be the power key, as it's kept.
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--check") {
        match Key::parse(args.get(2).map(String::as_str).unwrap_or("")) {
            Ok(key) => println!("{}", key.setting()),
            Err(e) => {
                eprintln!("{:#}", e);
                std::process::exit(1);
            }
        }
        return Ok(());
    }
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    // One at a time: a second copy leaves.
    let lock = mavis_core::util::socket_dir().join("key.sock");
    if std::os::unix::net::UnixStream::connect(&lock).is_ok() {
        info!("The power key is already listening.");
        return Ok(());
    }
    let _ = std::fs::remove_file(&lock);
    let _held = std::os::unix::net::UnixListener::bind(&lock)?;

    if mavis_core::listen::setting("keys", "power").is_some_and(|k| k.trim().eq_ignore_ascii_case("none")) {
        info!("No power key is set ([keys] power = \"none\").");
        return Ok(());
    }
    let (key, problem) = Key::configured();
    if let Some(problem) = problem {
        warn!("[keys] power: {}", problem);
    }
    let repo = std::env::current_exe().ok().and_then(|exe| power::repository(&exe));
    let busy = Arc::new(AtomicBool::new(false));
    // Presses while MAVIS is starting or closing, and for two seconds after,
    // are ignored: a double press doesn't start and close it again.
    let on_press = move || {
        if busy.swap(true, Ordering::SeqCst) {
            return;
        }
        let (busy, repo) = (busy.clone(), repo.clone());
        std::thread::spawn(move || {
            let said = power::press(repo.as_deref());
            info!("Power key: {}", said);
            notify(&said);
            std::thread::sleep(std::time::Duration::from_secs(2));
            busy.store(false, Ordering::SeqCst);
        });
    };

    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
    let result = if wayland {
        // At login the portal may not be up yet: tried three times.
        let mut tried = portal(&key, &on_press).await;
        for _ in 0..2 {
            if tried.is_ok() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_secs(10)).await;
            tried = portal(&key, &on_press).await;
        }
        tried
    } else {
        x11(&key, on_press)
    };
    if let Err(e) = result {
        let told = format!(
            "The power key ({}) couldn't be set up: {:#}. Bind scripts/mavis_power.sh to a key in your compositor instead.",
            key, e
        );
        warn!("{}", told);
        notify(&told);
        // Left running would only be started again; the reason is logged.
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn notify(text: &str) {
    let _ = std::process::Command::new("notify-send")
        .args(["-a", "MAVIS", "MAVIS", text])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

/// Wayland: the key is asked for through the shortcuts portal. The desktop
/// asks once to allow it, and may let the user pick another key there.
#[cfg(target_os = "linux")]
async fn portal(key: &mavis_core::power::Key, on_press: impl Fn()) -> anyhow::Result<()> {
    use ashpd::desktop::global_shortcuts::{GlobalShortcuts, NewShortcut};
    use futures_util::StreamExt;
    // Outside Flatpak, the portal learns who's asking from this name.
    if let Ok(id) = ashpd::AppID::try_from("io.github.Manav1200.MAVIS") {
        if let Err(e) = ashpd::register_host_app(id).await {
            log::debug!("Portal: not registered as MAVIS ({}); going on", e);
        }
    }
    let shortcuts = GlobalShortcuts::new().await.map_err(|e| anyhow::anyhow!("the desktop has no shortcuts portal ({})", e))?;
    let session = shortcuts.create_session(Default::default()).await?;
    let mut presses = shortcuts.receive_activated().await?;
    let trigger = key.portal_trigger();
    let wanted = [NewShortcut::new("power", "Start or close MAVIS").preferred_trigger(trigger.as_str())];
    let bound = shortcuts.bind_shortcuts(&session, &wanted, None, Default::default()).await?.response().map_err(|e| anyhow::anyhow!("it wasn't allowed ({})", e))?;
    let given = bound.shortcuts().iter().find(|s| s.id() == "power").map(|s| s.trigger_description().to_string()).unwrap_or_default();
    log::info!("Power key: listening ({})", if given.is_empty() { key.to_string() } else { given });
    while let Some(press) = presses.next().await {
        if press.shortcut_id() == "power" {
            on_press();
        }
    }
    anyhow::bail!("the portal stopped")
}

/// X11: the key is grabbed on the root window, whatever Caps Lock and Num
/// Lock are.
#[cfg(target_os = "linux")]
fn x11(key: &mavis_core::power::Key, on_press: impl Fn()) -> anyhow::Result<()> {
    use anyhow::Context;
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{ConnectionExt, GrabMode, ModMask};
    use x11rb::protocol::Event;

    let (conn, screen) = x11rb::connect(None).context("no X11 display")?;
    let root = conn.setup().roots[screen].root;
    let (min, max) = (conn.setup().min_keycode, conn.setup().max_keycode);
    let map = conn.get_keyboard_mapping(min, max - min + 1)?.reply()?;
    let per = map.keysyms_per_keycode.max(1) as usize;
    let sym = key.keysym();
    let code = match key.x11_keycode() {
        Some(code) => code,
        None => map.keysyms.chunks(per).position(|syms| syms.contains(&sym)).map(|i| min + i as u8).context("this keyboard has no such key")?,
    };
    let mut mods = 0u16;
    for (on, mask) in [(key.shift, ModMask::SHIFT), (key.ctrl, ModMask::CONTROL), (key.alt, ModMask::M1), (key.super_key, ModMask::M4)] {
        if on {
            mods |= u16::from(mask);
        }
    }
    let (lock, num) = (u16::from(ModMask::LOCK), u16::from(ModMask::M2));
    for extra in [0, lock, num, lock | num] {
        conn.grab_key(true, root, ModMask::from(mods | extra), code, GrabMode::ASYNC, GrabMode::ASYNC)?
            .check()
            .context("another program already uses this key")?;
    }
    conn.flush()?;
    log::info!("Power key: listening ({})", key);
    loop {
        if let Event::KeyPress(_) = conn.wait_for_event()? {
            on_press();
        }
    }
}

// Windows (RegisterHotKey) and macOS (RegisterEventHotKey) come with
// Phase 12, where they can be built and tried.
#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("The power key is for Linux for now; Windows and macOS come with Phase 12.");
}