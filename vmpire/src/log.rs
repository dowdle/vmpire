//! The activity log: who did what, when and from where. Entries name users
//! and VMs rather than refer to them, so they outlive both. Every entry
//! also goes to the systemd journal.

use crate::db::now;
use anyhow::{Result, anyhow};
use rusqlite::{Connection, OptionalExtension, params};

/// The kinds of entries: how they are kept, and how they are shown.
pub const KINDS: [(&str, &str); 11] = [
    ("login", "Logins"),
    ("vm", "VMs"),
    ("connection", "Consoles and desktops"),
    ("access", "Access to VMs"),
    ("template", "Templates"),
    ("pool", "Pools"),
    ("storage", "Storage"),
    ("iso", "ISO images"),
    ("account", "Accounts"),
    ("group", "Groups"),
    ("service", "VMpire itself"),
];

/// Who VMpire itself is in the log.
pub const SELF: &str = "(VMpire)";
/// A failed login with a name that is no account's. The name itself is not
/// kept: people type passwords there by mistake.
pub const UNKNOWN: &str = "(unknown name)";
/// Failed logins of one name from one address within this many seconds
/// are one entry, counted.
const FOLD: i64 = 600;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Entry {
    pub id: i64,
    pub at: i64,
    pub user: String,
    /// The browser's address, or how else it was done.
    pub address: String,
    pub kind: String,
    pub what: String,
    /// The UUID, if it is about a VM.
    pub vm: Option<String>,
    /// The name of the VM, user, template and so on.
    pub object: String,
    pub detail: String,
    pub ok: bool,
    /// How often, for failed logins.
    pub times: i64,
}

/// One line of plain text, of a sane length.
fn clean(s: &str, max: usize) -> String {
    // (also the characters that turn text around on a screen)
    let odd = |c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    let mut out: String = s.trim().chars().map(|c| if odd(c) { ' ' } else { c }).take(max + 1).collect();
    if out.chars().count() > max {
        out.pop();
        out.push('…');
    }
    out
}

impl Entry {
    pub fn time(&self) -> String {
        local(self.at, c"%Y-%m-%d %H:%M:%S")
    }

    /// For the journal.
    fn line(&self) -> String {
        let from = if self.address.is_empty() { String::new() } else { format!(" [{}]", self.address) };
        let mut s = format!("{}{from} {}", self.user, self.what);
        if !self.object.is_empty() {
            s += &format!(": {}", self.object);
        }
        if !self.ok {
            s += " FAILED";
        }
        if !self.detail.is_empty() {
            s += &format!(" ({})", self.detail);
        }
        s
    }
}

/// Writes an entry (its id and time are given here), and hands the line
/// for the journal to `journal`. A log that cannot be written is reported
/// there too, but does not stop what is being logged.
pub fn write(db: &Connection, e: &Entry, journal: fn(&str)) {
    let e = Entry {
        at: now(),
        user: clean(&e.user, 80),
        address: clean(&e.address, 60),
        what: clean(&e.what, 60),
        object: clean(&e.object, 200),
        detail: clean(&e.detail, 500),
        ..e.clone()
    };
    journal(&e.line());
    if let Err(x) = insert(db, &e) {
        journal(&format!("the activity log cannot be written: {x:#}"));
    }
}

