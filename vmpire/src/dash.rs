//! The dashboard, and what VMs and pools use and who is on them.

use crate::accounts::{self, Login};
use crate::db::now;
use crate::log;
use crate::metrics::{Graph, Host, Point, Range, StorageUse, Vm, percent, rate};
use crate::hv::{VmState, size_label};
use crate::people::{HostLogin, Seen};
use crate::web::{Act, Auth, COOKIE, Chrome, Open, S, blocking, chrome, denied, render, vm_role};
use askama::Template;
use axum::extract::{Form, Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum_extra::extract::cookie::CookieJar;
use serde::Deserialize;

pub(crate) fn routes() -> axum::Router<S> {
    axum::Router::new()
        .route("/dashboard", get(page))
        .route("/release-notes", get(crate::release_notes::page))
        .route("/dashboard/now", get(now_part))
        .route("/dashboard/graphs", get(graphs_part))
        .route("/dashboard/people", get(people_part))
        .route("/dashboard/log", get(log_part))
        .route("/dashboard/end-login", post(end_login))
        .route("/vms/{uuid}/usage", get(vm_usage))
        .route("/pools/{name}/usage", get(pool_usage))
}

/// A time today, or with its date.
fn when(t: i64) -> String {
    let day = |t| log::local(t, c"%Y-%m-%d");
    if day(t) == day(now()) { log::local(t, c"%H:%M") } else { log::local(t, c"%b %e, %H:%M") }
}

fn uptime(secs: i64) -> String {
    match secs / 86400 {
        0 => log::duration(secs),
        1 => format!("1 day {} h", secs % 86400 / 3600),
        d => format!("{d} days {} h", secs % 86400 / 3600),
    }
}

// ---- now ----

struct Busy {
    name: &'static str,
    /// (UUID, name, use)
    vms: Vec<(String, String, String)>,
}

/// The five that use the most of something.
fn busiest(vms: &[Vm], name: &'static str, get: impl Fn(&Vm) -> f64, label: impl Fn(f64) -> String) -> Busy {
    let mut v: Vec<(f64, &Vm)> = vms.iter().filter(|v| v.now.is_some()).map(|v| (get(v), v)).filter(|v| v.0 > 0.0).collect();
    v.sort_by(|a, b| b.0.total_cmp(&a.0));
    Busy { name, vms: v.into_iter().take(5).map(|(n, v)| (v.uuid.clone(), v.name.clone(), label(n))).collect() }
}

struct PoolUse {
    name: String,
    vms: usize,
    running: usize,
    total: Total,
}

/// What some VMs use together.
#[derive(Default, Clone, Copy)]
struct Total {
    /// Percent of the host's CPUs.
    cpu: f64,
    sum: Point,
}

impl Total {
    fn of<'a>(vms: impl Iterator<Item = &'a Vm>, cpus: usize) -> Total {
        let mut t = Total::default();
        for v in vms {
            t.cpu += v.cores() * 100.0 / cpus.max(1) as f64;
            if let Some(p) = v.now {
                t.sum.mem += p.mem;
                t.sum.net_in += p.net_in;
                t.sum.net_out += p.net_out;
                t.sum.read += p.read;
                t.sum.written += p.written;
            }
        }
        t
    }
    fn cpu_label(&self) -> String {
        percent(self.cpu)
    }
}

#[derive(Template)]
#[template(path = "dash_now.html")]
struct Now {
    attention: Vec<String>,
    h: Host,
    p: Option<Point>,
    /// Memory promised to the running VMs.
    promised: u64,
    running: usize,
    paused: usize,
    off: usize,
    crashed: usize,
    busy: Vec<Busy>,
    pools: Vec<PoolUse>,
    storage: Vec<StorageUse>,
}

impl Now {
    fn uptime(&self) -> String {
        uptime(self.h.uptime)
    }
    fn size(&self, b: impl std::borrow::Borrow<u64>) -> String {
        size_label(*b.borrow())
    }
    fn mem_used(&self) -> u64 {
        self.h.mem_total.saturating_sub(self.h.mem_free)
    }
}

