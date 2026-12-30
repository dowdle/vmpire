//! People from a list: a CSV file that gives each person a VM of a pool
//! whose VMs each belong to one person, with the accounts that are missing
//! and a starting password inside each VM. First a plan is made, which is
//! shown; nothing is changed before it is agreed to. The passwords are held
//! in memory until then, and never kept.

use crate::accounts;
use crate::customize::Person;
use crate::helper::Secret;
use crate::pools::{Place, Pool};
use crate::profiles;
use anyhow::{Result, anyhow, bail};
use rusqlite::{Connection, params};
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const MAX_FILE: usize = 1024 * 1024;
const MAX_ROWS: usize = 1000;

/// One person, as the file has them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Row {
    /// The line of the file it starts on.
    pub line: usize,
    pub username: String,
    pub full_name: String,
    pub email: String,
    pub number: String,
    /// For root, or whom the pool names, in the VM.
    pub password: Option<Secret>,
    /// For a user of their own, which is made in the VM.
    pub user_password: Option<Secret>,
    /// As it is written; that user may use sudo.
    pub sudo: String,
}

impl Row {
    fn has_password(&self) -> bool {
        self.password.is_some() || self.user_password.is_some()
    }
    /// None: neither yes nor no.
    fn may_sudo(&self) -> Option<bool> {
        match self.sudo.to_lowercase().as_str() {
            "yes" | "y" | "true" | "1" | "x" => Some(true),
            "" | "no" | "n" | "false" | "0" => Some(false),
            _ => None,
        }
    }
    /// The user of their own, if they get one.
    pub fn person(&self) -> Option<Result<Person>> {
        self.user_password.clone().map(|p| Person::new(&self.username, &self.full_name, p, self.may_sudo() == Some(true)))
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct List {
    pub rows: Vec<Row>,
    /// Columns that mean nothing to VMpire.
    pub ignored: Vec<String>,
}

/// The file's text, whatever the spreadsheet saved it as.
fn text(bytes: &[u8]) -> Result<String> {
    let wide = |b: &[u8], f: fn([u8; 2]) -> u16| String::from_utf16_lossy(&b[2..].chunks_exact(2).map(|c| f([c[0], c[1]])).collect::<Vec<_>>());
    let t = if bytes.starts_with(&[0xff, 0xfe]) {
        wide(bytes, u16::from_le_bytes)
    } else if bytes.starts_with(&[0xfe, 0xff]) {
        wide(bytes, u16::from_be_bytes)
    } else {
        match std::str::from_utf8(bytes) {
            Ok(t) => t.trim_start_matches('\u{feff}').to_string(),
            // (older Windows programs: Latin-1)
            Err(_) => bytes.iter().map(|b| *b as char).collect(),
        }
    };
    if bytes.starts_with(b"PK") || t.contains('\0') {
        bail!("that is not a CSV file; save the spreadsheet as CSV first");
    }
    Ok(t)
}

/// The fields of each record, and the line it starts on (RFC 4180: fields in
/// double quotes may hold separators, new lines, and doubled quotes).
fn records(t: &str, sep: char) -> Result<Vec<(usize, Vec<String>)>> {
    let t = t.replace("\r\n", "\n").replace('\r', "\n");
    let (mut out, mut rec, mut field) = (Vec::new(), Vec::new(), String::new());
    let (mut line, mut start, mut quoted, mut closed) = (1, 1, false, false);
    let mut it = t.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\n' {
            line += 1;
        }
        if quoted {
            match c {
                '"' if it.peek() == Some(&'"') => {
                    it.next();
                    field.push('"');
                }
                '"' => (quoted, closed) = (false, true),
                c => field.push(c),
            }
        } else if c == sep || c == '\n' {
            rec.push(std::mem::take(&mut field));
            closed = false;
            if c == '\n' {
                out.push((start, std::mem::take(&mut rec)));
                start = line;
            }
        } else if c == '"' && field.trim().is_empty() && !closed {
            field.clear();
            quoted = true;
        } else if !closed {
            field.push(c);
        } else if !c.is_whitespace() {
            bail!("line {line}: there is text after a closing quote");
        }
    }
    if quoted {
        bail!("line {start}: a quote is not closed");
    }
    if !field.is_empty() || closed || !rec.is_empty() {
        rec.push(field);
        out.push((start, rec));
    }
    out.retain(|r| r.1.iter().any(|f| !f.trim().is_empty()));
    Ok(out)
}

#[derive(Clone, Copy, PartialEq)]
enum Column {
    Username,
    FullName,
    FirstName,
    LastName,
    Email,
    Number,
    Password,
    UserPassword,
    Sudo,
}

