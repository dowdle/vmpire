//! The monthly report: what a month's log and figures come to, as plain
//! text. It is kept on the host, longer than the log, and mailed if an
//! address is set.

use crate::db::now;
use crate::hv::size_label;
use crate::log::{self, Entry, Filter, local};
use crate::mail::Mail;
use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::BTreeMap;

/// Reports kept: five years.
const KEPT: usize = 60;
/// A report that could not be sent is tried again after this long, for
/// this long.
const AGAIN: i64 = 3600;
const GIVE_UP: i64 = 14 * 86400;

/// Where reports are mailed (from the configuration).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Post {
    pub to: String,
    pub from: String,
    /// HOST:PORT.
    pub server: String,
    /// Attach the month's log.
    pub log: bool,
}

#[derive(Debug, Clone)]
pub struct Report {
    /// YYYY-MM.
    pub month: String,
    pub made_at: i64,
    /// Made after the month was over.
    pub whole: bool,
    pub text: String,
    pub sent_at: Option<i64>,
    /// Why it was not sent the last time.
    pub error: Option<String>,
}

impl Report {
    pub fn made(&self) -> String {
        local(self.made_at, c"%Y-%m-%d %H:%M")
    }
    pub fn sent(&self) -> Option<String> {
        self.sent_at.map(|t| local(t, c"%Y-%m-%d %H:%M"))
    }
}

/// The month `t` is in, on the host.
pub fn month_of(t: i64) -> String {
    local(t, c"%Y-%m")
}

/// When a month starts and ends.
pub fn span(month: &str) -> Result<(i64, i64)> {
    if month.len() != 7 {
        bail!("months are written YYYY-MM");
    }
    let start = log::day_start(&format!("{month}-01"), 0)?;
    // (32 days later is in the next month)
    let end = log::day_start(&format!("{}-01", month_of(start + 32 * 86400)), 0)?;
    Ok((start, end))
}

/// Does what is due: makes the last month's report, and mails what was not
/// mailed yet. Blocking.
pub fn tend(st: &crate::web::AppState) -> Result<()> {
    let lock = || st.db.lock().unwrap_or_else(|p| p.into_inner());
    // (the month's last figures are stored a few minutes into the next)
    let begun = now() - span(&month_of(now()))?.0;
    let month = if begun > 600 { due(&lock())? } else { None };
    if let Some(month) = month {
        // (without libvirt, all its VMs would look deleted: later, then)
        let about = about(st)?;
        make(&lock(), &month, &about)?;
        eprintln!("vmpired: made the report of {month}");
    }
    if st.post.is_some()
        && let Some(r) = { let r = to_send(&lock())?; r }
        && let Err(e) = send(st, &r)
    {
        eprintln!("vmpired: warning: the report of {} was not sent: {e:#}", r.month);
    }
    Ok(())
}

pub fn about(st: &crate::web::AppState) -> Result<About> {
    let vms = st.hv.list()?.into_iter().map(|v| (v.uuid, v.name)).collect();
    Ok(About { host: st.hv.host_name()?, vms, log_days: st.log_days })
}

/// Mails a report now, and notes how that went. Blocking.
pub fn send(st: &crate::web::AppState, r: &Report) -> Result<()> {
    let lock = || st.db.lock().unwrap_or_else(|p| p.into_inner());
    let post = st.post.as_ref().context("mailing reports is off: set report_to in vmpire.conf")?;
    let host = st.hv.host_name().unwrap_or_else(|_| "this host".into());
    let m = mail(&lock(), r, post, &host)?;
    let sent = m.send(&post.server);
    tried(&lock(), &r.month, &sent)?;
    sent
}

// ---- writing it ----

/// What a report needs besides the database.
#[derive(Debug, Clone, Default)]
pub struct About {
    pub host: String,
    /// The VMs there are: UUID and name.
    pub vms: Vec<(String, String)>,
    pub log_days: u32,
}

