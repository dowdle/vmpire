//! What the host and its VMs use: read once for everyone looking, every
//! ten seconds, from /proc and libvirt. The last hour is kept in memory,
//! and averages for a day and two months in the database.

use crate::db::now;
use crate::hv::{Hypervisor, VmState, size_label};
use crate::log::local;
use anyhow::Result;
use rusqlite::{Connection, params};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use virt::sys;

/// Seconds between readings.
pub const EVERY: i64 = 10;
const HOUR: i64 = 3600;
/// Averages kept: (seconds each covers, seconds they are kept).
const FINE: (i64, i64) = (300, 26 * HOUR);
/// (two months, so that a month is whole when it is reported)
const COARSE: (i64, i64) = (2 * HOUR, 62 * 24 * HOUR);
/// The host's series in the database; VMs' are their UUIDs, storage
/// locations' "storage:ID".
const HOST: &str = "host";
/// What merging identical memory saves.
const KSM: &str = "ksm";

/// Use at one time, or on average.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Point {
    pub at: i64,
    /// Percent of the host's CPUs, or of the VM's own.
    pub cpu: f64,
    /// Bytes of the host's memory in use.
    pub mem: f64,
    /// Bytes a second.
    pub net_in: f64,
    pub net_out: f64,
    pub read: f64,
    pub written: f64,
}

impl Point {
    pub fn net(&self) -> f64 {
        self.net_in + self.net_out
    }
    pub fn disk(&self) -> f64 {
        self.read + self.written
    }
    pub fn cpu_label(&self) -> String {
        percent(self.cpu)
    }
    pub fn mem_label(&self) -> String {
        size_label(self.mem as u64)
    }
    pub fn rate_label(&self, v: &f64) -> String {
        rate(*v)
    }
    pub fn net_label(&self) -> String {
        rate(self.net())
    }
    pub fn disk_label(&self) -> String {
        rate(self.disk())
    }
}

pub fn percent(v: f64) -> String {
    if v > 0.0 && v < 0.05 { "under 0.1%".into() } else if v > 0.0 && v < 9.95 { format!("{v:.1}%") } else { format!("{v:.0}%") }
}

pub fn rate(v: f64) -> String {
    if v < 1.0 { "0".into() } else if v < 1024.0 { "under 1 KiB/s".into() } else { format!("{}/s", size_label(v as u64)) }
}

/// The host, as last read.
#[derive(Debug, Clone, Default)]
pub struct Host {
    pub cpus: usize,
    pub load: String,
    pub mem_total: u64,
    pub mem_free: u64,
    pub swap_total: u64,
    pub swap_used: u64,
    pub uptime: i64,
    pub kernel: String,
    pub libvirt: String,
    pub qemu: String,
    /// Merging identical memory, if the kernel can.
    pub ksm: Option<crate::memory::Ksm>,
}

/// A VM, as last read.
#[derive(Debug, Clone)]
pub struct Vm {
    pub uuid: String,
    pub name: String,
    pub state: VmState,
    pub vcpus: u32,
    /// The memory it was given, in bytes.
    pub mem_max: u64,
    /// Its network traffic is counted (that of user-mode cards is not).
    pub counted: bool,
    /// None: not running, or only just seen.
    pub now: Option<Point>,
}

impl Vm {
    /// CPUs' worth of work.
    pub fn cores(&self) -> f64 {
        self.now.map(|p| p.cpu * f64::from(self.vcpus) / 100.0).unwrap_or(0.0)
    }
}

/// Counters that only grow, from one reading to the next.
#[derive(Debug, Clone, Copy, Default)]
struct Counters {
    cpu: f64,
    net_in: f64,
    net_out: f64,
    read: f64,
    written: f64,
}

impl Counters {
    /// What was used since `before`, a second; None if they started over.
    fn since(&self, before: &Counters, secs: f64) -> Option<Counters> {
        let d = |a: f64, b: f64| (a >= b && secs > 0.0).then(|| (a - b) / secs);
        Some(Counters {
            cpu: d(self.cpu, before.cpu)?,
            // (a network card or disk that is removed takes its count along)
            net_in: d(self.net_in, before.net_in).unwrap_or(0.0),
            net_out: d(self.net_out, before.net_out).unwrap_or(0.0),
            read: d(self.read, before.read).unwrap_or(0.0),
            written: d(self.written, before.written).unwrap_or(0.0),
        })
    }
}