fn column(head: &str) -> Option<Column> {
    let h: String = head.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
    Some(match h.as_str() {
        "username" | "user" | "login" | "loginname" | "netid" | "account" => Column::Username,
        "fullname" | "name" | "displayname" => Column::FullName,
        "firstname" | "givenname" => Column::FirstName,
        "lastname" | "surname" | "familyname" => Column::LastName,
        "email" | "emailaddress" | "mail" => Column::Email,
        "vmnumber" | "vm" | "number" => Column::Number,
        "password" | "startingpassword" => Column::Password,
        "userpassword" | "ownpassword" => Column::UserPassword,
        "sudo" | "maysudo" => Column::Sudo,
        _ => return None,
    })
}

pub fn parse(bytes: &[u8]) -> Result<List> {
    let t = text(bytes)?;
    let first = t.lines().find(|l| !l.trim().is_empty()).ok_or_else(|| anyhow!("the file is empty"))?;
    // (the separator that the headings have most of; a comma if none)
    let sep = [',', ';', '\t'].into_iter().rev().max_by_key(|s| first.matches(*s).count()).unwrap_or(',');
    let mut recs = records(&t, sep)?.into_iter();
    let head = recs.next().ok_or_else(|| anyhow!("the file is empty"))?.1;
    let cols: Vec<Option<Column>> = head.iter().map(|h| column(h)).collect();
    if !cols.contains(&Some(Column::Username)) {
        bail!("no column is headed username. The first line must name the columns, such as: username,full_name,email,vm_number,password");
    }
    for (i, c) in cols.iter().enumerate() {
        if c.is_some() && cols[..i].contains(c) {
            bail!("two columns mean the same: one is headed {}", head[i].trim());
        }
    }
    let mut out = List { ignored: head.iter().zip(&cols).filter(|(h, c)| c.is_none() && !h.trim().is_empty()).map(|(h, _)| h.trim().to_string()).collect(), rows: vec![] };
    for (line, rec) in recs {
        if rec.len() > cols.len() && rec[cols.len()..].iter().any(|f| !f.trim().is_empty()) {
            bail!("line {line} has more fields than there are headings: put fields with a \"{}\" in them in double quotes", if sep == '\t' { ' ' } else { sep });
        }
        let get = |c: Column| cols.iter().position(|x| *x == Some(c)).and_then(|i| rec.get(i)).map(|f| f.trim().to_string()).unwrap_or_default();
        let name = get(Column::FullName);
        let full_name = if name.is_empty() { format!("{} {}", get(Column::FirstName), get(Column::LastName)).trim().to_string() } else { name };
        let secret = |c: Column| Some(get(c)).filter(|p| !p.is_empty()).map(Secret);
        out.rows.push(Row { line, username: get(Column::Username), full_name, email: get(Column::Email), number: get(Column::Number), password: secret(Column::Password), user_password: secret(Column::UserPassword), sudo: get(Column::Sudo) });
        if out.rows.len() > MAX_ROWS {
            bail!("a list can have at most {MAX_ROWS} people");
        }
    }
    if out.rows.is_empty() {
        bail!("the file has headings, but nobody is in it");
    }
    Ok(out)
}

/// Whose starting passwords are put in, which resets their VMs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Passwords {
    /// Of people who get a VM by this list.
    New,
    /// Of everyone in it.
    All,
    /// Nobody's.
    Nobody,
}

impl Passwords {
    pub fn parse(s: &str) -> Option<Passwords> {
        match s {
            "new" => Some(Passwords::New),
            "all" => Some(Passwords::All),
            "nobody" => Some(Passwords::Nobody),
            _ => None,
        }
    }
}

/// An account there is.
#[derive(Debug, Clone, PartialEq)]
pub struct Account {
    pub name: String,
    pub admin: bool,
}

/// How things are when the plan is made.
#[derive(Debug, Clone, Default)]
pub struct Facts {
    pub places: Vec<Place>,
    /// By name, in lower case.
    pub accounts: HashMap<String, Account>,
    /// Numbers of VMs that are not shut off, and that are gone from libvirt.
    pub running: HashSet<u32>,
    pub missing: HashSet<u32>,
    /// Whom the pool's guest settings give a password.
    pub guest_user: Option<String>,
    /// The template has cloud-init, which makes the users itself.
    pub cloud: bool,
    /// Who is to log in with the host's password, but is not known there:
    /// names in lower case.
    pub strangers: HashSet<String>,
}

/// What is done for one person.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Line {
    pub line: usize,
    pub username: String,
    pub full_name: String,
    pub email: String,
    /// The account is made.
    pub new: bool,
    pub number: Option<u32>,
    /// The VM is theirs already.
    pub had: bool,
    /// The VM is reset, and their starting password put in.
    pub password: bool,
    /// One for root, or whom the pool names, is among them.
    pub for_root: bool,
    /// Whose passwords, in words.
    pub puts: String,
    pub errors: Vec<String>,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Plan {
    pub lines: Vec<Line>,
    /// What is wrong with the list as a whole.
    pub problems: Vec<String>,
    /// Who has a VM but is not in the list, and its number.
    pub others: Vec<(String, u32)>,
}