/// Columns: the first to the left, others to the right.
fn table(rows: &[Vec<String>]) -> String {
    let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    let width: Vec<usize> = (0..cols).map(|i| rows.iter().filter_map(|r| r.get(i)).map(|c| c.chars().count()).max().unwrap_or(0)).collect();
    let mut out = String::new();
    for r in rows {
        let cells: Vec<String> = r.iter().enumerate().map(|(i, c)| if i == 0 { format!("{c:<w$}", w = width[0]) } else { format!("{c:>w$}", w = width[i]) }).collect();
        out += &format!("  {}\n", cells.join("  ").trim_end());
    }
    out
}

fn row<const N: usize>(cells: [&str; N]) -> Vec<String> {
    cells.map(String::from).to_vec()
}

fn heading(out: &mut String, title: &str) {
    *out += &format!("\n{}\n{}\n", title, "-".repeat(title.chars().count()));
}

struct Use {
    series: String,
    secs: f64,
    cpu: f64,
    mem: f64,
    read: f64,
    written: f64,
    net: f64,
}

/// What each series used: averages over the time it ran, and bytes in all.
fn used(db: &Connection, from: i64, to: i64) -> Result<Vec<Use>> {
    let mut st = db.prepare(
        "SELECT series, sum(secs), sum(cpu * secs) / sum(secs), sum(mem * secs) / sum(secs),
                sum(disk_read * secs), sum(disk_written * secs), sum((net_in + net_out) * secs)
         FROM metrics WHERE step = 7200 AND at >= ?1 AND at < ?2 AND secs > 0 GROUP BY series",
    )?;
    let f = |r: &rusqlite::Row| {
        Ok(Use { series: r.get(0)?, secs: r.get::<_, i64>(1)? as f64, cpu: r.get(2)?, mem: r.get(3)?, read: r.get(4)?, written: r.get(5)?, net: r.get(6)? })
    };
    let out = st.query_map(params![from, to], f)?.collect::<rusqlite::Result<_>>()?;
    Ok(out)
}

fn hours(secs: f64) -> String {
    format!("{:.1}", secs / 3600.0)
}

fn size(b: f64) -> String {
    if b < 1.0 { "0".into() } else { size_label(b as u64) }
}

/// Entries of some kinds, the oldest first, as lines.
fn changes(out: &mut String, title: &str, all: &[Entry], pick: impl Fn(&Entry) -> bool) {
    const MOST: usize = 200;
    heading(out, title);
    let picked: Vec<&Entry> = all.iter().filter(|e| e.ok && pick(e)).collect();
    if picked.is_empty() {
        *out += "  None.\n";
    }
    for e in picked.iter().take(MOST) {
        let detail = if e.detail.is_empty() { String::new() } else { format!(" ({})", e.detail) };
        *out += &format!("  {}  {}: {}{detail}, by {}\n", local(e.at, c"%b %e %H:%M"), e.what, e.object, e.user);
    }
    if picked.len() > MOST {
        *out += &format!("  ... and {} more, in the log.\n", picked.len() - MOST);
    }
}