/// A storage location, looked at once a minute.
#[derive(Debug, Clone)]
pub struct StorageUse {
    pub id: i64,
    pub name: String,
    /// None: its disk is missing.
    pub space: Option<crate::storage::Space>,
    /// What the VMs' disks there may grow to.
    pub promised: u64,
}

#[derive(Default)]
struct Inner {
    storage: Vec<StorageUse>,
    host: Host,
    vms: Vec<Vm>,
    /// When last read, and what went wrong then.
    read_at: i64,
    error: Option<String>,
    /// The last hour, by series.
    hour: HashMap<String, VecDeque<Point>>,
}

/// The figures everyone looks at.
#[derive(Default)]
pub struct Metrics(Mutex<Inner>);

impl Metrics {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn host(&self) -> (Host, Option<Point>) {
        let i = self.lock();
        (i.host.clone(), i.hour.get(HOST).and_then(|h| h.back()).copied())
    }

    pub fn storage(&self) -> Vec<StorageUse> {
        self.lock().storage.clone()
    }

    pub fn vms(&self) -> Vec<Vm> {
        self.lock().vms.clone()
    }

    pub fn vm(&self, uuid: &str) -> Option<Vm> {
        self.lock().vms.iter().find(|v| v.uuid.eq_ignore_ascii_case(uuid)).cloned()
    }

    /// Why there are no fresh figures.
    pub fn trouble(&self) -> Option<String> {
        let i = self.lock();
        match &i.error {
            Some(e) => Some(format!("The VMs cannot be read: {e}.")),
            None if i.read_at > 0 && now() - i.read_at > 6 * EVERY => Some(format!("The figures are from {} and are not being updated.", local(i.read_at, c"%H:%M:%S"))),
            None => None,
        }
    }

    /// A series over a range, oldest first (not yet: in memory, or stored).
    fn points(&self, db: &Mutex<Connection>, series: &str, range: Range) -> Vec<Point> {
        if range == Range::Hour {
            return self.lock().hour.get(series).map(|h| h.iter().copied().collect()).unwrap_or_default();
        }
        let step = if range == Range::Day { FINE.0 } else { COARSE.0 };
        let db = db.lock().unwrap_or_else(|p| p.into_inner());
        stored(&db, series, step, now() - range.secs()).unwrap_or_default()
    }

