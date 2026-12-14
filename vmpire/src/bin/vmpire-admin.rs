//! vmpire-admin: manage VMpire accounts from the command line.

use anyhow::{Result, bail};
use std::io::{BufRead, IsTerminal, Write};
use std::path::PathBuf;
use vmpire::accounts::{self, Level};
use vmpire::config::Config;

const USAGE: &str = "usage: vmpire-admin [--config FILE] COMMAND
commands:
  add NAME       create an administrator account (asks for a password)
  passwd NAME    set a new password (ends that user's sessions)
  remove NAME    delete an account
  list           list accounts
The password is read from the terminal, or from standard input if it is not one.";

fn main() {
    if let Err(e) = run() {
        eprintln!("vmpire-admin: {e:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let mut config_path = PathBuf::from(vmpire::DEFAULT_CONFIG);
    let mut rest = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        if a == "--config" {
            config_path = args.next().map(PathBuf::from).unwrap_or_default();
        } else {
            rest.push(a);
        }
    }
    let config = Config::load(&config_path)?;
    // as root: work as vmpired's user, so the database stays the service's
    vmpire::service_user::become_service_user()?;
    let db = vmpire::db::open(&config.database())?;
    match rest.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["add", name] => {
            let p = new_password()?;
            accounts::add_user(&db, name, &p, Level::Admin)?;
            println!("added administrator {name}");
        }
        ["passwd", name] => {
            let p = new_password()?;
            accounts::set_password(&db, name, &p)?;
            println!("changed the password of {name}");
        }
        ["remove", name] => {
            accounts::remove_user(&db, name)?;
            println!("removed {name}");
        }
        ["list"] => {
            for u in accounts::list_users(&db)? {
                println!("{}\t{}", u.username, u.level.as_str());
            }
        }
        _ => {
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
    }
    Ok(())
}

fn new_password() -> Result<String> {
    if !std::io::stdin().is_terminal() {
        let mut line = String::new();
        std::io::stdin().lock().read_line(&mut line)?;
        return Ok(line.trim_end_matches(['\n', '\r']).to_string());
    }
    let a = read_hidden("New password: ")?;
    let b = read_hidden("Again: ")?;
    if a != b {
        bail!("the passwords do not match");
    }
    Ok(a)
}

/// Reads a line from the terminal without showing it.
fn read_hidden(prompt: &str) -> Result<String> {
    print!("{prompt}");
    std::io::stdout().flush()?;
    let fd = 0;
    let mut old: libc::termios = unsafe { std::mem::zeroed() };
    let have = unsafe { libc::tcgetattr(fd, &mut old) } == 0;
    if have {
        let mut t = old;
        t.c_lflag &= !libc::ECHO;
        unsafe { libc::tcsetattr(fd, libc::TCSANOW, &t) };
    }
    let mut line = String::new();
    let r = std::io::stdin().lock().read_line(&mut line);
    if have {
        unsafe { libc::tcsetattr(fd, libc::TCSANOW, &old) };
    }
    println!();
    r?;
    Ok(line.trim_end_matches(['\n', '\r']).to_string())
}