impl Plan {
    pub fn ok(&self) -> bool {
        self.problems.is_empty() && self.lines.iter().all(|l| l.errors.is_empty())
    }
    pub fn errors(&self) -> usize {
        self.lines.iter().filter(|l| !l.errors.is_empty()).count()
    }
    /// Nobody's VM gets a password for root, though some are reset.
    pub fn only_own(&self) -> bool {
        self.resets() > 0 && !self.lines.iter().any(|l| l.for_root)
    }
    pub fn accounts(&self) -> usize {
        self.lines.iter().filter(|l| l.new).count()
    }
    pub fn given(&self) -> usize {
        self.lines.iter().filter(|l| !l.had && l.number.is_some()).count()
    }
    pub fn resets(&self) -> usize {
        self.lines.iter().filter(|l| l.password).count()
    }
    /// VMs that people had already and that are reset: their work goes.
    pub fn lost(&self) -> usize {
        self.lines.iter().filter(|l| l.password && l.had).count()
    }
}

/// The length that most passwords have, if most have one.
fn usual_length(list: &List, of: fn(&Row) -> Option<&Secret>) -> Option<usize> {
    let lens: Vec<usize> = list.rows.iter().filter_map(of).map(|p| p.0.chars().count()).collect();
    lens.iter().copied().find(|n| lens.iter().filter(|x| *x == n).count() * 2 > lens.len())
}