    /// The graphs of the host (None) or a VM.
    pub fn graphs(&self, db: &Mutex<Connection>, vm: Option<&Vm>, range: Range) -> Vec<Graph> {
        let key = vm.map(|v| v.uuid.to_ascii_lowercase()).unwrap_or_else(|| HOST.into());
        let pts = self.points(db, &key, range);
        let mem_max = vm.map(|v| v.mem_max).unwrap_or_else(|| self.lock().host.mem_total) as f64;
        let t = now();
        let g = |title: &str, names: &[&str], max: Option<f64>, label: fn(f64) -> String, get: &[fn(&Point) -> f64]| {
            Graph::new(title, names, max, label, &get.iter().map(|f| pts.iter().map(|p| (p.at, f(p))).collect()).collect::<Vec<_>>(), range, t)
        };
        let mem_title = if vm.is_some() { "Memory on the host" } else { "Memory" };
        let disk_title = if vm.is_some() { "Disks" } else { "VMs' disks" };
        let mut out = vec![
            g("CPU", &["CPU"], Some(100.0), percent, &[|p| p.cpu]),
            g(mem_title, &["Memory"], Some(mem_max.max(1.0)), |v| size_label(v as u64), &[|p| p.mem]),
            g(disk_title, &["read", "written"], None, rate, &[|p| p.read, |p| p.written]),
        ];
        // (nothing to draw for a VM whose traffic is not counted)
        if vm.is_none_or(|v| v.counted || !v.state.is_active()) {
            out.insert(2, g("Network", &["in", "out"], None, rate, &[|p| p.net_in, |p| p.net_out]));
        }
        if vm.is_none() {
            let k = self.points(db, KSM, range);
            if k.iter().any(|p| p.mem > 0.0) {
                let d = [k.iter().map(|p| (p.at, p.mem)).collect()];
                out.push(Graph::new("Memory saved by merging", &["saved"], None, |v| size_label(v as u64), &d, range, t));
            }
        }
        out
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Range {
    #[default]
    Hour,
    Day,
    Month,
}

impl Range {
    pub const ALL: [Range; 3] = [Range::Hour, Range::Day, Range::Month];

    pub fn parse(s: &str) -> Range {
        Range::ALL.into_iter().find(|r| r.slug() == s).unwrap_or_default()
    }
    pub fn slug(self) -> &'static str {
        match self {
            Range::Hour => "hour",
            Range::Day => "day",
            Range::Month => "month",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Range::Hour => "Last hour",
            Range::Day => "Last day",
            Range::Month => "Last month",
        }
    }
    pub fn start(self) -> &'static str {
        match self {
            Range::Hour => "1 hour ago",
            Range::Day => "1 day ago",
            Range::Month => "30 days ago",
        }
    }
    fn secs(self) -> i64 {
        match self {
            Range::Hour => HOUR,
            Range::Day => 24 * HOUR,
            Range::Month => 30 * 24 * HOUR,
        }
    }
    /// Seconds between two points on the graph.
    fn slot(self) -> i64 {
        match self {
            Range::Hour => 30,
            Range::Day => 2 * FINE.0,
            Range::Month => 2 * COARSE.0,
        }
    }
}

// ---- graphs ----

const WIDTH: f64 = 300.0;
const HEIGHT: f64 = 80.0;

/// A line graph, drawn on the server as SVG paths.
#[derive(Debug, Clone)]
pub struct Graph {
    pub title: String,
    /// The top of the scale.
    pub top: String,
    /// One or two lines.
    pub lines: Vec<Line>,
    /// For the pointer: [x, time, value of each line], as JSON.
    pub points: String,
}

#[derive(Debug, Clone)]
pub struct Line {
    pub name: String,
    pub line: String,
    pub area: String,
    pub average: String,
    pub highest: String,
}

/// The next round number: 1, 2 or 5 times ten, of B, KiB, MiB or GiB.
fn round_up(v: f64) -> f64 {
    let mut unit = 1024.0;
    loop {
        for n in [1.0, 2.0, 5.0, 10.0, 20.0, 50.0, 100.0, 200.0, 500.0] {
            if v <= n * unit {
                return n * unit;
            }
        }
        unit *= 1024.0;
    }
}

