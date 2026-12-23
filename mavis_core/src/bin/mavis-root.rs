// mavis_core/src/bin/mavis-root.rs
//! The root service MAVIS asks for updates, packages and snapshots. It runs
//! as root under systemd, answers only the user in /etc/mavis/root.conf, and
//! takes only its own operations, never a command. `--show <file>` is what
//! MAVIS opens in a terminal to show an operation as it runs; `--build`
//! says which code it was built from.

#[cfg(target_os = "linux")]
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    use anyhow::Context;
    use mavis_core::privileged::{service, CONFIG};
    use std::os::unix::fs::MetadataExt;
    // Run by MAVIS in a terminal, as the user: show one operation's output.
    let args: Vec<String> = std::env::args().collect();
    if let [_, flag, log] = args.as_slice() {
        if flag == "--show" {
            mavis_core::privileged::show::view(std::path::Path::new(log))?;
            return Ok(());
        }
    }
    // Which code it's built from, for MAVIS to compare with its own.
    if args.get(1).is_some_and(|a| a == "--build") {
        println!("{}", mavis_core::privileged::build());
        return Ok(());
    }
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