pub fn plan(p: &Pool, list: &List, f: &Facts, passwords: Passwords) -> Plan {
    let mut out = Plan::default();
    let kinds: [fn(&Row) -> Option<&Secret>; 2] = [|r| r.password.as_ref(), |r| r.user_password.as_ref()];
    let usual = kinds.map(|of| usual_length(list, of));
    let some_have = list.rows.iter().any(Row::has_password);
    let mut names: HashMap<String, usize> = HashMap::new();
    let mut taken: HashMap<u32, usize> = HashMap::new();
    for r in &list.rows {
        let k = r.username.to_lowercase();
        let account = f.accounts.get(&k);
        let mut l = Line { line: r.line, username: account.map_or(r.username.clone(), |a| a.name.clone()), full_name: r.full_name.clone(), email: r.email.clone(), new: account.is_none(), ..Default::default() };
        if r.username.is_empty() {
            l.errors.push("no user name".into());
        } else if !accounts::valid_username(&r.username) {
            l.errors.push("user names may use letters, digits and . _ - @ (up to 64)".into());
        } else if let Some(first) = names.insert(k, r.line) {
            l.errors.push(format!("is on line {first} already"));
        }
        if account.is_some_and(|a| a.admin) {
            l.errors.push("is an administrator, who has every VM already".into());
        }
        if let Err(e) = profiles::check_details(&r.full_name, &r.email) {
            l.errors.push(format!("{e:#}"));
        }
        if l.errors.is_empty() && f.strangers.contains(&r.username.to_lowercase()) {
            l.notes.push("the host knows no such user: names must be as whoami shows them there".into());
        }
        let mine = f.places.iter().find(|x| x.owner.as_deref().is_some_and(|o| o.eq_ignore_ascii_case(&r.username)));
        let wanted = match r.number.as_str() {
            "" => None,
            n => match n.strip_prefix(&format!("{}-", p.name)).unwrap_or(n).parse::<u32>() {
                Ok(n) => Some(n),
                Err(_) => {
                    l.errors.push(format!("{n} is not the number of a VM"));
                    None
                }
            },
        };
        if let Some(x) = mine {
            l.had = true;
            l.number = Some(x.number);
            if let Some(n) = wanted.filter(|n| *n != x.number) {
                l.errors.push(format!("has {} already, not {}: take that back first", p.vm_name(x.number), p.vm_name(n)));
            }
        } else if let Some(n) = wanted {
            l.number = Some(n);
            match f.places.iter().find(|x| x.number == n) {
                Some(x) if !f.missing.contains(&n) => {
                    if let Some(o) = &x.owner {
                        l.errors.push(format!("{} belongs to {o}", p.vm_name(n)));
                    }
                }
                _ => l.errors.push(format!("there is no {}", p.vm_name(n))),
            }
            if let Some(first) = taken.insert(n, r.line) {
                l.errors.push(format!("{} is on line {first} already", p.vm_name(n)));
            }
        }
        out.lines.push(l);
    }
    // the next free ones, for the others; when none is left, those that
    // somebody had, for people whose password resets the VM
    let there = |x: &&Place| x.owner.is_none() && !f.missing.contains(&x.number) && !taken.contains_key(&x.number);
    let mut fresh = f.places.iter().filter(there).filter(|x| x.is_fresh()).map(|x| x.number);
    let mut used = f.places.iter().filter(there).filter(|x| !x.is_fresh()).map(|x| x.number);
    let mut without = Vec::new();
    for (l, r) in out.lines.iter_mut().zip(&list.rows).filter(|(l, _)| l.number.is_none()) {
        // (a wrong number is an error of its own)
        if !r.number.is_empty() {
            continue;
        }
        let reset = r.has_password() && passwords != Passwords::Nobody;
        l.number = fresh.next().or_else(|| if reset { used.next() } else { None });
        if l.number.is_none() {
            without.push(l.username.as_str());
        }
    }
    let short = without.len();
    if short > 0 {
        let used = used.count();
        let more = if used > 0 { format!(" ({used} that somebody had must be reset first, or be given with a starting password)") } else { String::new() };
        let owned = f.places.iter().filter(|x| x.owner.is_some()).count();
        let all = if owned > 0 && owned == f.places.len() { format!("All {owned} VMs of {} belong to someone. ", p.name) } else { String::new() };
        let who = match without.as_slice() {
            [a] => format!("{a} has"),
            [a, b] => format!("{a} and {b} have"),
            [a, b, c] => format!("{a}, {b} and {c} have"),
            [a, b, ..] => format!("{a}, {b} and {} others have", short - 2),
            [] => String::new(),
        };
        let needed = if short == 1 { "1 more free VM is needed".to_string() } else { format!("{short} more free VMs are needed") };
        let mut says = format!("{all}{who} no VM in this pool yet, and each person in a list gets a VM of their own: {needed}{more}. Add VMs under Size on the pool's page first.");
        if owned > 0 && list.rows.iter().any(|r| r.user_password.is_some()) {
            says += " A list cannot add a second person to a VM that belongs to someone: log in to that VM and make the user there.";
        }
        out.problems.push(says);
    }
    for (l, r) in out.lines.iter_mut().zip(&list.rows) {
        let Some(n) = l.number else { continue };
        let vm = p.vm_name(n);
        l.password = r.has_password() && match passwords {
            Passwords::New => !l.had,
            Passwords::All => true,
            Passwords::Nobody => false,
        };
        if l.password {
            l.for_root = r.password.is_some();
            let mut puts = Vec::new();
            if let (Some(_), Some(u)) = (&r.password, &f.guest_user) {
                puts.push(format!("for {u}"));
            }
            match r.person() {
                Some(Ok(who)) => {
                    puts.push(format!("for a new user {}{}", who.name, if who.sudo { ", with sudo" } else { "" }));
                    if f.guest_user.as_ref().is_some_and(|u| *u == who.name) && r.password.is_some() {
                        l.errors.push(format!("has two passwords for {}: the pool's guest settings name that user too", who.name));
                    }
                }
                Some(Err(e)) if l.errors.is_empty() => l.errors.push(format!("{e:#}")),
                _ => {}
            }
            l.puts = puts.join(", and ");
            match r.may_sudo() {
                None => l.errors.push(format!("sudo is yes or no, not {}", r.sudo)),
                Some(true) if r.user_password.is_none() => l.notes.push("sudo is for a user of their own: that needs a user_password".into()),
                _ => {}
            }
            for s in kinds.iter().filter_map(|of| of(r)) {
                if let Err(e) = crate::customize::check_password(&s.0) {
                    l.errors.push(format!("{e:#}"));
                }
            }
            if f.missing.contains(&n) && l.had {
                l.errors.push(format!("{vm} is missing from libvirt"));
            }
            if f.running.contains(&n) {
                l.errors.push(format!("{vm} runs: shut it down first, to put the password in"));
            }
            for (of, usual) in kinds.iter().zip(usual) {
                if let (Some(s), Some(u)) = (of(r), usual) && s.0.chars().count() < u {
                    l.notes.push(format!("the password has {} characters, most have {u}: did a spreadsheet drop leading zeros?", s.0.chars().count()));
                }
            }
        } else if !r.has_password() && some_have && passwords != Passwords::Nobody && (!l.had || passwords == Passwords::All) {
            l.notes.push("has no starting password in the list".into());
        }
        if !l.had && let Some(who) = f.places.iter().find(|x| x.number == n).and_then(|x| x.used_by.as_ref()) {
            l.notes.push(if l.password { format!("{who} had {vm}: the reset removes their files") } else { format!("{vm} still has {who}'s files") });
        }
    }
    if f.cloud && out.lines.iter().zip(&list.rows).any(|(l, r)| l.password && r.user_password.is_some()) {
        out.problems.push("the template has cloud-init, which makes the user in each VM itself: a user for each person needs a template without it".into());
    } else if f.cloud && out.resets() > 0 && f.guest_user.is_none() {
        out.problems.push("the template has cloud-init, which makes the user in each VM: on the pool's page, under Guest settings, tick \"Set up the guests\" and \"Ask for this user's password each time\", and name that user (not root)".into());
    } else if out.resets() > 0 && f.guest_user.is_none() {
        out.problems.push("the starting passwords cannot be put in: that works only in Linux VMs. Choose \"do not put any in\"".into());
    }
    out.others = f.places.iter().filter_map(|x| x.owner.clone().map(|o| (o, x.number))).filter(|(o, _)| !names.contains_key(&o.to_lowercase())).collect();
    out
}