/// What an administrator should look at.
fn attention(h: &Host, vms: &[Vm], storage: Vec<String>, trouble: Option<String>) -> Vec<String> {
    let mut out: Vec<String> = trouble.into_iter().chain(storage).collect();
    if h.mem_total > 0 && h.mem_free < h.mem_total / 10 {
        out.push(format!("The host's memory is nearly used up: {} of {} is free.", size_label(h.mem_free), size_label(h.mem_total)));
    }
    out.extend(vms.iter().filter(|v| v.state == VmState::Crashed).map(|v| format!("The VM {} has crashed.", v.name)));
    out
}

async fn now_of(st: &S) -> Now {
    let st = st.clone();
    blocking(move || {
        let (h, p) = st.metrics.host();
        let vms = st.metrics.vms();
        let (all, pools) = {
            let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
            (
                crate::storage::list(&db).unwrap_or_default(),
                crate::pools::list(&db).unwrap_or_default(),
            )
        };
        // (reports that could not be mailed, while mailing them is on)
        let unsent = st.post.as_ref().and_then(|_| crate::report::unsent(&st.db.lock().unwrap_or_else(|p| p.into_inner())));
        let unsent = unsent.map(|(m, e)| format!("The report of {m} could not be mailed: {e}."));
        let count = |f: fn(VmState) -> bool| vms.iter().filter(|v| f(v.state)).count();
        let cpus = h.cpus;
        let mut pools: Vec<PoolUse> = pools
            .into_iter()
            .map(|p| {
                let of: Vec<&Vm> = vms.iter().filter(|v| p.vms.iter().any(|x| x.1.eq_ignore_ascii_case(&v.uuid))).collect();
                PoolUse { name: p.name, vms: p.vms.len(), running: of.iter().filter(|v| v.state.is_active()).count(), total: Total::of(of.into_iter(), cpus) }
            })
            .collect();
        pools.sort_by(|a, b| b.total.cpu.total_cmp(&a.total.cpu).then(b.running.cmp(&a.running)));
        let of = |f: fn(&Point) -> f64| move |v: &Vm| v.now.as_ref().map(f).unwrap_or(0.0);
        Ok(Now {
            attention: attention(&h, &vms, crate::storage::warnings(&all).into_iter().chain(unsent).collect(), st.metrics.trouble()),
            promised: vms.iter().filter(|v| v.state.is_active()).map(|v| v.mem_max).sum(),
            running: count(|s| matches!(s, VmState::Running | VmState::ShuttingDown)),
            paused: count(|s| matches!(s, VmState::Paused | VmState::Suspended)),
            off: count(|s| matches!(s, VmState::ShutOff | VmState::Other)),
            crashed: count(|s| s == VmState::Crashed),
            busy: vec![
                busiest(&vms, "CPU, of the host's", |v| v.cores() * 100.0 / cpus.max(1) as f64, percent),
                busiest(&vms, "Memory", of(|p| p.mem), |b| size_label(b as u64)),
                busiest(&vms, "Disk", of(Point::disk), rate),
                busiest(&vms, "Network", of(Point::net), rate),
            ],
            pools,
            storage: st.metrics.storage(),
            h,
            p,
        })
    })
    .await
    .unwrap_or_else(|e| Now {
        attention: vec![format!("{e:#}")],
        h: Host::default(),
        p: None,
        promised: 0,
        running: 0,
        paused: 0,
        off: 0,
        crashed: 0,
        busy: vec![],
        pools: vec![],
        storage: vec![],
    })
}

// ---- graphs ----

#[derive(Deserialize, Default)]
pub(crate) struct RangeQuery {
    #[serde(default)]
    range: String,
}

#[derive(Template)]
#[template(path = "dash_graphs.html")]
struct Graphs {
    range: Range,
    graphs: Vec<Graph>,
}

async fn graphs_of(st: &S, range: Range) -> Graphs {
    let st = st.clone();
    let graphs = blocking(move || Ok(st.metrics.graphs(&st.db, None, range))).await.unwrap_or_default();
    Graphs { range, graphs }
}

// ---- who is where ----