pub fn write(db: &Connection, month: &str, about: &About) -> Result<String> {
    let (from, to) = span(month)?;
    let t = now();
    if from > t {
        bail!("{month} has not begun");
    }
    let mut all = log::find(db, &Filter { since: Some(from), until: Some(to), ..Default::default() }, i64::MAX as usize)?;
    all.reverse();
    let use_ = used(db, from, to)?;

    let title = format!("VMpire on {}: {}", about.host, local(from, c"%B %Y"));
    let mut out = format!("{title}\n{}\n\nMade {}.\n", "=".repeat(title.chars().count()), local(t, c"%Y-%m-%d %H:%M %Z"));
    if to > t {
        out += "The month is not over: this is what there is so far.\n";
    }
    if from < t - i64::from(about.log_days) * 86400 {
        out += &format!("The log keeps {} days (log_days), so its part of this report is not the whole month.\n", about.log_days);
    }

    // what is neither the host nor a storage location is a VM
    let name = |uuid: &str| {
        let there = about.vms.iter().find(|v| v.0.eq_ignore_ascii_case(uuid)).map(|v| v.1.clone());
        // (a deleted VM's name is in the log)
        let logged = || all.iter().rev().find(|e| e.vm.as_deref() == Some(uuid) && !e.object.is_empty()).map(|e| format!("{} (deleted)", e.object));
        there.or_else(logged).unwrap_or_else(|| format!("{} (deleted)", uuid.split('-').next().unwrap_or(uuid)))
    };
    let mut vms: Vec<&Use> = use_.iter().filter(|u| u.series != "host" && u.series != "ksm" && !u.series.starts_with("storage:")).collect();
    vms.sort_by(|a, b| b.secs.total_cmp(&a.secs));
    let count = |kind: &str, what: &str| all.iter().filter(|e| e.ok && e.kind == kind && e.what == what).count().to_string();

    heading(&mut out, "Summary");
    let mut rows = vec![
        row(["VMs now", &about.vms.len().to_string()]),
        row(["VMs made, deleted (not counting pools')", &format!("{}, {}", count("vm", "Create"), count("vm", "Delete"))]),
        row(["Pools made, deleted", &format!("{}, {}", count("pool", "Create pool"), count("pool", "Delete pool"))]),
        row(["Hours VMs ran, together", &hours(vms.iter().map(|v| v.secs).sum())]),
    ];
    if let Some(h) = use_.iter().find(|u| u.series == "host") {
        rows.push(row(["The host's CPU, on average", &crate::metrics::percent(h.cpu)]));
        rows.push(row(["The host's memory, on average", &size(h.mem)]));
        rows.push(row(["The host's network traffic", &size(h.net)]));
        rows.push(row(["Hours these figures cover", &hours(h.secs)]));
    }
    out += &table(&rows);

    heading(&mut out, "VMs that ran");
    if vms.is_empty() {
        out += "  None.\n";
    } else {
        let mut rows = vec![row(["VM", "hours", "CPU", "memory", "disk read", "written", "network"])];
        for v in &vms {
            rows.push(vec![name(&v.series), hours(v.secs), crate::metrics::percent(v.cpu), size(v.mem), size(v.read), size(v.written), size(v.net)]);
        }
        out += &table(&rows);
        out += "  CPU (of the VM's own) and memory are averages while it ran.\n";
    }

    heading(&mut out, "Storage");
    let mut rows = vec![row(["location", "used at first", "at last", "change"])];
    for l in crate::storage::list(db)? {
        let end = |order: &str| -> Result<Option<f64>> {
            let sql = format!("SELECT mem FROM metrics WHERE series = ?1 AND step = 7200 AND at >= ?2 AND at < ?3 ORDER BY at {order} LIMIT 1");
            Ok(db.query_row(&sql, params![format!("storage:{}", l.id), from, to], |r| r.get(0)).optional()?)
        };
        let (Some(a), Some(b)) = (end("ASC")?, end("DESC")?) else { continue };
        rows.push(vec![l.name, size(a), size(b), format!("{}{}", if b < a { "-" } else { "+" }, size((b - a).abs()))]);
    }
    if rows.len() == 1 {
        out += "  No figures.\n";
    } else {
        out += &table(&rows);
        out += "  All that is on the disk a location is on, other files too.\n";
    }

    heading(&mut out, "Logins");
    let mut people: BTreeMap<&str, [i64; 4]> = BTreeMap::new();
    for e in &all {
        let i = match (e.kind.as_str(), e.what.as_str(), e.ok) {
            ("login", "Log in", true) => 0,
            ("login", "Log in", false) => 1,
            ("connection", "Open console", true) => 2,
            ("connection", "Open desktop", true) => 3,
            _ => continue,
        };
        people.entry(&e.user).or_default()[i] += e.times.max(1);
    }
    if people.is_empty() {
        out += "  None.\n";
    } else {
        let mut rows = vec![row(["user", "logins", "failed", "consoles", "desktops"])];
        rows.extend(people.iter().map(|(u, n)| std::iter::once(u.to_string()).chain(n.iter().map(i64::to_string)).collect()));
        out += &table(&rows);
    }

    changes(&mut out, "VMs, templates and pools made and deleted", &all, |e| {
        matches!(
            (e.kind.as_str(), e.what.as_str()),
            ("vm", "Create" | "Delete") | ("template", "Make template" | "Delete template") | ("pool", "Create pool" | "Delete pool" | "Change pool size")
        )
    });
    changes(&mut out, "Changes to accounts, groups and access", &all, |e| {
        matches!(e.kind.as_str(), "account" | "group" | "access") || (e.kind == "pool" && e.what.contains("access"))
    });
    changes(&mut out, "Changes to storage", &all, |e| e.kind == "storage");
    Ok(out)
}