impl Graph {
    fn new(title: &str, names: &[&str], max: Option<f64>, label: fn(f64) -> String, data: &[Vec<(i64, f64)>], range: Range, end: i64) -> Graph {
        let slot = range.slot();
        // (slots end on round times, so that a graph does not flicker)
        let last = end.div_euclid(slot);
        let first = last - range.secs() / slot;
        // the average in each slot, where there is one
        let slots: Vec<Vec<Option<f64>>> = data
            .iter()
            .map(|d| {
                let mut sum = vec![(0.0, 0u32); (last - first + 1) as usize];
                for (at, v) in d {
                    if let Some(s) = usize::try_from(at.div_euclid(slot) - first).ok().and_then(|i| sum.get_mut(i)) {
                        s.0 += v;
                        s.1 += 1;
                    }
                }
                sum.iter().map(|s| (s.1 > 0).then(|| s.0 / f64::from(s.1))).collect()
            })
            .collect();
        let highest = slots.iter().flatten().flatten().copied().fold(0.0, f64::max);
        let top = max.unwrap_or_else(|| round_up(highest.max(10.0 * 1024.0)));
        let x = |i: usize| i as f64 * WIDTH / (last - first) as f64;
        let y = |v: f64| HEIGHT - (v / top).clamp(0.0, 1.0) * HEIGHT;
        let lines = slots
            .iter()
            .zip(names)
            .map(|(s, name)| {
                let (mut line, mut area) = (String::new(), String::new());
                // each stretch without a gap is a piece of its own
                for run in runs(s) {
                    let (a, b) = (run.start, run.end - 1);
                    let mut piece = String::new();
                    for i in run {
                        piece += &format!("{}{:.1},{:.1}", if i == a { "M" } else { "L" }, x(i), y(s[i].unwrap_or(0.0)));
                    }
                    if a == b {
                        piece += "h0.5";
                    }
                    area += &format!("{piece}L{:.1},{HEIGHT}L{:.1},{HEIGHT}Z", x(b), x(a));
                    line += &piece;
                }
                let have: Vec<f64> = s.iter().flatten().copied().collect();
                let average = if have.is_empty() { 0.0 } else { have.iter().sum::<f64>() / have.len() as f64 };
                Line { name: name.to_string(), line, area, average: label(average), highest: label(have.iter().copied().fold(0.0, f64::max)) }
            })
            .collect();
        let format = if range == Range::Month { c"%b %e, %H:%M" } else { c"%H:%M" };
        let points: Vec<serde_json::Value> = (0..slots[0].len())
            .filter(|i| slots[0][*i].is_some())
            .map(|i| {
                let values: Vec<String> = slots.iter().map(|s| label(s[i].unwrap_or(0.0))).collect();
                serde_json::json!([(x(i) * 10.0).round() / 10.0, local((first + i as i64) * slot, format), values])
            })
            .collect();
        Graph { title: title.into(), top: label(top), lines, points: serde_json::Value::from(points).to_string() }
    }

    pub fn empty(&self) -> bool {
        self.lines.iter().all(|l| l.line.is_empty())
    }
}

/// The stretches of a series that have values.
fn runs(s: &[Option<f64>]) -> Vec<std::ops::Range<usize>> {
    let mut out: Vec<std::ops::Range<usize>> = Vec::new();
    for (i, _) in s.iter().enumerate().filter(|(_, v)| v.is_some()) {
        match out.last_mut() {
            Some(r) if r.end == i => r.end = i + 1,
            _ => out.push(i..i + 1),
        }
    }
    out
}

// ---- the database ----

fn stored(db: &Connection, series: &str, step: i64, since: i64) -> Result<Vec<Point>> {
    let mut st = db.prepare_cached(
        "SELECT at, cpu, mem, net_in, net_out, disk_read, disk_written FROM metrics WHERE series = ?1 AND step = ?2 AND at >= ?3 ORDER BY at",
    )?;
    let row = |r: &rusqlite::Row| {
        Ok(Point { at: r.get(0)?, cpu: r.get(1)?, mem: r.get(2)?, net_in: r.get(3)?, net_out: r.get(4)?, read: r.get(5)?, written: r.get(6)? })
    };
    let out = st.query_map(params![series, step, since], row)?.collect::<rusqlite::Result<_>>()?;
    Ok(out)
}

/// The average of readings, and the seconds they stand for.
fn average(p: &[Point], at: i64) -> Point {
    let n = p.len().max(1) as f64;
    let m = |f: fn(&Point) -> f64| p.iter().map(f).sum::<f64>() / n;
    Point { at, cpu: m(|p| p.cpu), mem: m(|p| p.mem), net_in: m(|p| p.net_in), net_out: m(|p| p.net_out), read: m(|p| p.read), written: m(|p| p.written) }
}