#[derive(Template)]
#[template(path = "dash_people.html")]
struct People {
    logins: Vec<Login>,
    /// Open consoles and desktops, with the VM's name.
    open: Vec<(Open, String)>,
    seen: Seen,
    notice: Option<String>,
    error: Option<String>,
}

impl People {
    fn when(&self, t: &i64) -> String {
        when(*t)
    }
    /// "now", or how long ago.
    fn ago(&self, t: &i64) -> String {
        let s = now() - t;
        if s < 60 { "just now".into() } else { format!("{} ago", log::duration(s)) }
    }
    fn times(&self, l: &HostLogin) -> String {
        if l.times > 1 { format!(" × {}", l.times) } else { String::new() }
    }
}

fn people(st: &S, token: &str, notice: Option<String>, error: Option<String>) -> People {
    let logins = {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        accounts::logins(&db, token).unwrap_or_default()
    };
    let name = |u: &str| st.metrics.vm(u).map(|v| v.name).unwrap_or_else(|| u.to_string());
    let open = st.live.open().into_iter().map(|o| { let n = name(&o.vm); (o, n) }).collect();
    People { logins, open, seen: st.people.look(), notice, error }
}

fn token(jar: &CookieJar) -> String {
    jar.get(COOKIE).map(|c| c.value().to_string()).unwrap_or_default()
}

#[derive(Deserialize)]
struct EndForm {
    id: i64,
    since: i64,
}

async fn end_login(State(st): State<S>, Auth(s): Auth, jar: CookieJar, Form(f): Form<EndForm>) -> Response {
    if !s.user.is_admin() {
        return denied();
    }
    let r = {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        accounts::end_login(&db, f.id, f.since)
    };
    let (notice, error) = match r {
        Ok(name) => {
            Act::new(&st, &s, "login", "End login", &name).ok("");
            (Some(format!("Ended {name}'s login. Consoles and desktops opened with it close within half a minute.")), None)
        }
        Err(e) => (None, Some(format!("{e:#}"))),
    };
    render(people(&st, &token(&jar), notice, error))
}

// ---- the page ----

#[derive(Template)]
#[template(path = "dash.html")]
struct Page {
    c: Chrome,
    now: Now,
    graphs: Graphs,
    people: People,
    log: Latest,
}

#[derive(Template)]
#[template(path = "dash_log.html")]
struct Latest {
    log: Vec<log::Entry>,
}

fn latest(st: &S) -> Latest {
    let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
    Latest { log: log::find(&db, &log::Filter::default(), 8).unwrap_or_default() }
}

async fn log_part(State(st): State<S>, Auth(s): Auth) -> Response {
    if s.user.is_admin() { render(latest(&st)) } else { denied() }
}

async fn page(State(st): State<S>, Auth(s): Auth, jar: CookieJar) -> Response {
    if !s.user.is_admin() {
        return denied();
    }
    let (now, graphs) = (now_of(&st).await, graphs_of(&st, Range::Hour).await);
    let people = people(&st, &token(&jar), None, None);
    let log = latest(&st);
    render(Page { log, c: chrome(&st, s, "dashboard").await, now, graphs, people })
}

async fn now_part(State(st): State<S>, Auth(s): Auth) -> Response {
    if s.user.is_admin() { render(now_of(&st).await) } else { denied() }
}

async fn graphs_part(State(st): State<S>, Auth(s): Auth, Query(q): Query<RangeQuery>) -> Response {
    if s.user.is_admin() { render(graphs_of(&st, Range::parse(&q.range)).await) } else { denied() }
}

async fn people_part(State(st): State<S>, Auth(s): Auth, jar: CookieJar) -> Response {
    if s.user.is_admin() { render(people(&st, &token(&jar), None, None)) } else { denied() }
}

// ---- a VM ----

#[derive(Template)]
#[template(path = "vm_usage.html")]
struct VmUsage {
    vm: Vm,
    range: Range,
    graphs: Vec<Graph>,
    /// For those who manage it: who has it open.
    open: Option<Vec<Open>>,
    admin: bool,
}

impl VmUsage {
    fn when(&self, t: &i64) -> String {
        when(*t)
    }
    fn given(&self) -> String {
        size_label(self.vm.mem_max)
    }
}

