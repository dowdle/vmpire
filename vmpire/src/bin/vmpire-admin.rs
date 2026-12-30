//! vmpire-admin: manage VMpire accounts from the command line.

use anyhow::{Result, bail};
use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use vmpire::accounts::{self, Level};
use rusqlite::Connection;
use vmpire::groups;
use vmpire::config::Config;
use vmpire::log;

const USAGE: &str = "usage: vmpire-admin [--config FILE] COMMAND
commands:
  add NAME [--user] [--can-create] [--host]
                       create an account (asks for a password): an
                       administrator, or with --user an ordinary user
                       (--can-create: one who may create VMs; --host: one
                       who logs in with their password on this host)
  passwd NAME          set a new password (ends that user's sessions)
  host-login NAME yes|no
                       have a user log in with their password on this host,
                       or with one of VMpire's (set it with passwd)
  test-login NAME      ask for a password and tell whether this host takes
                       it for VMpire; changes nothing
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
  update               tell whether a newer package of VMpire is on GitHub
  update --download [FOLDER]
                       download it into FOLDER (here if none is given), and
                       show how to install it; installs nothing
  --help, --version    show this, or the version
The password is read from the terminal, or from standard input if it is not one.
The last administrator with a VMpire password cannot be removed or made a user.";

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
        ["update"] => return vmpire::update::run(None),
        ["update", "--download"] => return vmpire::update::run(Some(Path::new("."))),
        ["update", "--download", folder] if !folder.starts_with('-') => return vmpire::update::run(Some(Path::new(folder))),
        [] | ["update", ..] => {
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
    if let ["test-login", name] = words.as_slice() {
        return test_login(&db, &config, name);
    }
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
        ["host-login", name, _] => ("account", "Change how a user logs in", name),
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
            let mut host = false;
            for f in flags {
                match *f {
                    "--user" => level = Level::User,
                    "--can-create" => can_create = true,
                    "--host" => host = true,
                    _ => {
                        eprintln!("{USAGE}");
                        std::process::exit(2);
                    }
                }
            }
            if !accounts::valid_username(name) {
                bail!("user names may use letters, digits and . _ - @ (up to 64)");
            }
            if host {
                accounts::add_host_user(db, name, level, can_create)?;
                return Ok(format!("added {} {name}, who logs in with the password of this host's user {name}{}", level.label().to_lowercase(), stranger(name)));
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
        ["host-login", name, yn @ ("yes" | "no")] => {
            accounts::set_host_login(db, name, *yn == "yes")?;
            return Ok(if *yn == "yes" { format!("{name} logs in with the password of this host's user {name}{}", stranger(name)) } else { format!("{name} no longer logs in with this host's password; set one: vmpire-admin passwd {name}") });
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
            println!("{:w$}  {:6}  {:10}  {:10}  LOGIN", "NAME", "LEVEL", "CREATE VMS", "CREATED");
            let without = accounts::without_password(db)?;
            for u in users {
                let create = if u.may_create() { "yes" } else { "no" };
                let login = if u.host { "host" } else if without.contains(&u.id) { "none yet" } else { "VMpire" };
                println!("{:w$}  {:6}  {:10}  {:10}  {login}", u.username, u.level.as_str(), create, u.created());
            }
        }
        _ => {
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
    }
    Ok(String::new())
}

/// What to add if this host has no such user.
fn stranger(name: &str) -> &'static str {
    if vmpire::host::uid(name).is_some() { "" } else { "\n(this host knows no such user now: names must be as whoami shows them)" }
}

/// Asks the host as the web service does, step by step.
fn test_login(db: &Connection, config: &Config, name: &str) -> Result<()> {
    use vmpire::host::{Answer, HostLogins};
    let Some(service) = &config.host_logins else { bail!("host logins are turned off: set host_logins in vmpire.conf") };
    println!("PAM service: {service}");
    match vmpire::host::uid(name) {
        Some(n) => println!("user on this host: {name}, number {n}"),
        None => println!("user on this host: none called {name}; names must be as whoami shows them"),
    }
    match accounts::who(db, name) {
        Some(u) if u.host => println!("VMpire account: {}, logs in with the host's password", u.username),
        Some(u) => println!("VMpire account: {}, logs in with a VMpire password (change it: vmpire-admin host-login {} yes)", u.username, u.username),
        None => println!("VMpire account: none yet (make one: vmpire-admin add {name} --user --host)"),
    }
    let p = if std::io::stdin().is_terminal() { read_hidden("Password on this host: ")? } else { read_line()? };
    match (HostLogins { on: true, socket: config.login_socket.clone() }).ask(name, &p, "localhost") {
        Answer::Yes => println!("The host takes this password."),
        Answer::Wrong => bail!("the host says: wrong user name or password"),
        Answer::Refused => bail!("the password is right, but the host does not let this account in for {service}; see: journalctl -t vmpire-login"),
        Answer::Expired => bail!("the password is right, but has expired"),
        Answer::Failed(e) => bail!("no answer: {e}"),
    }
    Ok(())
}

fn read_line() -> Result<String> {
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    Ok(line.trim_end_matches(['\n', '\r']).to_string())
}

fn new_password() -> Result<String> {
    if !std::io::stdin().is_terminal() {
        return read_line();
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