/// Makes the accounts and gives out the VMs: all of it, or nothing. `webs`:
/// password hashes by name, for those who get one for VMpire's pages.
/// `host`: accounts without a password log in with the host's.
pub fn apply(db: &Connection, p: &Pool, plan: &Plan, webs: &HashMap<String, String>, host: bool) -> Result<()> {
    if !plan.ok() {
        bail!("the list has errors; nothing was changed");
    }
    let tx = db.unchecked_transaction()?;
    let without = accounts::without_password(&tx)?;
    for l in &plan.lines {
        if l.new {
            accounts::add_user_hashed(&tx, &l.username, webs.get(&l.username).map(String::as_str))?;
        }
        let u = accounts::get_user(&tx, &l.username)?;
        if !l.new && let Some(h) = webs.get(&u.username) {
            accounts::give_first_password(&tx, u.id, h)?;
        }
        if host && (l.new || without.contains(&u.id)) {
            accounts::set_host_login(&tx, &u.username, true)?;
        }
        // (what they have in their profile stays)
        let had = profiles::get(&tx, u.id)?;
        let pick = |old: &str, new: &str| if old.is_empty() { new.to_string() } else { old.to_string() };
        let (name, email) = (pick(&had.full_name, &l.full_name), pick(&had.email, &l.email));
        if (&name, &email) != (&had.full_name, &had.email) {
            profiles::set_details(&tx, u.id, &name, &email, &had.about)?;
        }
        if !l.had {
            let n = l.number.ok_or_else(|| anyhow!("no VM for {}", l.username))?;
            let k = tx.execute("UPDATE pool_vms SET owner = ?3, used_by = ?4 WHERE pool_id = ?1 AND number = ?2 AND owner IS NULL", params![p.id, n, u.id, u.username])?;
            if k != 1 {
                bail!("{} was given to someone else meanwhile; nothing was changed", p.vm_name(n));
            }
        }
    }
    tx.commit()?;
    Ok(())
}

// ---- between the preview and the go-ahead ----

/// What opens VMpire's pages to people who have no password for them yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Web {
    /// Their password on the host.
    Host,
    /// A random one, shown once.
    Random,
    /// Nothing, until an administrator sets a password.
    Nothing,
}

impl Web {
    pub fn parse(s: &str) -> Option<Web> {
        match s {
            "host" => Some(Web::Host),
            "random" => Some(Web::Random),
            "nothing" => Some(Web::Nothing),
            _ => None,
        }
    }
}

/// What to do with a list.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Wish {
    pub passwords: Passwords,
    /// How accounts without a password get in to VMpire's own pages.
    pub web: Web,
    /// Their VMs are started when done.
    pub start: bool,
}

#[derive(Debug, Clone)]
pub struct Held {
    token: String,
    user: i64,
    pool: String,
    at: Instant,
    pub list: List,
    pub wish: Wish,
    /// As it was shown.
    pub plan: Plan,
}

const HOLD: Duration = Duration::from_secs(15 * 60);

/// Lists that were previewed, one for each administrator.
#[derive(Default)]
pub struct Waiting(Mutex<Vec<Held>>);

impl Waiting {
    /// Returns what names it.
    pub fn put(&self, user: i64, pool: &str, list: List, wish: Wish, plan: Plan) -> String {
        let token = accounts::random_token();
        let mut g = self.0.lock().unwrap_or_else(|p| p.into_inner());
        g.retain(|h| h.user != user && h.at.elapsed() < HOLD);
        g.push(Held { token: token.clone(), user, pool: pool.into(), at: Instant::now(), list, wish, plan });
        token
    }

