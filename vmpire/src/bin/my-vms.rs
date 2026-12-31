//! my-vms: lists the VMs of whoever runs it on the host, and how to
//! connect to them.

use std::path::PathBuf;
use vmpire::config::Config;
use vmpire::myvms::{self, Answer, Question};

const USAGE: &str = "usage: my-vms [--login] [--user NAME]
Lists your virtual machines on this host, and the ssh command for each.
  --login      for login scripts: prints nothing if you have none, or if
               VMpire does not answer
  --user NAME  what NAME would see (only root may ask)
  --help, --version    show this, or the version";

fn main() {
    let mut config = PathBuf::from(vmpire::DEFAULT_CONFIG);
    let (mut login, mut q) = (false, Question::default());
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--login" => login = true,
            "--user" => q.user = Some(args.next().unwrap_or_else(|| usage())),
            "--config" => config = args.next().unwrap_or_else(|| usage()).into(),
            "--help" | "-h" => return println!("{USAGE}"),
            "--version" => return println!("my-vms {}", env!("CARGO_PKG_VERSION")),
            _ => usage(),
        }
    }
    // (only for the socket's place; a mistake elsewhere in it is not theirs)
    let socket = Config::load(&config).map_or_else(|_| myvms::SOCKET.into(), |c| c.my_vms_socket);
    let failed = match myvms::ask(&socket, &q) {
        Ok(Answer::Vms(v, _)) if login && v.is_empty() => return,
        Ok(Answer::Vms(v, text)) => {
            use std::io::Write;
            // (into a pipe that closed: nobody is reading)
            let _ = std::io::stdout().write_all(myvms::show(&v, text.as_deref(), &myvms::known_names(&v)).as_bytes());
            return;
        }
        Ok(Answer::NoAccount(n)) => format!("{n} has no VMpire account that logs in with this host's password. Ask the administrator."),
        Ok(Answer::Failed(e)) => e,
        Err(e) => format!("{e:#}"),
    };
    if !login {
        eprintln!("my-vms: {}", failed.chars().filter(|c| !c.is_control()).collect::<String>());
        std::process::exit(1);
    }
}

fn usage() -> ! {
    eprintln!("{USAGE}");
    std::process::exit(2);
}
