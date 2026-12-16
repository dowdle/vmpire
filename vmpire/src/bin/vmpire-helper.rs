//! vmpire-helper: works on the VMs' disks for the web service. systemd
//! starts it (vmpire-helper.socket) when it is needed.

use anyhow::{Context, Result, bail};
use std::os::unix::net::UnixListener;
use vmpire::helper::{Service, from_systemd};

fn main() {
    if let Err(e) = run() {
        eprintln!("vmpire-helper: {e:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    if args == ["--version"] {
        println!("vmpire-helper {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    let config = match args.as_slice() {
        [] => vmpire::DEFAULT_CONFIG,
        // a development copy, as its user: its own socket
        ["--config", c, ..] => c,
        _ => bail!("systemd starts this when VMpire needs it (vmpire-helper.socket)"),
    };
    let config = vmpire::config::Config::load(std::path::Path::new(config))?;
    let (listener, forever) = match from_systemd() {
        Some(l) => (l, false),
        None => {
            let _ = std::fs::remove_file(&config.helper_socket);
            (UnixListener::bind(&config.helper_socket).with_context(|| format!("cannot listen on {}", config.helper_socket.display()))?, true)
        }
    };
    Service::new(&config.libvirt_uri)?.serve(listener, forever)
}
