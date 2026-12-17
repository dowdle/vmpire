//! vmpire-admin: manage VMpire accounts from the command line.

use anyhow::{Result, bail};
use std::io::{BufRead, IsTerminal, Write};
use std::path::PathBuf;
use vmpire::accounts::{self, Level};
use rusqlite::Connection;
use vmpire::groups;
use vmpire::config::Config;
use vmpire::log;

const USAGE: &str = "usage: vmpire-admin [--config FILE] COMMAND
commands:
  add NAME [--user] [--can-create]
                       create an account (asks for a password): an
                       administrator, or with --user an ordinary user
                       (--can-create: one who may create VMs)
  passwd NAME          set a new password (ends that user's sessions)
  level NAME admin|user
                       change an account's level
  can-create NAME yes|no
                       allow or stop a user creating VMs
  remove NAME          delete an account
  list                 list accounts
  groups               list groups and their members
  group add NAME       make a group
  group remove NAME    delete a group (its members keep their accounts)
  group join GROUP USER
  group leave GROUP USER
                       put a user in a group, or take them out
  storage              list the storage locations
  storage add NAME FOLDER
                       keep VM disks in FOLDER too (empty or new, on a disk
                       that is mounted already); needs root
  --help, --version    show this, or the version
The password is read from the terminal, or from standard input if it is not one.
The last administrator cannot be removed or made a user.";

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
    let words: Vec<&str> = rest.iter().map(String::as_str).collect();
    // (before the database: these work for anyone, anywhere)
    match words.as_slice() {
        ["--help" | "-h" | "help"] => {
            println!("{USAGE}");
            return Ok(());
        }
        ["--version"] => {
            println!("vmpire-admin {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        [] => {
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
        _ => {}
    }
    let config = Config::load(&config_path)?;
    if let ["storage", "add", name, folder] = words.as_slice() {
        return vmpire::storage_setup::add(&config, &config_path, name, folder);
    }
    // (add's own second half)
    if let ["storage", "register", name, folder, mount] = words.as_slice() {
        return vmpire::storage_setup::register(&config, name, folder, mount);
    }
    // as root: work as vmpired's user, so the database stays the service's
    vmpire::service_user::become_service_user()?;
    let db = vmpire::db::open(&config.database())?;
    let r = command(&db, &words);
    // (what only looks is not logged)
    if let Some((kind, what, object)) = change(&words) {
        let e = log::Entry {
            user: log::shell_user(),
            address: "vmpire-admin".into(),
            kind: kind.into(),
            what: what.into(),
            object,
            ok: r.is_ok(),
            detail: r.as_ref().map_or_else(|e| format!("{e:#}"), String::clone),
            ..Default::default()
        };
        log::write(&db, &e, log::to_syslog);
    }
    let said = r?;
    if !said.is_empty() {
        println!("{said}");
    }
    Ok(())
}

/// What a command changes, for the activity log.
fn change(words: &[&str]) -> Option<(&'static str, &'static str, String)> {
    let (kind, what, object) = match words {
        ["add", name, ..] => ("account", "Add user", name),
        ["level", name, _] => ("account", "Change level", name),
        ["can-create", name, _] => ("account", "Change right to create VMs", name),
        ["passwd", name] => ("account", "Set password", name),
        ["remove", name] => ("account", "Remove user", name),
        ["group", "add", name] => ("group", "Add group", name),
        ["group", "remove", name] => ("group", "Remove group", name),
        ["group", "join", name, _] => ("group", "Add to group", name),
        ["group", "leave", name, _] => ("group", "Take out of group", name),
        _ => return None,
    };
    Some((kind, what, object.to_string()))
}

/// Does what is asked, and says what was done.
fn command(db: &Connection, words: &[&str]) -> Result<String> {
    match words {
        ["add", name, flags @ ..] => {
            let mut level = Level::Admin;
            let mut can_create = false;
            for f in flags {
                match *f {
                    "--user" => level = Level::User,
                    "--can-create" => can_create = true,
                    _ => {
                        eprintln!("{USAGE}");
                        std::process::exit(2);
                    }
                }
            }
            if !accounts::valid_username(name) {
                bail!("user names may use letters, digits and . _ - @ (up to 64)");
            }
            let p = new_password()?;
            accounts::add_user(db, name, &p, level, can_create)?;
            return Ok(format!("added {} {name}", level.label().to_lowercase()));
        }
        ["level", name, level] => {
            let Some(l) = Level::parse(level) else { bail!("the level is admin or user") };
            accounts::set_level(db, name, l)?;
            return Ok(format!("{name} is now {}", if l == Level::Admin { "an administrator" } else { "a user" }));
        }
        ["can-create", name, yn @ ("yes" | "no")] => {
            accounts::set_can_create(db, name, *yn == "yes")?;
            let u = accounts::get_user(db, name)?;
            return Ok(if u.is_admin() {
                format!("{name} is an administrator and may create VMs anyway")
            } else {
                format!("{name} {} create VMs", if u.can_create { "may" } else { "may not" })
            });
        }
        ["passwd", name] => {
            let p = new_password()?;
            accounts::set_password(db, name, &p)?;
            return Ok(format!("changed the password of {name}"));
        }
        ["remove", name] => {
            accounts::remove_user(db, name)?;
            return Ok(format!("removed {name}"));
        }
        ["groups"] => {
            for g in groups::list_groups(db)? {
                println!("{}: {}", g.name, if g.members.is_empty() { "(no members)".to_string() } else { g.members.join(", ") });
            }
        }
        ["group", "add", name] => {
            groups::add_group(db, name)?;
            return Ok(format!("added the group {name}"));
        }
        ["group", "remove", name] => {
            groups::remove_group(db, name)?;
            return Ok(format!("removed the group {name}"));
        }
        ["group", "join", group, user] => {
            groups::add_member(db, group, user)?;
            return Ok(format!("added {user} to {group}"));
        }
        ["group", "leave", group, user] => {
            groups::remove_member(db, group, user)?;
            return Ok(format!("took {user} out of {group}"));
        }
        ["storage"] => {
            for l in vmpire::storage::list(db)? {
                let state = match (l.check(), l.space()) {
                    (Err(e), _) => format!("{e:#}"),
                    (_, Some(s)) => format!("{} free of {}", s.free_label(), s.total_label()),
                    _ => String::new(),
                };
                let mut notes = Vec::new();
                if l.is_default {
                    notes.push("default");
                }
                if !l.for_users {
                    notes.push("administrators only");
                }
                println!("{}: {} ({state}){}", l.name, l.folder, notes.iter().map(|n| format!(", {n}")).collect::<String>());
            }
        }
        ["list"] => {
            let users = accounts::list_users(db)?;
            let w = users.iter().map(|u| u.username.len()).max().unwrap_or(4).max(4);
            println!("{:w$}  {:6}  {:10}  CREATED", "NAME", "LEVEL", "CREATE VMS");
            for u in users {
                let create = if u.may_create() { "yes" } else { "no" };
                println!("{:w$}  {:6}  {:10}  {}", u.username, u.level.as_str(), create, u.created());
            }
        }
        _ => {
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
    }
    Ok(String::new())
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