/// Stores the averages of the five minutes from `at`, works out those of
/// the two hours they are in, and drops what is too old.
fn store(db: &mut Connection, at: i64, done: &[(String, Vec<Point>)]) -> Result<()> {
    let tx = db.transaction()?;
    for (series, p) in done {
        let a = average(p, at);
        let secs = if series.starts_with("storage:") { FINE.0 } else { (p.len() as i64 * EVERY).min(FINE.0) };
        tx.execute(
            "INSERT OR REPLACE INTO metrics (series, step, at, cpu, mem, net_in, net_out, disk_read, disk_written, secs)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![series, FINE.0, at, a.cpu, a.mem, a.net_in, a.net_out, a.read, a.written, secs],
        )?;
    }
    let from = at.div_euclid(COARSE.0) * COARSE.0;
    // (a VM's averages are over the time it ran, which secs tells)
    tx.execute(
        "INSERT OR REPLACE INTO metrics (series, step, at, cpu, mem, net_in, net_out, disk_read, disk_written, secs)
         SELECT series, ?1, ?2, sum(cpu * secs) / sum(secs), sum(mem * secs) / sum(secs), sum(net_in * secs) / sum(secs),
                sum(net_out * secs) / sum(secs), sum(disk_read * secs) / sum(secs), sum(disk_written * secs) / sum(secs), sum(secs)
         FROM metrics WHERE step = ?3 AND at >= ?2 AND at < ?2 + ?1 AND secs > 0 GROUP BY series",
        params![COARSE.0, from, FINE.0],
    )?;
    for (step, kept) in [FINE, COARSE] {
        tx.execute("DELETE FROM metrics WHERE step = ?1 AND at < ?2", params![step, at - kept])?;
    }
    tx.commit()?;
    Ok(())
}

// ---- reading ----

fn proc(file: &str) -> String {
    std::fs::read_to_string(format!("/proc/{file}")).unwrap_or_default()
}

/// Busy and total CPU time, in ticks, from /proc/stat.
fn cpu_ticks(stat: &str) -> (f64, f64) {
    // user nice system idle iowait irq softirq steal (guests' time is in user's)
    let v: Vec<f64> = stat.lines().next().unwrap_or("").split_whitespace().skip(1).take(8).filter_map(|x| x.parse().ok()).collect();
    let total: f64 = v.iter().sum();
    let idle: f64 = v.iter().skip(3).take(2).sum();
    (total - idle, total)
}

/// A value of /proc/meminfo, in bytes.
fn meminfo(text: &str, key: &str) -> u64 {
    let line = text.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix(':'));
    line.and_then(|l| l.split_whitespace().next()?.parse::<u64>().ok()).unwrap_or(0) * 1024
}

/// Bytes received and sent by the cards `count` accepts, from /proc/net/dev.
fn net_bytes(dev: &str, count: impl Fn(&str) -> bool) -> (f64, f64) {
    dev.lines()
        .filter_map(|l| {
            let (name, v) = l.split_once(':')?;
            let v: Vec<f64> = v.split_whitespace().filter_map(|x| x.parse().ok()).collect();
            count(name.trim()).then(|| Some((*v.first()?, *v.get(8)?))).flatten()
        })
        .fold((0.0, 0.0), |a, b| (a.0 + b.0, a.1 + b.1))
}

fn version(v: u32) -> String {
    format!("{}.{}.{}", v / 1_000_000, v / 1000 % 1000, v % 1000)
}

struct Reading {
    vm: Vm,
    counters: Counters,
    mem: f64,
}

type Params = HashMap<String, String>;

/// libvirt's figures for every VM, in one call. A VM that libvirt is busy
/// with is not waited for, and has fewer.
fn all_stats(hv: &Hypervisor) -> Result<Vec<(String, String, Params)>> {
    let what = sys::VIR_DOMAIN_STATS_STATE
        | sys::VIR_DOMAIN_STATS_CPU_TOTAL
        | sys::VIR_DOMAIN_STATS_BALLOON
        | sys::VIR_DOMAIN_STATS_VCPU
        | sys::VIR_DOMAIN_STATS_INTERFACE
        | sys::VIR_DOMAIN_STATS_BLOCK;
    hv.with(|c| {
        let mut list: *mut sys::virDomainStatsRecordPtr = std::ptr::null_mut();
        let mut out = Vec::new();
        // SAFETY: libvirt fills list with n records, which are read while
        // they are valid, and freed with it.
        unsafe {
            let n = sys::virConnectGetAllDomainStats(c.as_ptr(), what, &mut list, sys::VIR_CONNECT_GET_ALL_DOMAINS_STATS_NOWAIT);
            if n < 0 {
                return Err(crate::hv::err(virt::error::Error::last_error()));
            }
            for r in std::slice::from_raw_parts(list, n as usize) {
                let r = &**r;
                let mut id = [0; 37];
                let name = sys::virDomainGetName(r.dom);
                if name.is_null() || sys::virDomainGetUUIDString(r.dom, id.as_mut_ptr()) < 0 {
                    continue;
                }
                let text = |p| std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned();
                out.push((text(id.as_ptr()), text(name), crate::guest::read_params(r.params, r.nparams).into_iter().collect()));
            }
            sys::virDomainStatsRecordListFree(list);
        }
        Ok(out)
    })
}