fn insert(db: &Connection, e: &Entry) -> Result<()> {
    if e.kind == "login" && !e.ok {
        let same: Option<i64> = db
            .query_row(
                "SELECT id FROM activity WHERE at > ?1 AND kind = 'login' AND ok = 0 AND user = ?2 AND address = ?3 AND what = ?4
                 ORDER BY id DESC LIMIT 1",
                params![e.at - FOLD, e.user, e.address, e.what],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(id) = same {
            db.execute("UPDATE activity SET times = times + 1 WHERE id = ?1", params![id])?;
            return Ok(());
        }
    }
    db.execute(
        "INSERT INTO activity (at, user, address, kind, what, vm_uuid, object, detail, ok) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![e.at, e.user, e.address, e.kind, e.what, e.vm.as_ref().map(|v| v.to_ascii_lowercase()), e.object, e.detail, e.ok],
    )?;
    Ok(())
}

/// Deletes entries older than this many days.
pub fn prune(db: &Connection, days: u32) -> Result<usize> {
    Ok(db.execute("DELETE FROM activity WHERE at < ?1", params![now() - i64::from(days) * 86400])?)
}

/// What to look for; empty or None: anything.
#[derive(Debug, Clone, Default)]
pub struct Filter {
    pub user: String,
    pub kind: String,
    /// A VM's (or other) name, or words in the entry.
    pub text: String,
    pub since: Option<i64>,
    pub until: Option<i64>,
    pub failed: bool,
    /// Only entries about this VM (its UUID), and the pool it is in.
    pub vm: Option<(String, Option<String>)>,
    /// Entries before this one.
    pub before: Option<i64>,
}

/// The newest entries that fit, up to `max`.
pub fn find(db: &Connection, f: &Filter, max: usize) -> Result<Vec<Entry>> {
    // (an entry about a pool is about each of its VMs, POOL-NN)
    let mut st = db.prepare(
        "SELECT id, at, user, address, kind, what, vm_uuid, object, detail, ok, times FROM activity
         WHERE (?1 = '' OR user = ?1 COLLATE NOCASE)
           AND (?2 = '' OR kind = ?2)
           AND (?3 = '' OR instr(lower(object || ' ' || what || ' ' || detail), lower(?3)) > 0
                OR (kind = 'pool' AND instr(lower(?3), lower(object) || '-') = 1))
           AND (?4 IS NULL OR at >= ?4)
           AND (?5 IS NULL OR at < ?5)
           AND (?6 = 0 OR ok = 0)
           AND (?7 IS NULL OR vm_uuid = ?7 OR (kind = 'pool' AND object = ?8 COLLATE NOCASE))
           AND (?9 IS NULL OR id < ?9)
         ORDER BY id DESC LIMIT ?10",
    )?;
    let (uuid, pool) = f.vm.clone().map(|(u, n)| (Some(u.to_ascii_lowercase()), n)).unwrap_or_default();
    let row = |r: &rusqlite::Row| {
        Ok(Entry {
            id: r.get(0)?,
            at: r.get(1)?,
            user: r.get(2)?,
            address: r.get(3)?,
            kind: r.get(4)?,
            what: r.get(5)?,
            vm: r.get(6)?,
            object: r.get(7)?,
            detail: r.get(8)?,
            ok: r.get(9)?,
            times: r.get(10)?,
        })
    };
    let q = params![f.user.trim(), f.kind, f.text.trim(), f.since, f.until, f.failed, uuid, pool, f.before, max as i64];
    let out = st.query_map(q, row)?.collect::<rusqlite::Result<_>>()?;
    Ok(out)
}

/// Everyone in the log.
pub fn users(db: &Connection) -> Result<Vec<String>> {
    let mut st = db.prepare("SELECT DISTINCT user FROM activity ORDER BY lower(user)")?;
    let out = st.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    Ok(out)
}

/// A cell of a CSV file. One a spreadsheet would take for a formula is
/// made plain text.
fn cell(s: &str) -> String {
    let guard = if s.starts_with(['=', '+', '-', '@']) { "'" } else { "" };
    format!("\"{guard}{}\"", s.replace('"', "\"\""))
}

pub fn csv(entries: &[Entry]) -> String {
    let mut out = String::from("time,user,from,kind,what,on,vm_uuid,result,times,details\r\n");
    for e in entries {
        let cells = [
            local(e.at, c"%Y-%m-%dT%H:%M:%S%z").as_str(),
            &e.user,
            &e.address,
            &e.kind,
            &e.what,
            &e.object,
            e.vm.as_deref().unwrap_or(""),
            if e.ok { "ok" } else { "failed" },
            &e.times.to_string(),
            &e.detail,
        ]
        .map(cell);
        out += &cells.join(",");
        out += "\r\n";
    }
    out
}

// ---- the host's own time ----

/// A time as the host's clock shows it.
pub fn local(t: i64, format: &std::ffi::CStr) -> String {
    let mut buf = [0u8; 64];
    // SAFETY: valid pointers to local values, and the buffer's own size.
    let n = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        let t = t as libc::time_t;
        if libc::localtime_r(&t, &mut tm).is_null() {
            return String::new();
        }
        libc::strftime(buf.as_mut_ptr().cast(), buf.len(), format.as_ptr(), &tm)
    };
    String::from_utf8_lossy(&buf[..n]).into_owned()
}

/// When a day (YYYY-MM-DD) starts on the host, `plus` days later.
pub fn day_start(day: &str, plus: i32) -> Result<i64> {
    let bad = || anyhow!("dates are written YYYY-MM-DD");
    let p: Vec<i32> = day.split('-').map(|x| x.parse().map_err(|_| bad())).collect::<Result<_>>()?;
    let [y, m, d] = p[..] else { return Err(bad()) };
    if !(1970..=9999).contains(&y) || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return Err(bad());
    }
    // SAFETY: a zeroed tm is valid, and is filled in.
    Ok(unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        (tm.tm_year, tm.tm_mon, tm.tm_mday, tm.tm_isdst) = (y - 1900, m - 1, d + plus, -1);
        libc::mktime(&mut tm) as i64
    })
}