    /// It is given back once, to the one who put it there.
    pub fn take(&self, user: i64, pool: &str, token: &str) -> Option<Held> {
        let mut g = self.0.lock().unwrap_or_else(|p| p.into_inner());
        g.retain(|h| h.at.elapsed() < HOLD);
        let i = g.iter().position(|h| h.user == user && h.pool == pool && h.token == token)?;
        Some(g.swap_remove(i))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::Level;

    #[test]
    fn files() {
        let l = parse("\u{feff}username,full_name,email,vm_number,password\r\na12b345,Jane Example,jane.example@example.edu,101,01234567\r\n\r\n".as_bytes()).unwrap();
        assert_eq!(l.rows, vec![Row { line: 2, username: "a12b345".into(), full_name: "Jane Example".into(), email: "jane.example@example.edu".into(), number: "101".into(), password: Some(Secret("01234567".into())), ..Default::default() }]);
        assert!(!format!("{l:?}").contains("01234567"), "passwords are not shown");
        // semicolons, quotes, other headings, a column of no use, Latin-1
        let l = parse(b"Last Name;First Name;NetID;Section;Password\n\"O;Neil\";Zo\xeb;z1;2;\"a\"\"b\"\n\"Two\nLines\";X;z2\n").unwrap();
        assert_eq!((l.rows[0].full_name.as_str(), l.rows[0].password.clone()), ("Zoë O;Neil", Some(Secret("a\"b".into()))));
        assert_eq!((l.rows[1].line, l.rows[1].username.as_str(), l.rows[1].password.is_none()), (3, "z2", true));
        assert_eq!(l.ignored, vec!["Section"]);
        let wide: Vec<u8> = [0xff, 0xfe].into_iter().chain("user\tpassword\nann\t0123\n".encode_utf16().flat_map(u16::to_le_bytes)).collect();
        assert_eq!(parse(&wide).unwrap().rows[0].username, "ann");
        assert_eq!(parse(b"username\nann\nbob").unwrap().rows.len(), 2);
        for (bad, why) in [(&b"a12b345,01234567\n"[..], "headed username"), (b"", "empty"), (b"username\n", "nobody"), (b"PK\x03\x04\0", "not a CSV"), (b"username,password\nann,x,y\n", "more fields"), (b"username\n\"ann\n", "not closed"), (b"user,username\na,b\n", "mean the same")] {
            let e = parse(bad).unwrap_err().to_string();
            assert!(e.contains(why), "{why}: {e}");
        }
    }

    #[test]
    fn sample() {
        let l = parse(include_bytes!("../../docs/sample-people-users.csv")).unwrap();
        assert!(l.ignored.is_empty() && l.rows.len() == 5);
        assert!(l.rows.iter().all(|r| r.person().unwrap().is_ok() && r.password.is_none() && r.may_sudo().is_some()));
        let l = parse(include_bytes!("../../docs/sample-people.csv")).unwrap();
        assert!(l.ignored.is_empty());
        let (_db, p) = lab();
        let f = Facts { places: (101..=120).map(|n| place(n, None, None)).collect(), guest_user: Some("root".into()), ..Default::default() };
        let plan = plan(&p, &l, &f, Passwords::New);
        assert!(plan.ok() && plan.lines.iter().all(|l| l.notes.is_empty()));
        assert_eq!((plan.accounts(), plan.given(), plan.resets()), (20, 20, 20));
        assert!(plan.lines.iter().enumerate().all(|(i, l)| l.number == Some(101 + i as u32) && l.username == format!("user{}", i + 1)));
    }

    fn place(number: u32, owner: Option<&str>, used_by: Option<&str>) -> Place {
        Place { number, uuid: format!("u{number}"), owner: owner.map(Into::into), used_by: used_by.map(Into::into) }
    }

    fn lab() -> (Connection, Pool) {
        let db = crate::db::open_memory().unwrap();
        accounts::add_user(&db, "root", "long password 0", Level::Admin, false).unwrap();
        accounts::add_user(&db, "Ann", "long password 1", Level::User, false).unwrap();
        db.execute_batch("INSERT INTO templates (id, name, os, domain_xml, disks, source_vm, created_at) VALUES (1, 't', 'linux', '<domain/>', '', 'v', 0);").unwrap();
        crate::pools::create(&db, "kvm", 1, 1).unwrap();
        crate::pools::set_assigned(&db, "kvm", true).unwrap();
        let id = crate::pools::get(&db, "kvm").unwrap().id;
        for n in 101..=105 {
            crate::pools::add_vm(&db, id, n, &format!("u{n}")).unwrap();
        }
        let p = crate::pools::get(&db, "kvm").unwrap();
        (db, p)
    }

    fn facts(db: &Connection, p: &Pool) -> Facts {
        Facts {
            places: crate::pools::places(db, p.id).unwrap(),
            accounts: accounts::list_users(db).unwrap().into_iter().map(|u| (u.username.to_lowercase(), Account { admin: u.is_admin(), name: u.username })).collect(),
            guest_user: Some("root".into()),
            ..Default::default()
        }
    }

    #[test]
    fn a_class() {
        let (db, p) = lab();
        let l = parse(b"username,full_name,vm,password\nann,Ann A,,01234567\nbob,Bob B,101,12345678\ncleo,,kvm-103,1234567\n").unwrap();
        let f = facts(&db, &p);
        let a = plan(&p, &l, &f, Passwords::New);
        assert!(a.ok(), "{a:?}");
        assert_eq!(a.lines.iter().map(|l| (l.username.as_str(), l.new, l.number, l.password)).collect::<Vec<_>>(), [("Ann", false, Some(102), true), ("bob", true, Some(101), true), ("cleo", true, Some(103), true)]);
        assert!(a.lines[0].notes.is_empty() && a.lines[2].notes[0].contains("leading zeros"), "{a:?}");
        let webs = HashMap::from([("bob".to_string(), accounts::hash_password("web password").unwrap())]);
        apply(&db, &p, &a, &webs, false).unwrap();
        let f = facts(&db, &p);
        assert_eq!(f.places[1].owner.as_deref(), Some("Ann"));
        assert_eq!(profiles::get(&db, accounts::get_user(&db, "ann").unwrap().id).unwrap().full_name, "Ann A");
        assert!(accounts::login(&db, "bob", "web password").unwrap().is_some());
        // the VM's starting password, or none, opens nothing here
        for pw in ["1234567", "", "!"] {
            assert!(accounts::login(&db, "cleo", pw).unwrap().is_none());
        }
        assert_eq!(accounts::without_password(&db).unwrap().len(), 1);

        // who has none gets one later, who has one keeps it
        for u in ["cleo", "bob"] {
            accounts::give_first_password(&db, accounts::get_user(&db, u).unwrap().id, &accounts::hash_password("another one").unwrap()).unwrap();
        }
        assert!(accounts::login(&db, "cleo", "another one").unwrap().is_some() && accounts::login(&db, "bob", "another one").unwrap().is_none());

        // with the host's passwords: for who has none here, and nobody else
        let mut f = facts(&db, &p);
        f.strangers.insert("eve@x.org".into());
        let h = plan(&p, &parse(b"username\nbob\neve@x.org\n").unwrap(), &f, Passwords::New);
        assert!(h.ok() && h.lines[0].notes.is_empty() && h.lines[1].notes[0].contains("whoami"));
        apply(&db, &p, &h, &HashMap::new(), true).unwrap();
        assert!(accounts::get_user(&db, "eve@x.org").unwrap().host && !accounts::get_user(&db, "bob").unwrap().host);
        crate::pools::take_back(&db, &p, 104).unwrap();
        accounts::remove_user(&db, "eve@x.org").unwrap();
        crate::pools::was_reset(&db, "u104").unwrap();
        let f = facts(&db, &p);

        // a newer list: only the new person's VM is touched
        let l = parse(b"username,password\nANN,01234567\ndan,22345678\n").unwrap();
        let b = plan(&p, &l, &f, Passwords::New);
        assert!(b.ok());
        assert_eq!((b.given(), b.accounts(), b.resets(), b.lost()), (1, 1, 1, 0));
        assert_eq!((b.lines[0].had, b.lines[0].password, b.lines[1].number), (true, false, Some(104)));
        assert_eq!(b.others, vec![("bob".to_string(), 101), ("cleo".to_string(), 103)]);
        // all of them again, after a reset
        let c = plan(&p, &l, &f, Passwords::All);
        assert_eq!((c.resets(), c.lost()), (2, 1));
        assert_eq!(plan(&p, &l, &f, Passwords::Nobody).resets(), 0);
        // the next class: VMs taken back are given out again, as their reset
        // is part of it; without a password they are not
        db.execute_batch("SAVEPOINT s").unwrap();
        crate::pools::take_back_all(&db, &p).unwrap();
        let f2 = facts(&db, &p);
        let next = plan(&p, &parse(b"username,password\nn1,01234567\nn2,01234567\nn3,01234567\n").unwrap(), &f2, Passwords::New);
        assert!(next.ok(), "{next:?}");
        assert_eq!(next.lines.iter().map(|l| l.number.unwrap()).collect::<Vec<_>>(), [104, 105, 101], "those with nobody's files first");
        assert!(next.lines[2].notes[0].contains("removes their files"));
        let next = plan(&p, &parse(b"username\nn1\nn2\nn3\n").unwrap(), &f2, Passwords::New);
        assert!(next.problems[0].contains("3 that somebody had"), "{:?}", next.problems);
        db.execute_batch("ROLLBACK TO s; RELEASE s").unwrap();
        // a plan that no longer fits changes nothing
        crate::pools::assign(&db, &p, crate::access::Kind::User, "bob", None, &[]).unwrap_err();
        db.execute("UPDATE pool_vms SET owner = 1 WHERE number = 104", []).unwrap();
        assert!(apply(&db, &p, &b, &HashMap::new(), false).is_err());
        assert!(accounts::get_user(&db, "dan").is_err(), "nor is the account made");
    }

    #[test]
    fn what_is_wrong() {
        let (db, p) = lab();
        let mut f = facts(&db, &p);
        f.places = vec![place(101, Some("Ann"), Some("Ann")), place(102, None, Some("zed")), place(103, None, None), place(104, None, None)];
        f.running.insert(103);
        f.missing.insert(104);
        let l = parse(b"username,email,vm,password\nann,,102,x\nbob,,101,x\nBOB,,,x\nroot,,,x\nb d,,,x\neve,nonsense,,x\nfay,,9x,x\ngus,,104,x\nhal,,103,x\nida,,103,x\njan,,102,x\n,,,x\n").unwrap();
        let a = plan(&p, &l, &f, Passwords::New);
        assert!(!a.ok());
        for (i, why) in ["take that back", "belongs to Ann", "line 3 already", "administrator", "may use letters", "email", "9x is not", "no kvm-104", "runs: shut", "line 10 already"].iter().enumerate() {
            assert!(a.lines[i].errors.iter().any(|e| e.contains(why)), "{why}: {:?}", a.lines[i]);
        }
        assert!(a.lines[10].errors.is_empty() && a.lines[10].notes[0].contains("removes their files"));
        assert!(a.problems[0].contains("more free VMs"), "{:?}", a.problems);
        // every VM has its person, and a list of users brings more people
        let mut all = facts(&db, &p);
        for x in &mut all.places {
            x.owner = Some(format!("p{}", x.number));
        }
        let n = all.places.len();
        let a = plan(&p, &parse(b"username,user_password\nnew1,01234567\nnew2,01234567\n").unwrap(), &all, Passwords::New);
        assert!(a.problems[0].starts_with(&format!("All {n} VMs of kvm belong to someone. new1 and new2 have no VM")) && a.problems[0].contains("second person"), "{:?}", a.problems);
        let a = plan(&p, &parse(b"username\nnew1\n").unwrap(), &all, Passwords::New);
        assert!(a.problems[0].contains("new1 has no VM") && a.problems[0].contains("1 more free VM is needed") && !a.problems[0].contains("second person"), "{:?}", a.problems);
        assert!(apply(&db, &p, &a, &HashMap::new(), false).is_err());
        f.guest_user = None;
        assert!(plan(&p, &parse(b"user,password\njan,x\n").unwrap(), &Facts { running: HashSet::new(), ..f }, Passwords::New).problems[0].contains("only in Linux"));
    }

    #[test]
    fn a_user_for_each_person() {
        let (db, p) = lab();
        let l = parse(b"username,full_name,user_password,sudo,password\nAnn@x.org,Ann A,first123,yes,rootpw\nbob,,second12,,\ncleo,,,yes,rootpw\ndan,,fourth12,maybe,\n").unwrap();
        let mut f = facts(&db, &p);
        f.guest_user = Some("root".into());
        let a = plan(&p, &l, &f, Passwords::New);
        assert_eq!(a.lines.iter().map(|l| (l.puts.as_str(), l.for_root)).collect::<Vec<_>>(), [("for root, and for a new user ann, with sudo", true), ("for a new user bob", false), ("for root", true), ("for a new user dan", false)]);
        assert!(a.lines[2].notes[0].contains("user_password") && a.lines[3].errors[0].contains("yes or no") && !a.only_own());
        let l = parse(b"username,user_password\nann,first123\n12345,second12\nroot2,x\n").unwrap();
        let a = plan(&p, &l, &f, Passwords::New);
        assert!(a.lines[1].errors[0].contains("name in a VM") && a.lines[2].notes[0].contains("leading zeros") && a.only_own());
        assert!(plan(&p, &l, &f, Passwords::Nobody).ok());
        // cloud-init makes its user itself
        f.cloud = true;
        assert!(plan(&p, &l, &f, Passwords::New).problems[0].contains("without it"));
        f.guest_user = None;
        assert!(plan(&p, &parse(b"username,password\nann,first123\n").unwrap(), &f, Passwords::New).problems[0].contains("not root"));
    }

    #[test]
    fn held() {
        let w = Waiting::default();
        let wish = Wish { passwords: Passwords::New, web: Web::Nothing, start: false };
        let a = w.put(1, "kvm", List::default(), wish, Plan::default());
        assert!(w.take(2, "kvm", &a).is_none() && w.take(1, "lab", &a).is_none());
        assert!(w.take(1, "kvm", &a).is_some());
        assert!(w.take(1, "kvm", &a).is_none(), "once");
    }
}
