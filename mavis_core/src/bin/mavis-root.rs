// mavis_core/src/bin/mavis-root.rs
//! The root service MAVIS asks for updates, packages and snapshots. It runs
//! as root under systemd, answers only the user in /etc/mavis/root.conf, and
//! takes only its own operations, never a command.

#[cfg(target_os = "linux")]
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    use anyhow::Context;
    use mavis_core::privileged::{service, CONFIG};
    use std::os::unix::fs::MetadataExt;
    if std::fs::metadata("/proc/self")?.uid() != 0 {
        anyhow::bail!("mavis-root runs as root, from its system service");
    }
    let settings = std::fs::read_to_string(CONFIG).with_context(|| format!("couldn't read {}", CONFIG))?;
    let owner = service::owner_from(&settings).with_context(|| format!("{} names no owner", CONFIG))?;
    service::serve(owner).await
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("mavis-root runs on Linux so far.");
    std::process::exit(1);
}