async fn vm_usage(State(st): State<S>, Auth(s): Auth, Path(uuid): Path<String>, Query(q): Query<RangeQuery>) -> Response {
    let role = match vm_role(&st, &s, &uuid) {
        Ok(r) => r,
        Err(r) => return r,
    };
    // (not read yet, or gone: the page asks again)
    let Some(vm) = st.metrics.vm(&uuid) else { return StatusCode::NO_CONTENT.into_response() };
    let range = Range::parse(&q.range);
    let (st2, vm2) = (st.clone(), vm.clone());
    let graphs = blocking(move || Ok(st2.metrics.graphs(&st2.db, Some(&vm2), range))).await.unwrap_or_default();
    render(VmUsage { open: role.manages().then(|| st.live.on(&uuid)), vm, range, graphs, admin: s.user.is_admin() })
}

// ---- a pool ----

struct PoolVm {
    vm: Vm,
    open: Vec<Open>,
    users: Vec<String>,
}

#[derive(Template)]
#[template(path = "pool_usage.html")]
struct PoolUsage {
    name: String,
    total: Total,
    rows: Vec<PoolVm>,
    in_use: usize,
}

async fn pool_usage(State(st): State<S>, Auth(s): Auth, Path(name): Path<String>) -> Response {
    if !s.user.is_admin() {
        return denied();
    }
    let pool = {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        crate::pools::get(&db, &name)
    };
    let Ok(pool) = pool else { return StatusCode::NO_CONTENT.into_response() };
    let seen = st.people.look();
    let rows: Vec<PoolVm> = pool
        .vms
        .iter()
        .filter_map(|(_, u)| st.metrics.vm(u))
        .filter(|v| v.state.is_active())
        .map(|vm| PoolVm {
            open: st.live.on(&vm.uuid),
            users: seen.guests.iter().find(|g| g.uuid.eq_ignore_ascii_case(&vm.uuid)).map(|g| g.users.clone()).unwrap_or_default(),
            vm,
        })
        .collect();
    let total = Total::of(rows.iter().map(|r| &r.vm), st.metrics.host().0.cpus);
    let in_use = rows.iter().filter(|r| !r.open.is_empty() || !r.users.is_empty()).count();
    render(PoolUsage { name: pool.name, total, rows, in_use })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vm(name: &str, state: VmState, vcpus: u32, cpu: f64, mem: f64) -> Vm {
        let now = state.is_active().then(|| Point { cpu, mem, ..Default::default() });
        Vm { uuid: name.into(), name: name.into(), state, vcpus, mem_max: 1 << 30, counted: true, now }
    }

    #[test]
    fn what_needs_attention() {
        let mut h = Host { mem_total: 100 << 30, mem_free: 50 << 30, ..Default::default() };
        let ok = vm("a", VmState::Running, 1, 1.0, 1.0);
        assert!(attention(&h, std::slice::from_ref(&ok), vec![], None).is_empty());
        h.mem_free = 5 << 30;
        let all = attention(&h, &[ok, vm("b", VmState::Crashed, 1, 0.0, 0.0)], vec!["big is missing.".into()], None);
        assert_eq!(all.len(), 3);
        assert!(all[1].contains("5 GiB of 100 GiB") && all[2].contains(" b "));
    }

    #[test]
    fn sums() {
        // half of 4 CPUs is more than all of one
        let v = [vm("small", VmState::Running, 1, 100.0, 5.0), vm("large", VmState::Running, 4, 50.0, 3.0), vm("off", VmState::ShutOff, 8, 0.0, 0.0)];
        let b = busiest(&v, "CPU", Vm::cores, percent);
        assert_eq!(b.vms.iter().map(|x| x.1.as_str()).collect::<Vec<_>>(), ["large", "small"]);
        let t = Total::of(v.iter(), 6);
        assert_eq!((t.cpu, t.sum.mem), (50.0, 8.0));
        assert_eq!((uptime(90_000), uptime(200_000), uptime(120)), ("1 day 1 h".into(), "2 days 7 h".into(), "2 min".into()));
    }
}