fn reading(uuid: String, name: String, p: &Params) -> Reading {
    let num = |k: &str| p.get(k).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
    let sum = |kind: &str, key: &str| (0..num(&format!("{kind}.count")) as usize).map(|i| num(&format!("{kind}.{i}.{key}"))).sum::<f64>();
    let state = VmState::from_number(num("state.state") as u32);
    Reading {
        counters: Counters {
            cpu: num("cpu.time") / 1e9,
            net_in: sum("net", "rx.bytes"),
            net_out: sum("net", "tx.bytes"),
            read: sum("block", "rd.bytes"),
            written: sum("block", "wr.bytes"),
        },
        mem: num("balloon.rss") * 1024.0,
        vm: Vm { uuid, name, state, vcpus: num("vcpu.current") as u32, mem_max: (num("balloon.maximum") * 1024.0) as u64, counted: p.contains_key("net.0.rx.bytes"), now: None },
    }
}

/// What has to be remembered between readings.
#[derive(Default)]
struct Sampler {
    at: Option<Instant>,
    cpu: (f64, f64),
    host: Counters,
    vms: HashMap<String, Counters>,
    /// The five minutes being gathered.
    from: i64,
    gathered: HashMap<String, Vec<Point>>,
}

impl Sampler {
    fn read(&mut self, m: &Metrics, hv: &Hypervisor, cpus: usize, versions: &(String, String)) {
        let t = now();
        let secs = self.at.replace(Instant::now()).map(|a| a.elapsed().as_secs_f64());
        let mut points: Vec<(String, Point)> = Vec::new();

        let vms = all_stats(hv).map(|all| {
            let mut seen = HashMap::new();
            let vms: Vec<Vm> = all
                .into_iter()
                .map(|(uuid, name, p)| {
                    let r = reading(uuid.to_ascii_lowercase(), name, &p);
                    let mut vm = r.vm;
                    // (no CPU time: off, or libvirt was busy with it)
                    if vm.state.is_active() && r.counters.cpu > 0.0 {
                        if let (Some(secs), Some(before)) = (secs, self.vms.get(&vm.uuid))
                            && let Some(d) = r.counters.since(before, secs)
                        {
                            let cpu = (d.cpu * 100.0 / f64::from(vm.vcpus.max(1))).min(100.0);
                            let p = Point { at: t, cpu, mem: r.mem, net_in: d.net_in, net_out: d.net_out, read: d.read, written: d.written };
                            vm.now = Some(p);
                            points.push((vm.uuid.clone(), p));
                        }
                        seen.insert(vm.uuid.clone(), r.counters);
                    }
                    vm
                })
                .collect();
            self.vms = seen;
            vms
        });

        // the host
        let ticks = cpu_ticks(&proc("stat"));
        let physical = |n: &str| std::path::Path::new("/sys/class/net").join(n).join("device").exists();
        let (net_in, net_out) = net_bytes(&proc("net/dev"), physical);
        let counters = Counters { cpu: 0.0, net_in, net_out, read: 0.0, written: 0.0 };
        let mem = proc("meminfo");
        let host = Host {
            cpus,
            load: proc("loadavg").split(' ').take(3).collect::<Vec<_>>().join(" "),
            mem_total: meminfo(&mem, "MemTotal"),
            mem_free: meminfo(&mem, "MemAvailable"),
            swap_total: meminfo(&mem, "SwapTotal"),
            swap_used: meminfo(&mem, "SwapTotal").saturating_sub(meminfo(&mem, "SwapFree")),
            uptime: proc("uptime").split('.').next().and_then(|u| u.parse().ok()).unwrap_or(0),
            kernel: proc("sys/kernel/osrelease").trim().into(),
            libvirt: versions.0.clone(),
            qemu: versions.1.clone(),
            ksm: crate::memory::Ksm::read(),
        };
        if let Some(secs) = secs {
            let total = ticks.1 - self.cpu.1;
            let d = counters.since(&self.host, secs).unwrap_or_default();
            let sum = |f: fn(&Point) -> f64| points.iter().map(|p| f(&p.1)).sum::<f64>();
            let p = Point {
                at: t,
                cpu: if total > 0.0 { ((ticks.0 - self.cpu.0) * 100.0 / total).clamp(0.0, 100.0) } else { 0.0 },
                mem: host.mem_total.saturating_sub(host.mem_free) as f64,
                net_in: d.net_in,
                net_out: d.net_out,
                read: sum(|p| p.read),
                written: sum(|p| p.written),
            };
            points.push((HOST.into(), p));
        }
        // (only where it is used: elsewhere there is nothing to draw)
        if let Some(k) = host.ksm.filter(|k| k.on || k.tuned || k.saved > 0) {
            points.push((KSM.into(), Point { at: t, mem: k.saved as f64, ..Default::default() }));
        }
        self.cpu = ticks;
        self.host = counters;

        for (s, p) in &points {
            self.gathered.entry(s.clone()).or_default().push(*p);
        }
        let mut i = m.lock();
        i.read_at = t;
        i.host = host;
        match vms {
            Ok(v) => (i.vms, i.error) = (v, None),
            Err(e) => {
                i.vms.iter_mut().for_each(|v| v.now = None);
                i.error = Some(format!("{e:#}"));
            }
        }
        for (s, p) in points {
            i.hour.entry(s).or_default().push_back(p);
        }
        i.hour.retain(|_, h| {
            while h.front().is_some_and(|p| p.at < t - HOUR - 60) {
                h.pop_front();
            }
            !h.is_empty()
        });
    }