// ---- keeping it ----

fn load(r: &rusqlite::Row) -> rusqlite::Result<Report> {
    Ok(Report { month: r.get(0)?, made_at: r.get(1)?, whole: r.get(2)?, text: r.get(3)?, sent_at: r.get(4)?, error: r.get(5)? })
}

const SELECT: &str = "SELECT month, made_at, whole, text, sent_at, error FROM reports";

/// All that are kept, the newest first.
pub fn list(db: &Connection) -> Result<Vec<Report>> {
    let mut st = db.prepare(&format!("{SELECT} ORDER BY month DESC"))?;
    let out = st.query_map([], load)?.collect::<rusqlite::Result<_>>()?;
    Ok(out)
}

pub fn get(db: &Connection, month: &str) -> Result<Report> {
    db.query_row(&format!("{SELECT} WHERE month = ?1"), params![month], load).optional()?.with_context(|| format!("there is no report of {month}"))
}

/// Makes (again) the report of a month. One of a month that is over, whose
/// log may have gone since, is not replaced.
pub fn make(db: &Connection, month: &str, about: &About) -> Result<Report> {
    if let Ok(r) = get(db, month)
        && r.whole
    {
        bail!("there is a report of {month} already");
    }
    let text = write(db, month, about)?;
    db.execute(
        "INSERT OR REPLACE INTO reports (month, made_at, whole, text) VALUES (?1, ?2, ?3, ?4)",
        params![month, now(), span(month)?.1 <= now(), text],
    )?;
    db.execute("DELETE FROM reports WHERE month NOT IN (SELECT month FROM reports ORDER BY month DESC LIMIT ?1)", params![KEPT as i64])?;
    get(db, month)
}

/// The month that is over and has no report yet, if VMpire was there then.
pub fn due(db: &Connection) -> Result<Option<String>> {
    let last = month_of(span(&month_of(now()))?.0 - 1);
    if get(db, &last).is_ok_and(|r| r.whole) {
        return Ok(None);
    }
    let (from, to) = span(&last)?;
    let there: bool = db.query_row(
        "SELECT EXISTS (SELECT 1 FROM activity WHERE at >= ?1 AND at < ?2) OR EXISTS (SELECT 1 FROM metrics WHERE step = 7200 AND at >= ?1 AND at < ?2)",
        params![from, to],
        |r| r.get(0),
    )?;
    Ok(there.then_some(last))
}

/// The report to mail next: of a month that is over, not sent, not too old,
/// and not tried just now.
pub fn to_send(db: &Connection) -> Result<Option<Report>> {
    let sql = format!("{SELECT} WHERE whole AND sent_at IS NULL AND made_at > ?1 AND coalesce(tried_at, 0) < ?2 ORDER BY month LIMIT 1");
    Ok(db.query_row(&sql, params![now() - GIVE_UP, now() - AGAIN], load).optional()?)
}

/// How sending a report ended.
pub fn tried(db: &Connection, month: &str, r: &Result<()>) -> Result<()> {
    let (sent, error) = match r {
        Ok(()) => (Some(now()), None),
        Err(e) => (None, Some(format!("{e:#}"))),
    };
    db.execute("UPDATE reports SET tried_at = ?2, sent_at = coalesce(?3, sent_at), error = ?4 WHERE month = ?1", params![month, now(), sent, error])?;
    Ok(())
}