/// "5 min", "2 h 10 min".
pub fn duration(secs: i64) -> String {
    match secs {
        ..60 => format!("{} s", secs.max(0)),
        60..3600 => format!("{} min", secs / 60),
        _ => format!("{} h {} min", secs / 3600, secs % 3600 / 60),
    }
}

/// vmpired's way to the journal: what it prints.
pub fn to_stderr(line: &str) {
    eprintln!("vmpired: log: {line}");
}

/// vmpire-admin's, whose output is the administrator's.
pub fn to_syslog(line: &str) {
    if let Ok(l) = std::ffi::CString::new(format!("log: {line}")) {
        // SAFETY: both strings are valid, and the format takes one string.
        unsafe {
            libc::openlog(c"vmpire-admin".as_ptr(), 0, libc::LOG_DAEMON);
            libc::syslog(libc::LOG_INFO, c"%s".as_ptr(), l.as_ptr());
        }
    }
}

/// Who runs a command on the host: the host's name for them, not one of
/// VMpire's accounts.
pub fn shell_user() -> String {
    let of = |v: &str| std::env::var(v).ok().filter(|u| !u.is_empty());
    of("SUDO_USER").or_else(|| of("USER")).unwrap_or_else(|| "root".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(user: &str, kind: &str, what: &str, object: &str) -> Entry {
        Entry { user: user.into(), address: "192.0.2.7".into(), kind: kind.into(), what: what.into(), object: object.into(), ok: true, ..Default::default() }
    }

    #[test]
    fn entries() {
        let db = crate::db::open_memory().unwrap();
        let w = |x: &Entry| write(&db, x, |_| ());
        w(&Entry { vm: Some("AB-1".into()), ..e("alice", "vm", "Start", "web-01") });
        w(&e("bob", "pool", "Force off", "lab"));
        w(&Entry { ok: false, detail: "no\nroom\u{202e}x".into(), ..e("bob", "vm", "Create", "db_1") });
        for _ in 0..3 {
            w(&Entry { ok: false, ..e(UNKNOWN, "login", "Log in", "") });
        }
        let find = |f: Filter| find(&db, &f, 100).unwrap();
        let all = find(Filter::default());
        assert_eq!((all.len(), all[0].times, all[1].detail.as_str()), (4, 3, "no room x"));
        assert_eq!(find(Filter { user: "BOB".into(), ..Default::default() }).len(), 2);
        assert_eq!(find(Filter { text: "lab-03".into(), ..Default::default() })[0].what, "Force off");
        assert!(find(Filter { text: "label".into(), ..Default::default() }).is_empty());
        assert_eq!(find(Filter { failed: true, ..Default::default() }).len(), 2);
        assert_eq!(find(Filter { vm: Some(("ab-1".into(), None)), ..Default::default() }).len(), 1);
        assert_eq!(find(Filter { vm: Some(("cd-2".into(), Some("lab".into()))), ..Default::default() }).len(), 1);
        assert_eq!(find(Filter { before: Some(all[2].id), ..Default::default() }).len(), 1);
        assert!(find(Filter { until: Some(now() - 5), ..Default::default() }).is_empty());
        assert_eq!(users(&db).unwrap(), [UNKNOWN, "alice", "bob"]);
        db.execute("UPDATE activity SET at = at - 91 * 86400 WHERE user = 'alice'", []).unwrap();
        assert_eq!((prune(&db, 90).unwrap(), find(Filter::default()).len()), (1, 3));
    }

    #[test]
    fn text() {
        assert_eq!(cell("=1+\"x\""), "\"'=1+\"\"x\"\"\"");
        assert_eq!(clean(&"é".repeat(10), 4), "éééé…");
        assert_eq!((duration(59), duration(3599), duration(7800)), ("59 s".into(), "59 min".into(), "2 h 10 min".into()));
        assert_eq!(local(day_start("2026-12-15", 0).unwrap(), c"%Y-%m-%d %H:%M"), "2026-12-15 00:00");
        assert_eq!(local(day_start("2026-12-31", 1).unwrap(), c"%Y-%m-%d"), "2027-01-01");
        assert!(day_start("2026-13-01", 0).is_err() && day_start("x", 0).is_err());
        let x = Entry { ok: false, detail: "why".into(), ..e("a", "vm", "Start", "v") };
        assert_eq!(x.line(), "a [192.0.2.7] Start: v FAILED (why)");
    }
}