    /// The five minutes that are over, if they are.
    fn over(&mut self) -> Option<(i64, Vec<(String, Vec<Point>)>)> {
        let from = now().div_euclid(FINE.0) * FINE.0;
        if self.from == 0 {
            self.from = from;
        }
        if self.from == from {
            return None;
        }
        let done = (self.from, self.gathered.drain().collect());
        self.from = from;
        Some(done)
    }
}

/// Starts reading, on a thread and a libvirt connection of its own, so
/// that nobody waits for it.
pub fn start(m: Arc<Metrics>, db: Arc<Mutex<Connection>>, uri: String) {
    std::thread::spawn(move || {
        let hv = Hypervisor::new(&uri);
        let cpus = std::fs::read_to_string("/proc/stat").map(|s| s.lines().filter(|l| l.starts_with("cpu")).count().saturating_sub(1)).unwrap_or(1);
        let mut s = Sampler::default();
        let mut round = 0u64;
        let mut versions = (String::new(), String::new());
        loop {
            let begun = Instant::now();
            if versions.0.is_empty() {
                versions = hv.with(|c| Ok((c.lib_version().map(version).unwrap_or_default(), c.hyp_version().map(version).unwrap_or_default()))).unwrap_or_default();
            }
            s.read(&m, &hv, cpus, &versions);
            if round % 6 == 0 {
                let all = crate::storage::list(&db.lock().unwrap_or_else(|p| p.into_inner())).unwrap_or_default();
                let found = all
                    .into_iter()
                    .map(|l| StorageUse {
                        space: if l.check().is_ok() { l.space() } else { None },
                        promised: hv.contents(&l).map(|c| c.promised).unwrap_or(0),
                        id: l.id,
                        name: l.name,
                    })
                    .collect();
                m.lock().storage = found;
            }
            round += 1;
            if let Some((at, mut done)) = s.over() {
                for l in m.storage() {
                    if let Some(space) = &l.space {
                        done.push((format!("storage:{}", l.id), vec![Point { at, mem: space.used() as f64, ..Default::default() }]));
                    }
                }
                if let Err(e) = store(&mut db.lock().unwrap_or_else(|p| p.into_inner()), at, &done) {
                    eprintln!("vmpired: warning: the figures cannot be stored: {e:#}");
                }
            }
            std::thread::sleep(Duration::from_secs(EVERY as u64).saturating_sub(begun.elapsed()));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proc_files() {
        assert_eq!(cpu_ticks("cpu  100 5 50 800 40 3 2 0 90 0\ncpu0 1 1 1 1\n"), (160.0, 1000.0));
        assert_eq!(meminfo("MemTotal:       1000 kB\nMemAvailable:    400 kB\n", "MemAvailable"), 409_600);
        let dev = "Inter-|   Receive\n face |bytes\n  eth0: 10 1 0 0 0 0 0 0 20 1 0 0 0 0 0 0\nvnet0: 5 1 0 0 0 0 0 0 5 1 0 0 0 0 0 0\n";
        assert_eq!(net_bytes(dev, |n| n == "eth0"), (10.0, 20.0));
        assert_eq!(version(12_005_000), "12.5.0");
    }

    #[test]
    fn vm_figures() {
        let p: Params = [("state.state", "1"), ("cpu.time", "5000000000"), ("vcpu.current", "2"), ("balloon.rss", "1024"), ("balloon.maximum", "4096"),
            ("net.count", "2"), ("net.0.rx.bytes", "10"), ("net.1.rx.bytes", "5"), ("block.count", "1"), ("block.0.wr.bytes", "7")]
            .iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        let r = reading("u".into(), "v".into(), &p);
        assert_eq!((r.vm.state, r.vm.vcpus, r.vm.mem_max, r.mem), (VmState::Running, 2, 4 << 20, 1048576.0));
        assert_eq!((r.counters.cpu, r.counters.net_in, r.counters.written), (5.0, 15.0, 7.0));
        let before = Counters { cpu: 4.0, net_in: 100.0, ..Default::default() };
        let d = r.counters.since(&before, 10.0).unwrap();
        assert_eq!((d.cpu, d.net_in), (0.1, 0.0));
        assert!(Counters::default().since(&before, 10.0).is_none(), "restarted");
    }

    #[test]
    fn averages() {
        let mut db = crate::db::open_memory().unwrap();
        let p = |cpu, n| vec![Point { cpu, ..Default::default() }; n];
        let at = now().div_euclid(COARSE.0) * COARSE.0;
        store(&mut db, at, &[("v".into(), p(10.0, 30))]).unwrap();
        // on for a third of these five minutes
        store(&mut db, at + 300, &[("v".into(), p(50.0, 10))]).unwrap();
        let c = stored(&db, "v", COARSE.0, at).unwrap();
        assert_eq!((c.len(), c[0].cpu), (1, 20.0));
        let secs: i64 = db.query_row("SELECT secs FROM metrics WHERE step = 7200", [], |r| r.get(0)).unwrap();
        assert_eq!(secs, 400);
        store(&mut db, at + 27 * HOUR, &[]).unwrap();
        assert_eq!((stored(&db, "v", FINE.0, 0).unwrap().len(), stored(&db, "v", COARSE.0, 0).unwrap().len()), (0, 1));
    }

    #[test]
    fn drawing() {
        let end = 1_000_000_000;
        // a gap in the middle
        let d: Vec<(i64, f64)> = (0..360).filter(|i| !(100..200).contains(i)).map(|i| (end - i * 10, 50.0)).collect();
        let g = Graph::new("CPU", &["CPU"], Some(100.0), percent, &[d], Range::Hour, end);
        assert_eq!((g.lines[0].line.matches('M').count(), g.top.as_str(), g.lines[0].average.as_str()), (2, "100%", "50%"));
        assert!(g.lines[0].line.contains(",40.0") && !g.empty());
        assert!(Graph::new("x", &["x"], None, rate, &[vec![]], Range::Day, end).empty());
        assert_eq!((round_up(3000.0), round_up(1100.0 * 1024.0)), (5.0 * 1024.0, 2.0 * 1024.0 * 1024.0));
        assert_eq!((percent(0.0), percent(3.21), percent(99.7)), ("0%".into(), "3.2%".into(), "100%".into()));
    }
}