/// The last report that should have been mailed and was not, and why.
pub fn unsent(db: &Connection) -> Option<(String, String)> {
    db.query_row("SELECT month, error FROM reports WHERE whole AND sent_at IS NULL AND error IS NOT NULL ORDER BY month DESC LIMIT 1", [], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()
        .ok()
        .flatten()
}

/// The mail with a report.
pub fn mail(db: &Connection, r: &Report, post: &Post, host: &str) -> Result<Mail> {
    let (from, to) = span(&r.month)?;
    let csv = if post.log {
        let all = log::find(db, &Filter { since: Some(from), until: Some(to), ..Default::default() }, i64::MAX as usize)?;
        Some((format!("vmpire-log-{}.csv", r.month), log::csv(&all)))
    } else {
        None
    };
    Ok(Mail {
        from: post.from.clone(),
        to: post.to.clone(),
        subject: format!("VMpire on {host}: {}", local(from, c"%B %Y")),
        date: local(now(), c"%a, %d %b %Y %H:%M:%S %z"),
        id: format!("vmpire-{}-{}@{}", r.month, now(), post.from.split_once('@').map_or("localhost", |a| a.1)),
        text: r.text.clone(),
        csv,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_month() {
        let db = crate::db::open_memory().unwrap();
        let month = month_of(now());
        let (from, to) = span(&month).unwrap();
        assert!((28 * 86400 - 3600..=31 * 86400 + 3600).contains(&(to - from)));
        assert!(span("2026-13").is_err() && span("2026-1").is_err() && span("../../x").is_err());
        let put = |series: &str, at: i64, cpu: f64, mem: f64, secs: i64| {
            db.execute(
                "INSERT INTO metrics (series, step, at, cpu, mem, net_in, net_out, disk_read, disk_written, secs) VALUES (?1, 7200, ?2, ?3, ?4, 0, 0, 0, 1024, ?5)",
                params![series, at, cpu, mem, secs],
            )
            .unwrap()
        };
        let g = f64::from(1 << 30);
        put("aaaa-1", from, 10.0, g, 7200);
        put("aaaa-1", from + 7200, 40.0, g, 3600);
        put("bbbb-2", from, 1.0, g, 3600);
        put("aaaa-1", from - 7200, 99.0, g, 7200); // (the month before)
        put("storage:1", from, 0.0, 10.0 * g, 7200);
        put("storage:1", from + 7200, 0.0, 8.0 * g, 7200);
        let e = |kind: &str, what: &str, object: &str, ok| Entry { user: "alice".into(), kind: kind.into(), what: what.into(), object: object.into(), vm: (kind == "vm").then(|| "bbbb-2".into()), ok, ..Default::default() };
        for x in [e("vm", "Delete", "old", true), e("login", "Log in", "", true), e("login", "Log in", "", false), e("login", "Log in", "", false), e("account", "Add user", "bob", true)] {
            log::write(&db, &x, |_| ());
        }
        let about = About { host: "h".into(), vms: vec![("AAAA-1".into(), "web".into())], log_days: 90 };
        let r = make(&db, &month, &about).unwrap();
        let has = |words: &[&str]| assert!(r.text.lines().any(|l| l.split_whitespace().collect::<Vec<_>>().join(" ").contains(&words.join(" "))), "{words:?} in\n{}", r.text);
        has(&["web", "3.0", "20%", "1 GiB"]);
        has(&["old (deleted)", "1.0"]);
        has(&["main", "10 GiB", "8 GiB", "-2 GiB"]);
        has(&["alice", "1", "2", "0", "0"]);
        has(&["Add user: bob, by alice"]);
        has(&["The month is not over"]);
        assert!(!r.whole && make(&db, &month, &about).is_ok(), "made again while the month goes on");
        assert!(to_send(&db).unwrap().is_none(), "not mailed yet");

        // the month before: due once, mailed until it is sent
        let last = due(&db).unwrap().unwrap();
        let r = make(&db, &last, &about).unwrap();
        assert!(r.whole && due(&db).unwrap().is_none() && make(&db, &last, &about).is_err());
        assert_eq!(to_send(&db).unwrap().unwrap().month, last);
        tried(&db, &last, &Err(anyhow::anyhow!("no server"))).unwrap();
        assert!(to_send(&db).unwrap().is_none(), "not again at once");
        assert_eq!(unsent(&db), Some((last.clone(), "no server".into())));
        tried(&db, &last, &Ok(())).unwrap();
        assert!(unsent(&db).is_none() && get(&db, &last).unwrap().sent_at.is_some());
        let post = Post { to: "root".into(), from: "vmpire@h".into(), server: "x:25".into(), log: true };
        assert!(mail(&db, &r, &post, "h").unwrap().csv.unwrap().0.ends_with(&format!("{last}.csv")));
    }
}
