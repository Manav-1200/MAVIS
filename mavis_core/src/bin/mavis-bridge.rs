// mavis_core/src/bin/mavis-bridge.rs
//! Started by the browser for MAVIS's extension (native messaging): passes
//! messages between the extension and the running MAVIS. The browser
//! frames each message with its length; MAVIS reads one line each.
//! When MAVIS isn't running it ends, and the extension tries again later.

use std::io::{BufRead, BufReader, Read, Write};

/// No message comes anywhere near this; a bigger one means something's wrong.
const LARGEST: usize = 1 << 20;

fn main() {
    if let Err(e) = relay() {
        eprintln!("mavis-bridge: {}", e);
        std::process::exit(1);
    }
}

#[cfg(unix)]
fn relay() -> std::io::Result<()> {
    let socket = std::os::unix::net::UnixStream::connect(mavis_core::system::browser::socket_path())
        .map_err(|_| std::io::Error::other("MAVIS isn't running"))?;
    let from_mavis = socket.try_clone()?;
    let mut to_mavis = socket;

    // MAVIS → browser: each line framed with its length.
    std::thread::spawn(move || {
        let mut out = std::io::stdout().lock();
        for line in BufReader::new(from_mavis).lines() {
            let Ok(line) = line else { break };
            let bytes = line.as_bytes();
            if bytes.len() > LARGEST {
                continue;
            }
            let sent = out.write_all(&(bytes.len() as u32).to_ne_bytes()).and_then(|_| out.write_all(bytes)).and_then(|_| out.flush());
            if sent.is_err() {
                break;
            }
        }
        // MAVIS went away: so does this, and the extension notices.
        std::process::exit(0);
    });

    // Browser → MAVIS: each framed message as one line.
    let mut input = std::io::stdin().lock();
    loop {
        let mut length = [0u8; 4];
        if input.read_exact(&mut length).is_err() {
            return Ok(());
        }
        let length = u32::from_ne_bytes(length) as usize;
        if length > LARGEST {
            return Err(std::io::Error::other("a message too large to be MAVIS's"));
        }
        let mut message = vec![0; length];
        input.read_exact(&mut message)?;
        let line = String::from_utf8_lossy(&message).replace(['\n', '\r'], " ");
        to_mavis.write_all(format!("{}\n", line).as_bytes())?;
    }
}

#[cfg(not(unix))]
fn relay() -> std::io::Result<()> {
    Err(std::io::Error::other("the browser bridge doesn't run on this system yet"))
}