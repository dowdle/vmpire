//! The web interface: axum routes, askama pages, htmx partials.

use crate::access::{self, Role};
use crate::accounts::{self, Level, Session, User};
use crate::edit::Edit;
use crate::hv::{Action, Hypervisor, IsoFile, VmDetails, VmSummary};
use crate::log;
use crate::spec::{Firmware, Net, OsKind, VmSpec};
use crate::storage;
use anyhow::Context;
use askama::Template;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, DefaultBodyLimit, Form, FromRequestParts, Multipart, Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header, request::Parts};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Router, middleware};
use axum_extra::extract::cookie::{Cookie, CookieJar, SameSite};
use rusqlite::Connection;
use serde::Deserialize;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::io::AsyncWriteExt;

pub(crate) const COOKIE: &str = "vmpire_session";

pub struct AppState {
    pub db: Arc<Mutex<Connection>>,
    pub hv: Arc<Hypervisor>,
    /// Where uploaded ISO files go (the vmpire-iso pool's directory).
    pub isos_dir: PathBuf,
    /// The system's noVNC (its core/ and vendor/ are served).
    pub novnc_dir: PathBuf,
    /// Desktops through this host, unless turned off.
    pub desktops: Option<crate::desktop::Desktops>,
    /// Who is connected to which VM now.
    pub live: Live,
    pub metrics: Arc<crate::metrics::Metrics>,
    pub people: Arc<crate::people::People>,
    /// How long the activity log goes back.
    pub log_days: u32,
    /// Where monthly reports are mailed, if anywhere.
    pub post: Option<crate::report::Post>,
    /// The service that works on the VMs' disks.
    pub helper: crate::helper::Helper,
}

pub(crate) type S = Arc<AppState>;

pub fn router(state: S) -> Router {
    Router::new()
        .route("/", get(home))
        .merge(crate::dash::routes())
        .route("/login", get(login_page).post(login))
        .route("/logout", post(logout))
        .route("/vms", get(vms_page))
        .route("/vms/table", get(vms_table))
        .route("/vms/new", get(new_vm_page).post(new_vm))
        .route("/vms/{uuid}", get(vm_page))
        .route("/vms/{uuid}/status", get(vm_status))
        .route("/vms/{uuid}/hw", get(vm_hw))
        .route("/vms/{uuid}/guest", get(vm_guest))
        .route("/vms/{uuid}/reach", get(vm_reach))
        .route("/vms/{uuid}/rdp", get(vm_rdp))
        .route("/vms/{uuid}/desktop", get(vm_desktop))
        .route("/vms/{uuid}/hw/{op}", post(vm_edit))
        .route("/vms/{uuid}/delete", post(vm_delete))
        .route("/vms/{uuid}/access/{op}", post(vm_access_op))
        .route("/vms/{uuid}/template", post(vm_make_template))
        .route("/templates", get(templates_page))
        .route("/vms/new-from-template", post(new_vm_from_template))
        .route("/pools", get(pools_page))
        .route("/pools/new", post(pool_new))
        .route("/pools/{name}", get(pool_page))
        .route("/pools/{name}/bulk", get(pool_bulk))
        .route("/pools/{name}/{op}", post(pool_op))
        .route("/templates/delete", post(template_delete))
        .route("/vms/{uuid}/{action}", post(vm_action))
        .route("/vms/{uuid}/console", get(console_page))
        .route("/vms/{uuid}/console/ws", get(console_ws))
        .route("/novnc/{*path}", get(novnc_file))
        .route("/users", get(users_page))
        .route("/users/{op}", post(users_op))
        .route("/groups", get(groups_page))
        .route("/groups/{op}", post(groups_op))
        .route("/account", get(account_page))
        .route("/account/password", post(account_password))
        .route("/log", get(log_page))
        .route("/log.csv", get(log_csv))
        .route("/reports", get(reports_page))
        .route("/reports/make", post(report_make))
        .route("/reports/{month}", get(report_page))
        .route("/reports/{month}/text", get(report_text))
        .route("/reports/{month}/send", post(report_send))
        .route("/vms/{uuid}/log", get(vm_log))
        .route("/storage", get(storage_page))
        .route("/storage/{op}", post(storage_op))
        .route("/templates/move", post(template_move))
        .route("/isos", get(isos_page))
        .route("/isos/upload", post(iso_upload).layer(DefaultBodyLimit::disable()))
        .route("/isos/delete", post(iso_delete))
        .route("/assets/htmx.min.js", get(|| asset("text/javascript", include_str!("../assets/htmx.min.js"))))
        .route("/favicon.ico", get(|| asset("image/svg+xml", include_str!("../../data/logo/vmpire-mark.svg"))))
        .route("/assets/touch-icon.png", get(|| asset("image/png", &include_bytes!("../assets/touch-icon.png")[..])))
        .route("/assets/wordmark.png", get(|| asset("image/png", &include_bytes!("../assets/wordmark.png")[..])))
        .route("/assets/mark.svg", get(|| asset("image/svg+xml", include_str!("../../data/logo/vmpire-mark.svg"))))
        .route("/assets/console.js", get(|| asset("text/javascript", include_str!("../assets/console.js"))))
        .route("/assets/app.js", get(|| asset("text/javascript", include_str!("../assets/app.js"))))
        .route("/assets/style.css", get(|| asset("text/css", include_str!("../assets/style.css"))))
        .layer(middleware::map_response(security_headers))
        .with_state(state)
}

/// Administrators start with the dashboard, users with their VMs.
async fn home(Auth(s): Auth) -> Redirect {
    Redirect::to(if s.user.is_admin() { "/dashboard" } else { "/vms" })
}

async fn asset(kind: &'static str, body: impl IntoResponse) -> Response {
    ([(header::CONTENT_TYPE, kind), (header::CACHE_CONTROL, "max-age=3600")], body).into_response()
}

async fn security_headers(mut r: Response) -> Response {
    let h = r.headers_mut();
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'self'; style-src 'self'; script-src 'self'; img-src 'self' data:; \
             connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'",
        ),
    );
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(header::REFERRER_POLICY, HeaderValue::from_static("same-origin"));
    h.insert(header::STRICT_TRANSPORT_SECURITY, HeaderValue::from_static("max-age=31536000"));
    if !h.contains_key(header::CACHE_CONTROL) {
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    r
}

/// Runs blocking work (libvirt calls) off the async threads.
pub(crate) async fn blocking<T: Send + 'static>(f: impl FnOnce() -> anyhow::Result<T> + Send + 'static) -> anyhow::Result<T> {
    tokio::task::spawn_blocking(f).await.map_err(|e| anyhow::anyhow!("{e}"))?
}

pub(crate) fn render(t: impl Template) -> Response {
    match t.render() {
        Ok(s) => Html(s).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("template error: {e}")).into_response(),
    }
}

// ---- the activity log ----

/// The address a request came from.
pub(crate) fn peer(c: Option<&ConnectInfo<SocketAddr>>) -> String {
    c.map(|c| c.0.ip().to_canonical().to_string()).unwrap_or_default()
}

/// Something a user does, for the activity log: made before, so that it
/// knows the names of what may be gone after, and written when it ends.
#[derive(Clone)]
pub(crate) struct Act {
    db: Arc<Mutex<Connection>>,
    e: log::Entry,
}

impl Act {
    pub(crate) fn new(st: &S, s: &Session, kind: &str, what: &str, object: &str) -> Act {
        let e = log::Entry {
            user: s.user.username.clone(),
            address: s.address.clone(),
            kind: kind.into(),
            what: what.into(),
            object: object.into(),
            ..Default::default()
        };
        Act { db: st.db.clone(), e }
    }

    /// About a VM there is, which is named.
    pub(crate) async fn on_vm(st: &S, s: &Session, kind: &str, what: &str, uuid: &str) -> Act {
        let (hv, u) = (st.hv.clone(), uuid.to_string());
        let name = blocking(move || Ok(hv.get(&u)?.name)).await.unwrap_or_default();
        Act::new(st, s, kind, what, &name).vm(uuid)
    }

    fn vm(mut self, uuid: &str) -> Act {
        self.e.vm = Some(uuid.to_string());
        self
    }

    /// (Not while the database is locked.)
    fn write(mut self, ok: bool, detail: &str) {
        self.e.ok = ok;
        self.e.detail = detail.into();
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        log::write(&db, &self.e, log::to_stderr);
    }

    pub(crate) fn ok(self, detail: &str) {
        self.write(true, detail);
    }

    pub(crate) fn end<E: std::fmt::Display>(self, r: &Result<String, E>) {
        match r {
            Ok(m) => self.write(true, m),
            Err(e) => self.write(false, &format!("{e:#}")),
        }
    }
}

/// The consoles and desktops that are open: how many times each user has
/// each, and since when.
#[derive(Default)]
pub struct Live(Mutex<HashMap<(String, String, String, String), (u32, i64)>>);

/// Someone's open console or desktop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Open {
    pub user: String,
    pub address: String,
    pub what: &'static str,
    pub vm: String,
    pub since: i64,
}

impl Live {
    /// All that are open, the newest first.
    pub fn open(&self) -> Vec<Open> {
        let live = self.0.lock().unwrap_or_else(|p| p.into_inner());
        let mut v: Vec<Open> = live
            .iter()
            .map(|((user, address, closed, vm), (_, since))| Open {
                user: user.clone(),
                address: address.clone(),
                what: if closed.ends_with("desktop") { "desktop" } else { "console" },
                vm: vm.clone(),
                since: *since,
            })
            .collect();
        v.sort_by(|a, b| b.since.cmp(&a.since).then_with(|| a.user.cmp(&b.user)));
        v
    }

    /// Those of one VM.
    pub fn on(&self, uuid: &str) -> Vec<Open> {
        let mut v = self.open();
        v.retain(|o| o.vm.eq_ignore_ascii_case(uuid));
        v
    }
}

/// What to be told before stopping VMs others have open: who, for those
/// who may know, else only that someone does.
fn in_use(open: &[Open], me: &str, names: bool) -> Option<String> {
    let mut who: Vec<&str> = open.iter().filter(|o| o.user != me).map(|o| o.user.as_str()).collect();
    who.sort_unstable();
    who.dedup();
    match who.len() {
        0 => None,
        _ if !names => Some("Someone else is connected to it now.".into()),
        1 => Some(format!("{} is connected now.", who[0])),
        _ => Some(format!("{} are connected now.", who.join(", "))),
    }
}

/// An open console or desktop, until dropped. A second window, or another
/// of a desktop page's connections, is part of the first.
pub(crate) struct Connected {
    st: S,
    key: (String, String, String, String),
    closed: Act,
}

pub(crate) fn connected(st: &S, opened: Act, closed: &str) -> Connected {
    let e = &opened.e;
    let key = (e.user.clone(), e.address.clone(), closed.to_string(), e.vm.clone().unwrap_or_default());
    let mut gone = opened.clone();
    gone.e.what = closed.into();
    let first = {
        let mut live = st.live.0.lock().unwrap_or_else(|p| p.into_inner());
        let n = live.entry(key.clone()).or_insert((0, crate::db::now()));
        n.0 += 1;
        n.0 == 1
    };
    if first {
        opened.ok("");
    }
    Connected { st: st.clone(), key, closed: gone }
}

impl Drop for Connected {
    fn drop(&mut self) {
        let since = {
            let mut live = self.st.live.0.lock().unwrap_or_else(|p| p.into_inner());
            let Some(n) = live.get_mut(&self.key) else { return };
            n.0 -= 1;
            if n.0 > 0 {
                return;
            }
            live.remove(&self.key).map(|n| n.1).unwrap_or_default()
        };
        self.closed.clone().ok(&format!("open for {}", log::duration(crate::db::now() - since)));
    }
}

#[derive(Deserialize, Default, Clone)]
#[serde(default)]
struct LogQuery {
    user: String,
    kind: String,
    q: String,
    from: String,
    to: String,
    failed: String,
    before: Option<i64>,
}

impl LogQuery {
    fn filter(&self) -> anyhow::Result<log::Filter> {
        let day = |d: &str, plus| (!d.is_empty()).then(|| log::day_start(d, plus)).transpose();
        Ok(log::Filter {
            user: self.user.clone(),
            kind: self.kind.clone(),
            text: self.q.clone(),
            since: day(&self.from, 0)?,
            until: day(&self.to, 1)?,
            failed: self.failed == "yes",
            vm: None,
            before: self.before,
        })
    }

    /// The same search, as a link's parameters.
    fn link(&self) -> String {
        let f = [("user", &self.user), ("kind", &self.kind), ("q", &self.q), ("from", &self.from), ("to", &self.to), ("failed", &self.failed)];
        f.iter().filter(|(_, v)| !v.is_empty()).map(|(k, v)| format!("{k}={}", urlencode(v))).collect::<Vec<_>>().join("&")
    }
}

#[derive(Template)]
#[template(path = "log.html")]
struct LogPage {
    c: Chrome,
    q: LogQuery,
    users: Vec<String>,
    kinds: [(&'static str, &'static str); log::KINDS.len()],
    entries: Vec<log::Entry>,
    /// Where older entries go on from.
    older: Option<i64>,
    days: u32,
    zone: String,
    error: Option<String>,
}

const LOG_PAGE: usize = 100;

async fn log_page(State(st): State<S>, Auth(s): Auth, Query(q): Query<LogQuery>) -> Response {
    if !s.user.is_admin() {
        return denied();
    }
    let (st2, q2) = (st.clone(), q.clone());
    let r = blocking(move || {
        let f = q2.filter()?;
        let db = st2.db.lock().unwrap_or_else(|p| p.into_inner());
        Ok((log::find(&db, &f, LOG_PAGE + 1)?, log::users(&db)?))
    })
    .await;
    let (mut entries, users, error) = match r {
        Ok((e, u)) => (e, u, None),
        Err(e) => (vec![], vec![], Some(format!("{e:#}"))),
    };
    let more = entries.len() > LOG_PAGE;
    entries.truncate(LOG_PAGE);
    let older = entries.last().filter(|_| more).map(|e| e.id);
    let zone = log::local(crate::db::now(), c"%Z");
    render(LogPage { days: st.log_days, c: chrome(&st, s, "log").await, q, users, kinds: log::KINDS, entries, older, zone, error })
}

async fn log_csv(State(st): State<S>, Auth(s): Auth, Query(q): Query<LogQuery>) -> Response {
    if !s.user.is_admin() {
        return denied();
    }
    let r = blocking(move || {
        let f = q.filter()?;
        let all = {
            let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
            log::find(&db, &f, i64::MAX as usize)?
        };
        Ok(log::csv(&all))
    })
    .await;
    match r {
        Ok(csv) => {
            let name = format!("attachment; filename=\"vmpire-log-{}.csv\"", log::local(crate::db::now(), c"%Y-%m-%d"));
            ([(header::CONTENT_TYPE, "text/csv; charset=utf-8".to_string()), (header::CONTENT_DISPOSITION, name)], csv).into_response()
        }
        Err(e) => (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

// ---- monthly reports ----

#[derive(Template)]
#[template(path = "report_list.html")]
struct ReportList {
    reports: Vec<crate::report::Report>,
    post: Option<crate::report::Post>,
    notice: Option<String>,
    error: Option<String>,
}

#[derive(Template)]
#[template(path = "reports.html")]
struct ReportsPage {
    c: Chrome,
    list: ReportList,
}

#[derive(Template)]
#[template(path = "report.html")]
struct ReportPage {
    c: Chrome,
    r: crate::report::Report,
}

fn report_list(st: &S, r: Result<String, String>) -> ReportList {
    let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
    let (notice, error) = match r {
        Ok(n) => (Some(n).filter(|n| !n.is_empty()), None),
        Err(e) => (None, Some(e)),
    };
    ReportList { reports: crate::report::list(&db).unwrap_or_default(), post: st.post.clone(), notice, error }
}

fn report_of(st: &S, month: &str) -> Result<crate::report::Report, Response> {
    let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
    crate::report::get(&db, month).map_err(|e| (StatusCode::NOT_FOUND, format!("{e:#}")).into_response())
}

async fn reports_page(State(st): State<S>, Auth(s): Auth) -> Response {
    if !s.user.is_admin() {
        return denied();
    }
    let list = report_list(&st, Ok(String::new()));
    render(ReportsPage { c: chrome(&st, s, "log").await, list })
}

async fn report_page(State(st): State<S>, Auth(s): Auth, Path(month): Path<String>) -> Response {
    if !s.user.is_admin() {
        return denied();
    }
    match report_of(&st, &month) {
        Ok(r) => render(ReportPage { c: chrome(&st, s, "log").await, r }),
        Err(r) => r,
    }
}

async fn report_text(State(st): State<S>, Auth(s): Auth, Path(month): Path<String>) -> Response {
    if !s.user.is_admin() {
        return denied();
    }
    match report_of(&st, &month) {
        Ok(r) => {
            let name = format!("attachment; filename=\"vmpire-{}.txt\"", r.month);
            ([(header::CONTENT_TYPE, "text/plain; charset=utf-8".to_string()), (header::CONTENT_DISPOSITION, name)], r.text).into_response()
        }
        Err(r) => r,
    }
}

/// This month's report, so far.
async fn report_make(State(st): State<S>, Auth(s): Auth) -> Response {
    if !s.user.is_admin() {
        return denied();
    }
    let month = crate::report::month_of(crate::db::now());
    let (st2, m) = (st.clone(), month.clone());
    let r = blocking(move || {
        let about = crate::report::about(&st2)?;
        let db = st2.db.lock().unwrap_or_else(|p| p.into_inner());
        crate::report::make(&db, &m, &about)
    })
    .await;
    render(report_list(&st, r.map(|_| format!("Made the report of {month} so far.")).map_err(|e| format!("{e:#}"))))
}

async fn report_send(State(st): State<S>, Auth(s): Auth, Path(month): Path<String>) -> Response {
    if !s.user.is_admin() {
        return denied();
    }
    let r = match report_of(&st, &month) {
        Ok(r) => r,
        Err(r) => return r,
    };
    let act = Act::new(&st, &s, "service", "Mail report", &month);
    let to = st.post.as_ref().map(|p| p.to.clone()).unwrap_or_default();
    let st2 = st.clone();
    let r = blocking(move || crate::report::send(&st2, &r)).await;
    act.end(&r.as_ref().map(|()| format!("to {to}")));
    render(report_list(&st, r.map(|()| format!("Sent the report of {month} to {to}.")).map_err(|e| format!("Not sent: {e:#}"))))
}

#[derive(Template)]
#[template(path = "vm_log.html")]
struct VmLog {
    uuid: String,
    entries: Vec<log::Entry>,
    /// Administrators see addresses, and have the whole log.
    admin: bool,
    name: String,
}

/// Has the VM's page show its log again.
fn logged(mut r: Response) -> Response {
    r.headers_mut().insert("hx-trigger", HeaderValue::from_static("vm-logged"));
    r
}

/// The latest about a VM, for those who manage it.
async fn vm_log(State(st): State<S>, Auth(s): Auth, Path(uuid): Path<String>) -> Response {
    if let Err(r) = vm_manager(&st, &s, &uuid) {
        return r;
    }
    let u = uuid.clone();
    let r = blocking(move || {
        let name = st.hv.get(&u)?.name;
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        let pool = crate::pools::of_vm(&db, &u)?.map(|p| p.0);
        Ok((log::find(&db, &log::Filter { vm: Some((u, pool)), ..Default::default() }, 15)?, name))
    })
    .await;
    match r {
        Ok((entries, name)) => render(VmLog { uuid, entries, admin: s.user.is_admin(), name }),
        Err(e) => (StatusCode::NOT_FOUND, format!("{e:#}")).into_response(),
    }
}

// ---- logins ----

/// A logged-in user. Rejects with a redirect to the login page; state
/// changing requests must also carry the session's CSRF token.
pub struct Auth(pub Session);

impl FromRequestParts<S> for Auth {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, st: &S) -> Result<Self, Response> {
        let htmx = parts.headers.contains_key("hx-request");
        let to_login = || -> Response {
            if htmx {
                ([("hx-redirect", "/login")], "").into_response()
            } else {
                Redirect::to("/login").into_response()
            }
        };
        let jar = CookieJar::from_headers(&parts.headers);
        let Some(token) = jar.get(COOKIE).map(|c| c.value().to_string()) else { return Err(to_login()) };
        let s = {
            let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
            accounts::session(&db, &token)
        };
        let s = match s {
            Ok(Some(s)) => Session { address: peer(parts.extensions.get()), ..s },
            Ok(None) => return Err(to_login()),
            Err(e) => return Err((StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response()),
        };
        // (a page updating itself is not its user being active)
        if parts.method != Method::GET || !htmx {
            let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
            let _ = accounts::touch(&db, &token, &s.address);
        }
        if parts.method != Method::GET && parts.method != Method::HEAD {
            let sent = parts.headers.get("x-csrf-token").and_then(|v| v.to_str().ok());
            if sent != Some(s.csrf.as_str()) {
                return Err((StatusCode::FORBIDDEN, "missing or wrong CSRF token").into_response());
            }
        }
        Ok(Auth(s))
    }
}

#[derive(Template)]
#[template(path = "login.html")]
struct LoginPage {
    error: Option<String>,
}

async fn login_page() -> Response {
    render(LoginPage { error: None })
}

#[derive(Deserialize)]
struct LoginForm {
    username: String,
    password: String,
}

async fn login(State(st): State<S>, ConnectInfo(addr): ConnectInfo<SocketAddr>, jar: CookieJar, Form(f): Form<LoginForm>) -> Response {
    let r = blocking({
        let st = st.clone();
        move || {
            let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
            let name = f.username.trim();
            let r = accounts::login(&db, name, &f.password);
            if let Ok(Some(token)) = &r {
                let _ = accounts::touch(&db, token, &peer(Some(&ConnectInfo(addr))));
            }
            let known = accounts::get_user(&db, name).ok();
            let mut e = log::Entry {
                user: known.map(|u| u.username).unwrap_or_else(|| log::UNKNOWN.into()),
                address: peer(Some(&ConnectInfo(addr))),
                kind: "login".into(),
                what: "Log in".into(),
                ok: matches!(r, Ok(Some(_))),
                ..Default::default()
            };
            match &r {
                Ok(Some(_)) => {}
                Ok(None) => e.detail = "wrong user name or password".into(),
                Err(x) => e.detail = format!("{x:#}"),
            }
            log::write(&db, &e, log::to_stderr);
            r
        }
    })
    .await;
    match r {
        Ok(Some(token)) => {
            let c = Cookie::build((COOKIE, token))
                .path("/")
                .secure(true)
                .http_only(true)
                .same_site(SameSite::Strict)
                .build();
            (jar.add(c), Redirect::to("/")).into_response()
        }
        Ok(None) => {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            render(LoginPage { error: Some("Wrong user name or password.".into()) })
        }
        Err(e) => render(LoginPage { error: Some(format!("Cannot log in: {e}")) }),
    }
}

async fn logout(State(st): State<S>, Auth(s): Auth, jar: CookieJar) -> Response {
    if let Some(c) = jar.get(COOKIE) {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        let _ = accounts::logout(&db, c.value());
    }
    Act::new(&st, &s, "login", "Log out", "").ok("");
    let jar = jar.remove(Cookie::build(COOKIE).path("/"));
    (jar, [("hx-redirect", "/login")], "").into_response()
}

// ---- page frame ----

/// What every page's header needs.
pub struct Chrome {
    pub username: String,
    pub csrf: String,
    pub host: String,
    pub nav: &'static str,
    pub admin: bool,
    pub may_create: bool,
    pub may_upload: bool,
}

pub(crate) async fn chrome(st: &S, s: Session, nav: &'static str) -> Chrome {
    let hv = st.hv.clone();
    let host = blocking(move || hv.host_name()).await.unwrap_or_else(|_| "this host".into());
    Chrome {
        admin: s.user.is_admin(),
        may_create: s.user.may_create(),
        may_upload: s.user.may_upload(),
        username: s.user.username,
        csrf: s.csrf,
        host,
        nav,
    }
}

// ---- permissions ----

pub(crate) fn denied() -> Response {
    (StatusCode::FORBIDDEN, Html(DENIED)).into_response()
}

const DENIED: &str = "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>Not allowed · VMpire</title>\
<link rel=\"stylesheet\" href=\"/assets/style.css\"></head><body><main class=\"page\"><h1>Not allowed</h1>\
<p>Your account cannot do that. <a href=\"/vms\">Back to your VMs</a></p></main></body></html>";

/// The session's role on a VM, or a refusal.
pub(crate) fn vm_role(st: &S, s: &Session, uuid: &str) -> Result<Role, Response> {
    let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
    access::role(&db, &s.user, uuid).ok_or_else(denied)
}

fn vm_manager(st: &S, s: &Session, uuid: &str) -> Result<(), Response> {
    if vm_role(st, s, uuid)?.manages() { Ok(()) } else { Err(denied()) }
}

fn render_error_page(msg: &str) -> Response {
    let esc = msg.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    Html(format!("<div class=\"notice error\">{esc}</div>")).into_response()
}

fn hx_redirect(to: &str) -> Response {
    ([("hx-redirect", to.to_string())], "").into_response()
}

// ---- VM list ----

struct Button {
    slug: &'static str,
    label: &'static str,
    confirm: Option<String>,
    danger: bool,
}

/// The buttons for a VM, which warn if others are connected to it.
fn buttons(st: &S, user: &User, role: Role, vm: &VmSummary) -> Vec<Button> {
    let others = in_use(&st.live.on(&vm.uuid), &user.username, role.manages());
    let confirm = |a: &Action| {
        let stops = matches!(a, Action::Shutdown | Action::Reboot | Action::Pause | Action::ForceOff);
        match (others.as_ref().filter(|_| stops), a.confirm()) {
            (Some(o), Some(c)) => Some(format!("{o} {c}")),
            (Some(o), None) => Some(format!("{o} {} {} anyway?", a.label(), vm.name)),
            (None, c) => c.map(String::from),
        }
    };
    Action::ALL
        .iter()
        .filter(|a| vm.can(a))
        .map(|a| Button { slug: a.slug(), label: a.label(), confirm: confirm(a), danger: *a == Action::ForceOff })
        .collect()
}

struct Row {
    vm: VmSummary,
    buttons: Vec<Button>,
    role: Option<Role>,
}

#[derive(Template)]
#[template(path = "vm_table.html")]
struct VmTable {
    rows: Vec<Row>,
    error: Option<String>,
    admin: bool,
}

#[derive(Template)]
#[template(path = "vms.html")]
struct VmsPage {
    c: Chrome,
    uri: String,
    /// Storage that is missing or nearly full (for administrators).
    warnings: Vec<String>,
    notice: Option<String>,
    table: VmTable,
}

async fn table(st: &S, user: &User, error: Option<String>) -> VmTable {
    let hv = st.hv.clone();
    match blocking(move || hv.list()).await {
        Ok(vms) => {
            let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
            let rows = vms
                .into_iter()
                .filter_map(|vm| {
                    let role = access::role(&db, user, &vm.uuid)?;
                    Some(Row { buttons: buttons(st, user, role, &vm), vm, role: Some(role) })
                })
                .collect();
            VmTable { rows, error, admin: user.is_admin() }
        }
        Err(e) => VmTable { rows: vec![], error: Some(format!("{e:#}")), admin: user.is_admin() },
    }
}

#[derive(Deserialize)]
struct VmsQuery {
    deleted: Option<String>,
}

async fn vms_page(State(st): State<S>, Auth(s): Auth, Query(q): Query<VmsQuery>) -> Response {
    let notice = q.deleted.map(|n| format!("Deleted the VM {n}."));
    let table = table(&st, &s.user, None).await;
    let warnings = if s.user.is_admin() {
        let all = {
            let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
            storage::list(&db).unwrap_or_default()
        };
        storage::warnings(&all)
    } else {
        vec![]
    };
    render(VmsPage { c: chrome(&st, s, "vms").await, uri: st.hv.uri().to_string(), warnings, notice, table })
}

async fn vms_table(State(st): State<S>, Auth(s): Auth) -> Response {
    render(table(&st, &s.user, None).await)
}

// ---- storage ----

/// The storage locations the user may choose, for a form's list.
fn location_choices(st: &S, u: &User) -> Vec<(String, String)> {
    let open = {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        storage::open_to(&db, u).unwrap_or_default()
    };
    open.iter().map(|l| l.choice()).collect()
}

/// The location a form names (or the user's first), ready to be written to.
fn location(st: &S, u: &User, name: &str) -> anyhow::Result<storage::Location> {
    let l = {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        storage::choose(&db, u, name.trim())?
    };
    st.hv.usable(&l)?;
    Ok(l)
}

struct StorageRow {
    l: storage::Location,
    space: Option<storage::Space>,
    missing: Option<String>,
    has: storage::Contents,
    templates: Vec<String>,
}

#[derive(Template)]
#[template(path = "storage_list.html")]
struct StorageList {
    rows: Vec<StorageRow>,
    warnings: Vec<String>,
    notice: Option<String>,
    error: Option<String>,
}

#[derive(Template)]
#[template(path = "storage.html")]
struct StoragePage {
    c: Chrome,
    list: StorageList,
}

async fn storage_list(st: &S, notice: Option<String>, error: Option<String>) -> StorageList {
    let st = st.clone();
    blocking(move || {
        let (all, templates) = {
            let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
            (storage::list(&db)?, crate::templates::list(&db)?)
        };
        let warnings = storage::warnings(&all);
        let elsewhere: Vec<String> = all.iter().flat_map(|l| storage::templates_in(l, &templates)).collect();
        let rows = all
            .into_iter()
            .map(|l| StorageRow {
                space: l.space(),
                missing: l.check().and_then(|()| st.hv.usable(&l)).err().map(|e| format!("{e:#}")),
                has: st.hv.contents(&l).unwrap_or_default(),
                templates: if l.id == storage::MAIN {
                    templates.iter().map(|t| t.name.clone()).filter(|n| !elsewhere.contains(n)).collect()
                } else {
                    storage::templates_in(&l, &templates)
                },
                l,
            })
            .collect();
        Ok((rows, warnings))
    })
    .await
    .map(|(rows, warnings)| StorageList { rows, warnings, notice, error })
    .unwrap_or_else(|e| StorageList { rows: vec![], warnings: vec![], notice: None, error: Some(format!("{e:#}")) })
}

async fn storage_page(State(st): State<S>, Auth(s): Auth) -> Response {
    if !s.user.is_admin() {
        return denied();
    }
    let list = storage_list(&st, None, None).await;
    render(StoragePage { c: chrome(&st, s, "storage").await, list })
}

#[derive(Deserialize)]
struct StorageForm {
    name: String,
    #[serde(default)]
    new: String,
    on: Option<String>,
}

async fn storage_op(State(st): State<S>, Auth(s): Auth, Path(op): Path<String>, Form(f): Form<StorageForm>) -> Response {
    if !s.user.is_admin() {
        return denied();
    }
    let what = match op.as_str() {
        "default" => "Make default",
        "users" => "Open or close to users",
        "rename" => "Rename location",
        "remove" => "Remove location",
        _ => "Change location",
    };
    let act = Act::new(&st, &s, "storage", what, &f.name);
    let st2 = st.clone();
    let r = blocking(move || {
        let st = st2;
        let lock = || st.db.lock().unwrap_or_else(|p| p.into_inner());
        let name = f.name.as_str();
        Ok(match op.as_str() {
            "default" => {
                storage::set_default(&lock(), name)?;
                format!("New disks go to {name} unless another location is chosen.")
            }
            "users" => {
                let on = f.on.as_deref() == Some("yes");
                storage::set_for_users(&lock(), name, on)?;
                format!("Users who create VMs {} use {name}.", if on { "may" } else { "may not" })
            }
            "rename" => {
                let new = f.new.trim();
                storage::rename(&lock(), name, new)?;
                format!("Renamed {name} to {new}.")
            }
            "remove" => {
                let (l, templates) = {
                    let db = lock();
                    (storage::get(&db, name)?, crate::templates::list(&db)?)
                };
                if l.is_default {
                    anyhow::bail!("{name} is the default; make another location the default first");
                }
                st.hv.undefine_location(&l, &storage::templates_in(&l, &templates))?;
                storage::forget(&lock(), &l)?;
                format!("Removed the location {name}. Its folder, {}, is still there.", l.folder)
            }
            _ => anyhow::bail!("unknown change"),
        })
    })
    .await;
    act.end(&r);
    let (notice, error) = match r {
        Ok(m) => (Some(m), None),
        Err(e) => (None, Some(format!("{e:#}"))),
    };
    render(storage_list(&st, notice, error).await)
}

// ---- one VM ----

#[derive(Template)]
#[template(path = "vm_status.html")]
struct VmStatus {
    vm: VmSummary,
    buttons: Vec<Button>,
    error: Option<String>,
    manage: bool,
    /// May turn the VM into a template.
    can_template: bool,
    storages: Vec<(String, String)>,
    /// What its system is said to be.
    windows: bool,
    linux: bool,
    /// Why VMpire cannot generalize a guest here.
    no_helper: Option<&'static str>,
}

/// Administrators make templates of any VM; users who can create VMs, of
/// VMs they manage.
fn may_template(user: &User, role: Role) -> bool {
    user.is_admin() || (role.manages() && user.may_create())
}

#[derive(Template)]
#[template(path = "vm.html")]
struct VmPage {
    c: Chrome,
    name: String,
    uuid: String,
    status: VmStatus,
    hw: VmHw,
    /// Who uses and manages the VM (for its managers).
    access: Option<VmAccess>,
}

#[derive(Template)]
#[template(path = "vm_access.html")]
struct VmAccess {
    uuid: String,
    admin: bool,
    list: Vec<access::Assignment>,
    /// Users and groups who could be assigned (not administrators, not
    /// already there).
    users: Vec<String>,
    groups: Vec<String>,
    roles: [Role; 2],
    notice: Option<String>,
    error: Option<String>,
    /// The pool the VM is in, and its number there.
    pool: Option<(String, u32)>,
}

fn vm_access(st: &S, user: &User, uuid: &str, notice: Option<String>, error: Option<String>) -> VmAccess {
    let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
    let list = access::for_vm(&db, uuid).unwrap_or_default();
    let there = |kind: access::Kind, name: &str| list.iter().any(|a| a.kind == kind && a.name.eq_ignore_ascii_case(name));
    let users = accounts::list_users(&db)
        .unwrap_or_default()
        .into_iter()
        .filter(|u| !u.is_admin() && !there(access::Kind::User, &u.username))
        .map(|u| u.username)
        .collect();
    let groups = crate::groups::list_groups(&db)
        .unwrap_or_default()
        .into_iter()
        .filter(|g| !there(access::Kind::Group, &g.name))
        .map(|g| g.name)
        .collect();
    let pool = crate::pools::of_vm(&db, uuid).unwrap_or_default();
    VmAccess { uuid: uuid.to_string(), admin: user.is_admin(), list, users, groups, roles: Role::ALL, notice, error, pool }
}

async fn vm_access_op(
    State(st): State<S>,
    Auth(s): Auth,
    Path((uuid, op)): Path<(String, String)>,
    Form(f): Form<std::collections::HashMap<String, String>>,
) -> Response {
    if let Err(r) = vm_manager(&st, &s, &uuid) {
        return r;
    }
    // who = user:NAME or group:NAME
    let who = f.get("who").map(|v| v.trim().to_string()).unwrap_or_default();
    let what = if op == "grant" { "Give access" } else { "Take access away" };
    let act = Act::on_vm(&st, &s, "access", what, &uuid).await;
    let r = (|| {
        let (kind, name) = who.split_once(':').ok_or_else(|| anyhow::anyhow!("choose a user or group"))?;
        let kind = access::Kind::parse(kind).ok_or_else(|| anyhow::anyhow!("choose a user or group"))?;
        let label = if kind == access::Kind::Group { format!("The group {name}") } else { name.to_string() };
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        match op.as_str() {
            "grant" => {
                let role = f.get("role").and_then(|r| Role::parse(r)).ok_or_else(|| anyhow::anyhow!("unknown role"))?;
                access::grant(&db, &s.user, &uuid, kind, name, role)?;
                let verb = match (role, kind) {
                    (Role::Use, access::Kind::User) => "uses",
                    (Role::Use, access::Kind::Group) => "use",
                    (Role::Manage, access::Kind::User) => "manages",
                    (Role::Manage, access::Kind::Group) => "manage",
                };
                let who = if kind == access::Kind::Group { format!("Members of {name}") } else { name.to_string() };
                Ok(format!("{who} {verb} this VM now."))
            }
            "revoke" => {
                access::revoke(&db, &s.user, &uuid, kind, name)?;
                Ok(format!("{label} no longer has access to this VM."))
            }
            _ => anyhow::bail!("unknown change"),
        }
    })();
    act.end(&r);
    let (notice, error) = match r {
        Ok(m) => (Some(m), None),
        Err(e) => (None, Some(format!("{e:#}"))),
    };
    logged(render(vm_access(&st, &s.user, &uuid, notice, error)))
}

#[derive(Template)]
#[template(path = "vm_hw.html")]
struct VmHw {
    manage: bool,
    d: VmDetails,
    isos: Vec<(String, String)>,
    nets: Vec<(String, String)>,
    cpus: crate::cpu::CpuChoices,
    storages: Vec<(String, String)>,
    /// What the VM is busy with, and percent done: nothing can be changed.
    job: Option<(String, u64)>,
    notice: Option<String>,
    error: Option<String>,
}

async fn status(st: &S, user: &User, role: Role, uuid: String, error: Option<String>) -> Result<VmStatus, Response> {
    let hv = st.hv.clone();
    let can_template = may_template(user, role);
    let r = blocking(move || {
        let vm = hv.get(&uuid)?;
        let os = if can_template && !vm.state.is_active() { hv.os_kind(&uuid)? } else { String::new() };
        Ok((vm, os))
    });
    match r.await {
        Ok((vm, os)) => Ok(VmStatus {
            buttons: buttons(st, user, role, &vm),
            vm,
            error,
            manage: role.manages(),
            can_template,
            storages: if can_template { location_choices(st, user) } else { vec![] },
            windows: os.starts_with("windows"),
            linux: os == "linux",
            no_helper: st.helper.missing(),
        }),
        Err(_) => Err(hx_redirect("/vms")),
    }
}

/// The networks to choose from, as (form value, label).
fn net_choices(hv: &crate::hv::Hypervisor) -> Vec<(String, String)> {
    let mut nets: Vec<(String, String)> =
        hv.networks().unwrap_or_default().iter().map(|n| (format!("net:{n}"), format!("Virtual network: {n}"))).collect();
    nets.extend(
        hv.bridges().unwrap_or_default().iter().map(|b| (format!("bridge:{b}"), format!("Host bridge: {b} (the host's own network)"))),
    );
    nets.push(("user".into(), "User-mode (passt): outgoing access only, no setup".into()));
    nets
}

/// The network a form value from `net_choices` (or "none") means. Only
/// bridges that are offered are accepted.
fn parse_net(hv: &crate::hv::Hypervisor, v: &str) -> anyhow::Result<Net> {
    Ok(match v {
        "none" => Net::None,
        "user" => Net::User,
        v => match v.strip_prefix("bridge:") {
            Some(b) if hv.bridges()?.iter().any(|x| x == b) => Net::Bridge(b.to_string()),
            Some(b) => anyhow::bail!("no host bridge {b} that VMs can use"),
            None => Net::Network(v.strip_prefix("net:").unwrap_or(v).to_string()),
        },
    })
}

async fn hw(st: &S, user: &User, role: Role, uuid: String, mut notice: Option<String>, mut error: Option<String>) -> Result<VmHw, Response> {
    match st.hv.job_result(&uuid) {
        Some(Ok(m)) if notice.is_none() => notice = Some(m),
        Some(Err(e)) if error.is_none() => error = Some(e),
        _ => {}
    }
    let job = st.hv.job(&uuid);
    let hv = st.hv.clone();
    let (st2, user) = (st.clone(), user.clone());
    let r = blocking(move || {
        let storages = location_choices(&st2, &user);
        Ok((hv.details(&uuid)?, hv.isos().unwrap_or_default(), net_choices(&hv), hv.cpu_choices().unwrap_or_default(), storages))
    })
    .await;
    match r {
        Ok((d, isos, nets, cpus, storages)) => Ok(VmHw {
            cpus,
            storages,
            manage: role.manages() && job.is_none(),
            job,
            d,
            isos: isos.iter().map(|f| (f.name.clone(), f.name.clone())).collect(),
            nets,
            notice,
            error,
        }),
        Err(_) => Err(hx_redirect("/vms")),
    }
}

async fn vm_page(State(st): State<S>, Auth(s): Auth, Path(uuid): Path<String>) -> Response {
    let role = match vm_role(&st, &s, &uuid) {
        Ok(r) => r,
        Err(r) => return r,
    };
    let access = role.manages().then(|| vm_access(&st, &s.user, &uuid, None, None));
    let hw = match hw(&st, &s.user, role, uuid, None, None).await {
        Ok(h) => h,
        Err(_) => return Redirect::to("/vms").into_response(),
    };
    let status = match status(&st, &s.user, role, hw.d.summary.uuid.clone(), None).await {
        Ok(t) => t,
        Err(r) => return r,
    };
    render(VmPage { c: chrome(&st, s, "vms").await, name: hw.d.summary.name.clone(), uuid: hw.d.summary.uuid.clone(), status, hw, access })
}

impl VmStatus {
    /// What the page shows now; it is drawn again when this changes.
    fn was(&self) -> String {
        let warned = self.buttons.iter().filter_map(|b| b.confirm.as_deref()).collect::<String>();
        let sum = warned.bytes().fold(0u32, |h, b| h.wrapping_mul(31).wrapping_add(u32::from(b)));
        format!("{}-{sum:x}", self.vm.state.slug())
    }
}

#[derive(Deserialize)]
struct StatusQuery {
    was: Option<String>,
}

/// The status bar; when the state changed since the page last looked, the
/// hardware section is told to refresh too.
async fn vm_status(State(st): State<S>, Auth(s): Auth, Path(uuid): Path<String>, Query(q): Query<StatusQuery>) -> Response {
    let role = match vm_role(&st, &s, &uuid) {
        Ok(r) => r,
        Err(_) => return hx_redirect("/vms"),
    };
    match status(&st, &s.user, role, uuid, None).await {
        Ok(t) => {
            let state = q.was.as_deref().and_then(|w| w.split('-').next());
            let changed = state.is_some_and(|w| w != t.vm.state.slug());
            if q.was.as_deref() == Some(t.was().as_str()) {
                // nothing new: leave the page, and what is being typed in it
                return StatusCode::NO_CONTENT.into_response();
            }
            let mut r = render(t);
            if changed {
                r.headers_mut().insert("hx-trigger", HeaderValue::from_static("vm-changed"));
            }
            r
        }
        Err(r) => r,
    }
}

async fn vm_hw(State(st): State<S>, Auth(s): Auth, Path(uuid): Path<String>) -> Response {
    let role = match vm_role(&st, &s, &uuid) {
        Ok(r) => r,
        Err(_) => return hx_redirect("/vms"),
    };
    match hw(&st, &s.user, role, uuid, None, None).await {
        Ok(t) => render(t),
        Err(r) => r,
    }
}

async fn vm_edit(
    State(st): State<S>,
    Auth(s): Auth,
    Path((uuid, op)): Path<(String, String)>,
    Form(f): Form<std::collections::HashMap<String, String>>,
) -> Response {
    if let Err(r) = vm_manager(&st, &s, &uuid) {
        return r;
    }
    let what = match op.as_str() {
        "cpu-mem" => "Change CPUs, memory",
        "cpu-type" => "Change CPU type",
        "autostart" => "Change autostart",
        "never-share" => "Change memory sharing",
        "give-back" => "Change returning memory",
        "disk-add" => "Add disk",
        "disk-move" => "Move disk",
        "disk-grow" => "Grow disk",
        "disk-remove" => "Remove disk",
        "cd" => "Change CD",
        "cd-remove" => "Remove CD drive",
        "cd-add" => "Add CD drive",
        "nic-add" => "Add network card",
        "nic-remove" => "Remove network card",
        "boot" => "Change boot order",
        "reset" => "Reset to template",
        _ => "Change VM",
    };
    let moving = op == "disk-move";
    let act = Act::on_vm(&st, &s, "vm", what, &uuid).await;
    let act2 = act.clone();
    let hv = st.hv.clone();
    let u = uuid.clone();
    let (st2, user) = (st.clone(), s.user.clone());
    let r = blocking(move || {
        let get = |k: &str| f.get(k).map(|v| v.trim().to_string()).unwrap_or_default();
        let num = |k: &str| -> anyhow::Result<u64> { get(k).parse().map_err(|_| anyhow::anyhow!("{k} must be a whole number")) };
        let edit = match op.as_str() {
            "cpu-mem" => {
                let gib: f64 = get("memory_gib").parse().map_err(|_| anyhow::anyhow!("memory must be a number of GiB"))?;
                Edit::CpuMemory { vcpus: num("vcpus")? as u32, memory_mib: (gib * 1024.0).round() as u64 }
            }
            "cpu-type" => Edit::Cpu(hv.parse_cpu(&get("cpu"))?),
            "autostart" => Edit::Autostart(get("on") == "yes"),
            "never-share" => Edit::NeverShare(get("on") == "yes"),
            "give-back" => Edit::GiveBack(get("on") == "yes"),
            "disk-add" => Edit::AddDisk { gib: num("gib")?, pool: location(&st2, &user, &get("storage"))?.images_pool },
            "disk-move" => return hv.move_disk(&u, &get("target"), &location(&st2, &user, &get("storage"))?, st2.db.clone(), move |r| act2.end(r)),
            "disk-grow" => Edit::GrowDisk { target: get("target"), gib: num("gib")? },
            "disk-remove" => Edit::RemoveDisk { target: get("target"), delete_image: true },
            "cd" => {
                let iso = get("iso");
                Edit::Cd { target: get("target"), iso: if iso.is_empty() { None } else { Some(hv.iso_path(&iso)?) } }
            }
            "cd-remove" => Edit::RemoveCd { target: get("target") },
            "cd-add" => Edit::AddCd,
            "nic-add" => Edit::AddNic { net: parse_net(&hv, &get("net"))? },
            "nic-remove" => Edit::RemoveNic { mac: get("mac") },
            "boot" => Edit::BootCdFirst(get("first") == "cd"),
            "reset" => return hv.reset_to_template(&u),
            _ => anyhow::bail!("unknown change"),
        };
        hv.edit(&u, edit)
    })
    .await;
    // (a move that has started tells how it ended)
    if !moving || r.is_err() {
        act.end(&r);
    }
    let (notice, error) = match r {
        Ok(m) => (Some(m), None),
        Err(e) => (None, Some(format!("{e:#}"))),
    };
    match hw(&st, &s.user, Role::Manage, uuid, notice, error).await {
        Ok(t) => logged(render(t)),
        Err(r) => r,
    }
}

#[derive(Deserialize)]
struct ActionQuery {
    view: Option<String>,
}

async fn vm_action(
    State(st): State<S>,
    Auth(s): Auth,
    Path((uuid, action)): Path<(String, String)>,
    Query(q): Query<ActionQuery>,
) -> Response {
    let Some(action) = Action::parse(&action) else {
        return (StatusCode::NOT_FOUND, "no such action").into_response();
    };
    let role = match vm_role(&st, &s, &uuid) {
        Ok(r) => r,
        Err(r) => return r,
    };
    let act = Act::on_vm(&st, &s, "vm", action.label(), &uuid).await;
    let hv = st.hv.clone();
    let u = uuid.clone();
    let r = blocking(move || hv.act(&u, action)).await;
    act.end(&r.as_ref().map(|_| String::new()));
    let error = r.err().map(|e| format!("{} failed: {e:#}", action.label()));
    if q.view.as_deref() == Some("status") {
        match status(&st, &s.user, role, uuid, error).await {
            Ok(t) => {
                let mut r = render(t);
                r.headers_mut().insert("hx-trigger", HeaderValue::from_static("vm-changed"));
                r
            }
            Err(r) => r,
        }
    } else {
        render(table(&st, &s.user, error).await)
    }
}

#[derive(Deserialize)]
struct DeleteForm {
    disks: Option<String>,
}

async fn vm_delete(State(st): State<S>, Auth(s): Auth, Path(uuid): Path<String>, Form(f): Form<DeleteForm>) -> Response {
    if let Err(r) = vm_manager(&st, &s, &uuid) {
        return r;
    }
    let act = Act::on_vm(&st, &s, "vm", "Delete", &uuid).await;
    let hv = st.hv.clone();
    let u = uuid.clone();
    let delete_disks = f.disks.as_deref() == Some("yes");
    let r = blocking(move || {
        let name = hv.get(&u)?.name;
        let rep = hv.delete_vm(&u, delete_disks)?;
        Ok((name, rep))
    })
    .await;
    if r.is_ok() {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        if let Err(e) = access::forget_vm(&db, &uuid) {
            eprintln!("vmpired: could not remove the assignments of VM {uuid}: {e:#}");
        }
    }
    act.end(&r.as_ref().map(|(_, rep)| match (delete_disks, rep.kept.is_empty()) {
        (_, false) => format!("kept disks: {}", rep.kept.join(", ")),
        (true, true) => "with its disks".into(),
        (false, true) => String::new(),
    }));
    match r {
        Ok((name, rep)) => {
            if !rep.kept.is_empty() {
                eprintln!("vmpired: deleted VM {name}; kept disks: {}", rep.kept.join(", "));
            }
            hx_redirect(&format!("/vms?deleted={}", urlencode(&name)))
        }
        Err(e) => match status(&st, &s.user, Role::Manage, uuid, Some(format!("Delete failed: {e:#}"))).await {
            Ok(t) => render(t),
            Err(r) => r,
        },
    }
}

fn urlencode(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

// ---- new VM ----

#[derive(Template)]
#[template(path = "new_vm_form.html")]
struct NewVmForm {
    error: Option<String>,
    name: String,
    os: String,
    firmware: String,
    vcpus: u32,
    cpu: String,
    cpus: crate::cpu::CpuChoices,
    memory_gib: String,
    disk_gib: u64,
    net: String,
    iso: String,
    tpm: bool,
    never_share: bool,
    give_back: bool,
    start: bool,
    oses: Vec<(String, String)>,
    firmwares: Vec<(String, String)>,
    nets: Vec<(String, String)>,
    isos: Vec<(String, String)>,
    storage: String,
    storages: Vec<(String, String)>,
}

#[derive(Template)]
#[template(path = "new_vm.html")]
struct NewVmPage {
    c: Chrome,
    from: Option<FromTemplateForm>,
    form: NewVmForm,
}

#[derive(Template)]
#[template(path = "new_vm_from.html")]
struct FromTemplateForm {
    error: Option<String>,
    name: String,
    template: String,
    start: bool,
    templates: Vec<(String, String)>,
    storage: String,
    storages: Vec<(String, String)>,
}

#[derive(Deserialize, Clone, Default)]
struct FromTemplateInput {
    #[serde(default)]
    name: String,
    #[serde(default)]
    template: String,
    #[serde(default)]
    storage: String,
    start: Option<String>,
}

/// The "From a template" form, or None when there are no templates.
async fn from_template_form(st: &S, user: &User, i: FromTemplateInput, error: Option<String>) -> Option<FromTemplateForm> {
    let all = {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        crate::templates::list(&db).unwrap_or_default()
    };
    if all.is_empty() {
        return None;
    }
    let hv = st.hv.clone();
    let infos = blocking(move || Ok(all.into_iter().map(|t| hv.template_info(t)).collect::<Vec<_>>())).await.unwrap_or_default();
    let templates = infos
        .iter()
        .map(|i| {
            (i.t.name.clone(), format!("{} ({}, {} CPUs, {}, {})", i.t.name, i.t.os_label(), i.vcpus, i.memory(), i.disk_summary()))
        })
        .collect();
    let storages = location_choices(st, user);
    Some(FromTemplateForm { error, name: i.name, template: i.template, start: i.start.is_some(), templates, storage: i.storage, storages })
}

#[derive(Deserialize)]
struct NewVmQuery {
    template: Option<String>,
}

async fn new_vm_from_template(State(st): State<S>, Auth(s): Auth, Form(input): Form<FromTemplateInput>) -> Response {
    if !s.user.may_create() {
        return denied();
    }
    let (st2, i, user) = (st.clone(), input.clone(), s.user.clone());
    let r = blocking(move || {
        let t = {
            let db = st2.db.lock().unwrap_or_else(|p| p.into_inner());
            crate::templates::get(&db, &i.template)?
        };
        st2.hv.create_from_template(&t, i.name.trim(), i.start.is_some(), &location(&st2, &user, &i.storage)?.images_pool)
    })
    .await;
    let act = Act::new(&st, &s, "vm", "Create", input.name.trim());
    match &r {
        Ok(uuid) => act.vm(uuid).ok(&format!("from the template {}", input.template)),
        Err(e) => act.end(&Err(e)),
    }
    match r {
        Ok(uuid) => {
            let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
            if let Err(e) = access::creator(&db, &s.user, &uuid) {
                eprintln!("vmpired: {} created VM {uuid} but could not be made its manager: {e:#}", s.user.username);
                return render_error_page(&format!("The VM was created, but VMpire could not record you as its manager ({e:#}). Ask an administrator to assign it to you."));
            }
            hx_redirect(&format!("/vms/{uuid}"))
        }
        Err(e) => match from_template_form(&st, &s.user, input, Some(format!("{e:#}"))).await {
            Some(f) => render(f),
            None => render_error_page(&format!("{e:#}")),
        },
    }
}

#[derive(Deserialize, Clone)]
struct NewVmInput {
    name: String,
    os: String,
    firmware: String,
    vcpus: u32,
    cpu: String,
    memory_gib: String,
    disk_gib: u64,
    net: String,
    iso: String,
    #[serde(default)]
    storage: String,
    tpm: Option<String>,
    never_share: Option<String>,
    give_back: Option<String>,
    start: Option<String>,
}

async fn new_vm_form(st: &S, user: &User, input: Option<NewVmInput>, error: Option<String>) -> NewVmForm {
    let hv = st.hv.clone();
    let (mut nets, isos, cpus) = blocking(move || Ok((net_choices(&hv), hv.isos().unwrap_or_default(), hv.cpu_choices().unwrap_or_default())))
        .await
        .unwrap_or_default();
    nets.push(("none".into(), "No network".into()));
    let i = input.unwrap_or(NewVmInput {
        name: String::new(),
        os: "linux".into(),
        firmware: "uefi".into(),
        vcpus: 2,
        cpu: crate::cpu::CpuType::default().slug(),
        memory_gib: "4".into(),
        disk_gib: 40,
        // a VM goes on the host's own network only when that is chosen
        net: nets.iter().find(|n| !n.0.starts_with("bridge:")).map(|n| n.0.clone()).unwrap_or_default(),
        iso: String::new(),
        storage: String::new(),
        tpm: None,
        never_share: None,
        give_back: Some("yes".into()),
        start: Some("yes".into()),
    });
    NewVmForm {
        error,
        name: i.name,
        os: i.os,
        firmware: i.firmware,
        vcpus: i.vcpus,
        cpu: i.cpu,
        cpus,
        memory_gib: i.memory_gib,
        disk_gib: i.disk_gib,
        net: i.net,
        iso: i.iso,
        storage: i.storage,
        storages: location_choices(st, user),
        tpm: i.tpm.is_some(),
        never_share: i.never_share.is_some(),
        give_back: i.give_back.is_some(),
        start: i.start.is_some(),
        oses: OsKind::ALL.iter().map(|o| (o.slug().into(), o.label().into())).collect(),
        firmwares: Firmware::ALL.iter().map(|f| (f.slug().into(), f.label().into())).collect(),
        nets,
        isos: isos.iter().map(|f| (f.name.clone(), format!("{} ({})", f.name, f.size_label()))).collect(),
    }
}

async fn new_vm_page(State(st): State<S>, Auth(s): Auth, Query(q): Query<NewVmQuery>) -> Response {
    if !s.user.may_create() {
        return denied();
    }
    let from = from_template_form(&st, &s.user, FromTemplateInput { template: q.template.unwrap_or_default(), start: Some("yes".into()), ..Default::default() }, None).await;
    let form = new_vm_form(&st, &s.user, None, None).await;
    render(NewVmPage { c: chrome(&st, s, "vms").await, from, form })
}

async fn new_vm(State(st): State<S>, Auth(s): Auth, Form(input): Form<NewVmInput>) -> Response {
    if !s.user.may_create() {
        return denied();
    }
    let hv = st.hv.clone();
    let i = input.clone();
    let (st2, user) = (st.clone(), s.user.clone());
    let r = blocking(move || {
        let os = OsKind::parse(&i.os).ok_or_else(|| anyhow::anyhow!("unknown operating system type"))?;
        let firmware = Firmware::parse(&i.firmware).ok_or_else(|| anyhow::anyhow!("unknown firmware"))?;
        let gib: f64 = i.memory_gib.trim().parse().map_err(|_| anyhow::anyhow!("memory must be a number of GiB"))?;
        let net = parse_net(&hv, &i.net)?;
        let iso = if i.iso.is_empty() { None } else { Some(hv.iso_path(&i.iso)?) };
        let spec = VmSpec {
            name: i.name.trim().to_string(),
            os,
            firmware,
            vcpus: i.vcpus,
            cpu: hv.parse_cpu(&i.cpu)?,
            memory_mib: (gib * 1024.0).round() as u64,
            disk_gib: i.disk_gib,
            net,
            iso,
            tpm: i.tpm.is_some(),
            never_share: i.never_share.is_some(),
            give_back: i.give_back.is_some(),
        }
        .normalized();
        hv.create_vm(&spec, i.start.is_some(), &location(&st2, &user, &i.storage)?.images_pool)
    })
    .await;
    let act = Act::new(&st, &s, "vm", "Create", input.name.trim());
    match &r {
        Ok(uuid) => act.vm(uuid).ok(&format!("{} CPU{}, {} GiB memory, {} GiB disk", input.vcpus, if input.vcpus == 1 { "" } else { "s" }, input.memory_gib.trim(), input.disk_gib)),
        Err(e) => act.end(&Err(e)),
    }
    match r {
        Ok(uuid) => {
            let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
            if let Err(e) = access::creator(&db, &s.user, &uuid) {
                eprintln!("vmpired: {} created VM {uuid} but could not be made its manager: {e:#}", s.user.username);
                return render_error_page(&format!("The VM was created, but VMpire could not record you as its manager ({e:#}). Ask an administrator to assign it to you."));
            }
            hx_redirect(&format!("/vms/{uuid}"))
        }
        Err(e) => render(new_vm_form(&st, &s.user, Some(input), Some(format!("{e:#}"))).await),
    }
}

// ---- guest ----

#[derive(Template)]
#[template(path = "vm_guest.html")]
struct VmGuest {
    uuid: String,
    g: crate::guest::GuestInfo,
    error: Option<String>,
}

async fn vm_guest(State(st): State<S>, Auth(s): Auth, Path(uuid): Path<String>) -> Response {
    if let Err(r) = vm_role(&st, &s, &uuid) {
        return r;
    }
    let hv = st.hv.clone();
    let u = uuid.clone();
    let (g, error) = match blocking(move || hv.guest(&u)).await {
        Ok(g) => (g, None),
        Err(e) => (Default::default(), Some(format!("{e:#}"))),
    };
    render(VmGuest { uuid, g, error })
}

#[derive(Template)]
#[template(path = "vm_reach.html")]
struct VmReach {
    /// Desktops through this host are on.
    relay: bool,
    uuid: String,
    running: bool,
    /// The guest reports no address the host can try.
    no_address: bool,
    user_net: bool,
    /// Only user-mode cards: nothing can be reached.
    only_user_net: bool,
    found: Vec<crate::reach::Found>,
    /// Entanglement's server is installed, but its web page was not found:
    /// its client connects over SSH.
    client_only: bool,
    /// Addresses tried where nothing answered.
    silent: Vec<String>,
    error: Option<String>,
}

impl VmReach {
    fn anything(&self) -> bool {
        self.found.iter().any(|f| f.any())
    }
    fn any_ssh(&self) -> bool {
        self.found.iter().any(|f| f.ssh.is_some())
    }
}

async fn vm_reach(State(st): State<S>, Auth(s): Auth, Path(uuid): Path<String>) -> Response {
    if let Err(r) = vm_role(&st, &s, &uuid) {
        return r;
    }
    let hv = st.hv.clone();
    let u = uuid.clone();
    let g = match blocking(move || hv.guest(&u)).await {
        Ok(g) => g,
        Err(e) => {
            return render(VmReach {
                relay: false,
                uuid,
                running: false,
                no_address: false,
                user_net: false,
                only_user_net: false,
                found: vec![],
                client_only: false,
                silent: vec![],
                error: Some(format!("{e:#}")),
            });
        }
    };
    let found = if g.running { crate::reach::look(g.reachable.clone()).await } else { vec![] };
    let client_only = if g.running && g.agent() && !g.windows && !g.reachable.is_empty() && !found.iter().any(|f| f.is_entanglement()) {
        let hv = st.hv.clone();
        let u = uuid.clone();
        blocking(move || hv.has_entanglement(&u)).await.unwrap_or(false)
    } else {
        false
    };
    let (found, silent): (Vec<_>, Vec<_>) = found.into_iter().partition(|f| f.any());
    render(VmReach {
        relay: st.desktops.is_some(),
        uuid,
        running: g.running,
        no_address: g.reachable.is_empty(),
        user_net: g.user_net,
        only_user_net: g.user_net && !g.other_net,
        found,
        client_only,
        silent: silent.into_iter().map(|f| f.addr.to_string()).collect(),
        error: None,
    })
}

/// Opens the VM's desktop (Entanglement's web page) through this host.
async fn vm_desktop(State(st): State<S>, Auth(s): Auth, Path(uuid): Path<String>, uri: Uri, headers: HeaderMap) -> Response {
    if let Err(r) = vm_role(&st, &s, &uuid) {
        return r;
    }
    let (hv, u) = (st.hv.clone(), uuid.clone());
    if blocking(move || hv.get(&u)).await.is_err() {
        return Redirect::to("/vms").into_response();
    }
    match crate::desktop::open(&st, &uuid).await {
        Ok(port) => match crate::desktop::address(&uri, &headers, port) {
            Some(a) => Redirect::to(&format!("{a}/")).into_response(),
            None => (StatusCode::BAD_REQUEST, "bad Host header").into_response(),
        },
        Err(e) => (StatusCode::SERVICE_UNAVAILABLE, format!("Cannot open the desktop: {e:#}")).into_response(),
    }
}

#[derive(Deserialize)]
struct RdpQuery {
    addr: String,
}

/// A Remote Desktop connection file for one of the guest's addresses.
async fn vm_rdp(State(st): State<S>, Auth(s): Auth, Path(uuid): Path<String>, Query(q): Query<RdpQuery>) -> Response {
    if let Err(r) = vm_role(&st, &s, &uuid) {
        return r;
    }
    let Ok(addr) = q.addr.parse::<std::net::IpAddr>() else {
        return (StatusCode::BAD_REQUEST, "not an IP address").into_response();
    };
    let hv = st.hv.clone();
    let u = uuid.clone();
    let name = blocking(move || Ok(hv.get(&u)?.name)).await.unwrap_or_else(|_| "vm".into());
    (
        [
            (header::CONTENT_TYPE, "application/x-rdp".to_string()),
            (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{name}.rdp\"")),
        ],
        crate::reach::rdp_file(addr),
    )
        .into_response()
}

// ---- templates ----

#[derive(Deserialize)]
struct TemplateForm {
    name: String,
}

#[derive(Deserialize)]
struct MakeTemplateForm {
    name: String,
    /// Keep the VM, rather than turning it into the template.
    keep: Option<String>,
    #[serde(default)]
    storage: String,
    /// Clear the copy's identity, and what to leave alone.
    generalize: Option<String>,
    keep_ssh: Option<String>,
    keep_network: Option<String>,
    keep_jobs: Option<String>,
}

impl MakeTemplateForm {
    fn kept(&self) -> Vec<crate::helper::Keep> {
        use crate::helper::Keep;
        let on = |k: &Keep| match k {
            Keep::Ssh => self.keep_ssh.is_some(),
            Keep::Network => self.keep_network.is_some(),
            Keep::Jobs => self.keep_jobs.is_some(),
        };
        Keep::ALL.into_iter().filter(on).collect()
    }
}

async fn vm_make_template(State(st): State<S>, Auth(s): Auth, Path(uuid): Path<String>, Form(f): Form<MakeTemplateForm>) -> Response {
    let role = match vm_role(&st, &s, &uuid) {
        Ok(r) => r,
        Err(r) => return r,
    };
    if !may_template(&s.user, role) {
        return denied();
    }
    let name = f.name.trim().to_string();
    let keep = f.keep.as_deref() == Some("yes");
    let generalize = f.generalize.is_some();
    let act = Act::on_vm(&st, &s, "template", "Make template", &uuid).await;
    let (st2, user, u) = (st.clone(), s.user.clone(), uuid.clone());
    let r = blocking(move || {
        let taken = {
            let db = st2.db.lock().unwrap_or_else(|p| p.into_inner());
            crate::templates::exists(&db, &name)?
        };
        if taken {
            anyhow::bail!("there is already a template named {name}");
        }
        // (copying the disks takes a while: the database is not held)
        let with = generalize.then(|| (&st2.helper, f.kept()));
        let made = st2.hv.make_template(&u, &name, &location(&st2, &user, &f.storage)?.templates_pool, with)?;
        let recorded = {
            let db = st2.db.lock().unwrap_or_else(|p| p.into_inner());
            crate::templates::insert(&db, &made.template, &user)
        };
        if let Err(e) = recorded {
            st2.hv.discard(&made);
            return Err(e.context("cannot record the template"));
        }
        if keep {
            return Ok(name);
        }
        st2.hv.retire_vm(&made).context("the template was made, but its VM could not be removed")?;
        let db = st2.db.lock().unwrap_or_else(|p| p.into_inner());
        let _ = access::forget_vm(&db, &u);
        Ok(name)
    })
    .await;
    act.end(&r.as_ref().map(|n| format!("the template {n}{}; the VM was {}", if generalize { ", generalized" } else { "" }, if keep { "kept" } else { "turned into it" })));
    match r {
        Ok(name) => hx_redirect(&format!("/templates?made={}", urlencode(&name))),
        Err(e) => match status(&st, &s.user, role, uuid, Some(format!("Making the template failed: {e:#}"))).await {
            Ok(t) => render(t),
            Err(r) => r,
        },
    }
}

#[derive(Template)]
#[template(path = "template_list.html")]
struct TemplateList {
    user: User,
    items: Vec<crate::templates::TemplateInfo>,
    /// Where each is kept, and where it could go (administrators).
    places: Vec<String>,
    storages: Vec<(String, String)>,
    error: Option<String>,
    notice: Option<String>,
}

#[derive(Template)]
#[template(path = "templates.html")]
struct TemplatesPage {
    c: Chrome,
    list: TemplateList,
}

async fn template_list(st: &S, user: User, notice: Option<String>, error: Option<String>) -> TemplateList {
    let all = {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        crate::templates::list(&db)
    };
    let (all, error) = match all {
        Ok(a) => (a, error),
        Err(e) => (vec![], Some(format!("{e:#}"))),
    };
    let locations = {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        storage::list(&db).unwrap_or_default()
    };
    let main = locations.iter().find(|l| l.id == storage::MAIN).map(|l| l.name.clone()).unwrap_or_default();
    let places = all
        .iter()
        .map(|t| {
            let of = std::slice::from_ref(t);
            locations.iter().find(|l| !storage::templates_in(l, of).is_empty()).map(|l| l.name.clone()).unwrap_or_else(|| main.clone())
        })
        .collect();
    let storages = location_choices(st, &user);
    let hv = st.hv.clone();
    let items = blocking(move || Ok(all.into_iter().map(|t| hv.template_info(t)).collect())).await.unwrap_or_default();
    TemplateList { user, items, places, storages, error, notice }
}

#[derive(Deserialize)]
struct TemplatesQuery {
    made: Option<String>,
}

async fn templates_page(State(st): State<S>, Auth(s): Auth, Query(q): Query<TemplatesQuery>) -> Response {
    if !s.user.may_create() {
        return denied();
    }
    let notice = q.made.map(|n| format!("Made the template {n}."));
    let list = template_list(&st, s.user.clone(), notice, None).await;
    render(TemplatesPage { c: chrome(&st, s, "templates").await, list })
}

#[derive(Deserialize)]
struct TemplateMoveForm {
    name: String,
    storage: String,
}

/// Moves a template no VM uses: its images are copied, then the old go.
async fn template_move(State(st): State<S>, Auth(s): Auth, Form(f): Form<TemplateMoveForm>) -> Response {
    if !s.user.is_admin() {
        return denied();
    }
    let act = Act::new(&st, &s, "template", "Move template", &f.name);
    let (st2, user) = (st.clone(), s.user.clone());
    let r = blocking(move || {
        let lock = || st2.db.lock().unwrap_or_else(|p| p.into_inner());
        let hv = &st2.hv;
        let to = location(&st2, &user, &f.storage)?;
        let _busy = hv.claim(&crate::moves::template_key(&f.name), "moving the template")?;
        let t = crate::templates::get(&lock(), &f.name)?;
        if !storage::templates_in(&to, std::slice::from_ref(&t)).is_empty() {
            anyhow::bail!("{} is in {} already", t.name, to.name);
        }
        let users = hv.overlays_on(&t.disks)?;
        if !users.is_empty() {
            anyhow::bail!("{} is used by {}; only a template no VM uses can be moved", t.name, users.join(", "));
        }
        let (xml, disks) = hv.copy_template(&t, &to)?;
        crate::templates::set_images(&lock(), &t.name, &xml, &disks)?;
        hv.delete_template_images(&t).context("the template was moved, but its old images could not be deleted")?;
        Ok(format!("Moved the template {} to {}.", t.name, to.name))
    })
    .await;
    act.end(&r);
    let (notice, error) = match r {
        Ok(m) => (Some(m), None),
        Err(e) => (None, Some(format!("{e:#}"))),
    };
    render(template_list(&st, s.user, notice, error).await)
}

async fn template_delete(State(st): State<S>, Auth(s): Auth, Form(f): Form<TemplateForm>) -> Response {
    if !s.user.may_create() {
        return denied();
    }
    let act = Act::new(&st, &s, "template", "Delete template", &f.name);
    let (st2, user, name) = (st.clone(), s.user.clone(), f.name.clone());
    let r = blocking(move || {
        let t = {
            let db = st2.db.lock().unwrap_or_else(|p| p.into_inner());
            crate::templates::get(&db, &name)?
        };
        if !t.deletable_by(&user) {
            anyhow::bail!("only administrators and the template's maker delete it");
        }
        let pools = {
            let db = st2.db.lock().unwrap_or_else(|p| p.into_inner());
            crate::pools::using_template(&db, t.id)?
        };
        if !pools.is_empty() {
            anyhow::bail!("{} is used by the pool {}", t.name, pools.join(", "));
        }
        st2.hv.delete_template_images(&t)?;
        let db = st2.db.lock().unwrap_or_else(|p| p.into_inner());
        crate::templates::remove(&db, &t.name)?;
        Ok(t.name)
    })
    .await;
    act.end(&r.as_ref().map(|_| String::new()));
    let (notice, error) = match r {
        Ok(n) => (Some(format!("Deleted the template {n}.")), None),
        Err(e) => (None, Some(format!("{e:#}"))),
    };
    render(template_list(&st, s.user, notice, error).await)
}

// ---- pools ----

struct PoolRow {
    number: u32,
    name: String,
    uuid: String,
    /// None: the VM is gone from libvirt.
    vm: Option<VmSummary>,
}

struct PoolSummary {
    name: String,
    template: String,
    vms: usize,
    running: usize,
    assigned: Vec<access::Assignment>,
    created: String,
}

#[derive(Template)]
#[template(path = "pool_list.html")]
struct PoolList {
    pools: Vec<PoolSummary>,
    templates: Vec<String>,
    storages: Vec<(String, String)>,
    error: Option<String>,
    notice: Option<String>,
}

#[derive(Template)]
#[template(path = "pools.html")]
struct PoolsPage {
    c: Chrome,
    list: PoolList,
}

#[derive(Template)]
#[template(path = "pool_body.html")]
struct PoolBody {
    pool: crate::pools::Pool,
    rows: Vec<PoolRow>,
    list: Vec<access::Assignment>,
    users: Vec<String>,
    groups: Vec<String>,
    roles: [Role; 2],
    notice: Option<String>,
    error: Option<String>,
    /// Who has its VMs open, for before stopping them.
    others: Option<String>,
}

#[derive(Template)]
#[template(path = "pool_bulk.html")]
struct PoolBulk {
    p: String,
    others: Option<String>,
}

fn pool_others(st: &S, p: &crate::pools::Pool, me: &str) -> Option<String> {
    let mut open = st.live.open();
    open.retain(|o| p.vms.iter().any(|v| v.1.eq_ignore_ascii_case(&o.vm)));
    in_use(&open, me, true)
}

#[derive(Deserialize)]
struct BulkQuery {
    #[serde(default)]
    was: String,
}

/// The pool's buttons again, when who is connected has changed.
async fn pool_bulk(State(st): State<S>, Auth(s): Auth, Path(name): Path<String>, Query(q): Query<BulkQuery>) -> Response {
    if !s.user.is_admin() {
        return denied();
    }
    let pool = {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        crate::pools::get(&db, &name)
    };
    let Ok(pool) = pool else { return StatusCode::NO_CONTENT.into_response() };
    let others = pool_others(&st, &pool, &s.user.username);
    if others.as_deref().unwrap_or_default() == q.was {
        return StatusCode::NO_CONTENT.into_response();
    }
    render(PoolBulk { p: pool.name, others })
}

impl PoolBody {
    fn bulk(&self) -> PoolBulk {
        PoolBulk { p: self.pool.name.clone(), others: self.others.clone() }
    }
    fn running(&self) -> usize {
        self.rows.iter().filter(|r| r.vm.as_ref().is_some_and(|v| v.state.is_active())).count()
    }
}

#[derive(Template)]
#[template(path = "pool.html")]
struct PoolPage {
    c: Chrome,
    body: PoolBody,
}

fn rows_of(hv: &Hypervisor, p: &crate::pools::Pool) -> Vec<PoolRow> {
    p.vms
        .iter()
        .map(|(n, u)| {
            let vm = hv.get(u).ok();
            PoolRow { number: *n, name: vm.as_ref().map(|v| v.name.clone()).unwrap_or_else(|| p.vm_name(*n)), uuid: u.clone(), vm }
        })
        .collect()
}

async fn pool_list(st: &S, notice: Option<String>, error: Option<String>) -> PoolList {
    let (pools, templates, error) = {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        let t = crate::templates::list(&db).unwrap_or_default().into_iter().map(|t| t.name).collect();
        match crate::pools::list(&db) {
            Ok(p) => {
                let p: Vec<_> = p.into_iter().map(|p| { let a = crate::pools::access(&db, p.id).unwrap_or_default(); (p, a) }).collect();
                (p, t, error)
            }
            Err(e) => (vec![], t, Some(format!("{e:#}"))),
        }
    };
    let storages = {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        let mut all = storage::list(&db).unwrap_or_default();
        all.sort_by_key(|l| !l.is_default);
        all
    };
    let storages = storages.iter().map(|l| l.choice()).collect();
    let hv = st.hv.clone();
    let pools = blocking(move || {
        Ok(pools
            .into_iter()
            .map(|(p, assigned)| {
                let rows = rows_of(&hv, &p);
                PoolSummary {
                    running: rows.iter().filter(|r| r.vm.as_ref().is_some_and(|v| v.state.is_active())).count(),
                    vms: rows.len(),
                    created: p.created(),
                    name: p.name,
                    template: p.template,
                    assigned,
                }
            })
            .collect())
    })
    .await
    .unwrap_or_default();
    PoolList { pools, templates, storages, error, notice }
}

#[derive(Deserialize)]
struct PoolsQuery {
    deleted: Option<String>,
}

async fn pools_page(State(st): State<S>, Auth(s): Auth, Query(q): Query<PoolsQuery>) -> Response {
    if !s.user.is_admin() {
        return denied();
    }
    let list = pool_list(&st, q.deleted.map(|n| format!("Deleted the pool {n} and its VMs.")), None).await;
    render(PoolsPage { c: chrome(&st, s, "pools").await, list })
}

/// Makes VMs for the pool with the lowest free numbers until it has
/// `count`. Returns how many were made and the first failure.
fn grow_pool(st: &S, pool: &str, count: u32, start: bool) -> (u32, Option<anyhow::Error>) {
    let r = (|| -> anyhow::Result<(crate::pools::Pool, crate::templates::Template, storage::Location)> {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        let p = crate::pools::get(&db, pool)?;
        let t = crate::templates::get(&db, &p.template)?;
        let l = storage::of_vm_pool(&db, p.id)?;
        drop(db);
        st.hv.usable(&l)?;
        Ok((p, t, l))
    })();
    let (p, t, l) = match r {
        Ok(x) => x,
        Err(e) => return (0, Some(e)),
    };
    if count > crate::pools::MAX_VMS {
        return (0, Some(anyhow::anyhow!("a pool holds at most {} VMs", crate::pools::MAX_VMS)));
    }
    let want = (count as usize).saturating_sub(p.vms.len());
    let mut made = 0;
    for n in p.free_numbers(want) {
        let r = st.hv.create_from_template(&t, &p.vm_name(n), start, &l.images_pool).and_then(|uuid| {
            let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
            crate::pools::add_vm(&db, p.id, n, &uuid)
        });
        match r {
            Ok(()) => made += 1,
            Err(e) => return (made, Some(e.context(format!("cannot make {}", p.vm_name(n))))),
        }
    }
    (made, None)
}

#[derive(Deserialize)]
struct PoolNewForm {
    name: String,
    template: String,
    count: u32,
    #[serde(default)]
    storage: String,
    start: Option<String>,
}

async fn pool_new(State(st): State<S>, Auth(s): Auth, Form(f): Form<PoolNewForm>) -> Response {
    if !s.user.is_admin() {
        return denied();
    }
    let act = Act::new(&st, &s, "pool", "Create pool", f.name.trim());
    let template = f.template.clone();
    let (st2, user) = (st.clone(), s.user.clone());
    let r = blocking(move || {
        let name = f.name.trim().to_string();
        if !(1..=crate::pools::MAX_VMS).contains(&f.count) {
            anyhow::bail!("a pool holds 1 to {} VMs", crate::pools::MAX_VMS);
        }
        {
            let l = location(&st2, &user, &f.storage)?;
            let db = st2.db.lock().unwrap_or_else(|p| p.into_inner());
            let t = crate::templates::get(&db, &f.template)?;
            crate::pools::create(&db, &name, t.id, user.id)?;
            storage::set_of_vm_pool(&db, &name, l.id)?;
        }
        let (made, err) = grow_pool(&st2, &name, f.count, f.start.is_some());
        Ok((name, made, f.count, err))
    })
    .await;
    act.end(&match &r {
        Ok((_, made, _, None)) => Ok(format!("{} from the template {template}", vms(*made as usize))),
        Ok((_, made, want, Some(e))) => Err(format!("made {made} of {want} VMs: {e:#}")),
        Err(e) => Err(format!("{e:#}")),
    });
    match r {
        Ok((name, _, _, None)) => hx_redirect(&format!("/pools/{}", urlencode(&name))),
        Ok((name, made, want, Some(e))) => {
            render(pool_list(&st, None, Some(format!("Made the pool {name} with {made} of {want} VMs: {e:#}"))).await)
        }
        Err(e) => render(pool_list(&st, None, Some(format!("{e:#}"))).await),
    }
}

async fn pool_body(st: &S, me: &str, name: &str, notice: Option<String>, error: Option<String>) -> Result<PoolBody, Response> {
    let r = {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        crate::pools::get(&db, name).map(|p| {
            let list = crate::pools::access(&db, p.id).unwrap_or_default();
            let there = |kind: access::Kind, n: &str| list.iter().any(|a| a.kind == kind && a.name.eq_ignore_ascii_case(n));
            let users = accounts::list_users(&db)
                .unwrap_or_default()
                .into_iter()
                .filter(|u| !u.is_admin() && !there(access::Kind::User, &u.username))
                .map(|u| u.username)
                .collect();
            let groups = crate::groups::list_groups(&db)
                .unwrap_or_default()
                .into_iter()
                .filter(|g| !there(access::Kind::Group, &g.name))
                .map(|g| g.name)
                .collect();
            (p, list, users, groups)
        })
    };
    let (pool, list, users, groups) = match r {
        Ok(x) => x,
        Err(e) => return Err((StatusCode::NOT_FOUND, format!("{e:#}")).into_response()),
    };
    let hv = st.hv.clone();
    let p2 = pool.clone();
    let rows = blocking(move || Ok(rows_of(&hv, &p2))).await.unwrap_or_default();
    let others = pool_others(st, &pool, me);
    Ok(PoolBody { others, pool, rows, list, users, groups, roles: Role::ALL, notice, error })
}

async fn pool_page(State(st): State<S>, Auth(s): Auth, Path(name): Path<String>) -> Response {
    if !s.user.is_admin() {
        return denied();
    }
    match pool_body(&st, &s.user.username, &name, None, None).await {
        Ok(body) => render(PoolPage { c: chrome(&st, s, "pools").await, body }),
        Err(r) => r,
    }
}

/// Runs `action` on each VM of the pool that can take it.
fn vms(n: usize) -> String {
    if n == 1 { "1 VM".to_string() } else { format!("{n} VMs") }
}

fn pool_act(st: &S, p: &crate::pools::Pool, action: Action) -> anyhow::Result<String> {
    let (mut done, mut skipped, mut failed) = (0, 0, Vec::new());
    for (_, u) in &p.vms {
        match st.hv.get(u) {
            Ok(vm) if vm.can(&action) => match st.hv.act(u, action) {
                Ok(()) => done += 1,
                Err(e) => failed.push(format!("{}: {e:#}", vm.name)),
            },
            _ => skipped += 1,
        }
    }
    if !failed.is_empty() {
        anyhow::bail!("{} failed for {}", action.label(), failed.join("; "));
    }
    let what = match action {
        Action::Start => "Started",
        Action::Shutdown => "Asked to shut down:",
        Action::ForceOff => "Forced off",
        _ => action.label(),
    };
    Ok(if skipped == 0 { format!("{what} {}.", vms(done)) } else { format!("{what} {} ({} skipped: not in a state for it).", vms(done), vms(skipped)) })
}

/// The pool's VMs that are not shut off, by name.
fn not_off(st: &S, vms: &[(u32, String)]) -> Vec<String> {
    vms.iter().filter_map(|(_, u)| st.hv.get(u).ok()).filter(|v| v.state.is_active()).map(|v| v.name).collect()
}

/// Deletes pool VMs (with their disks) and forgets them.
fn delete_pool_vms(st: &S, vms: &[(u32, String)]) -> anyhow::Result<()> {
    for (_, u) in vms {
        if st.hv.get(u).is_ok() {
            st.hv.delete_vm(u, true)?;
        }
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        access::forget_vm(&db, u)?;
    }
    Ok(())
}

async fn pool_op(
    State(st): State<S>,
    Auth(s): Auth,
    Path((name, op)): Path<(String, String)>,
    Form(f): Form<std::collections::HashMap<String, String>>,
) -> Response {
    if !s.user.is_admin() {
        return denied();
    }
    let what = match op.as_str() {
        "start" => "Start pool",
        "shutdown" => "Shut down pool",
        "force-off" => "Force off pool",
        "reset" => "Reset pool to template",
        "size" => "Change pool size",
        "grant" => "Give access to pool",
        "revoke" => "Take pool access away",
        "delete" => "Delete pool",
        _ => "Change pool",
    };
    let act = Act::new(&st, &s, "pool", what, &name);
    let st2 = st.clone();
    let n2 = name.clone();
    let r = blocking(move || -> anyhow::Result<(String, bool)> {
        let st = st2;
        let get = |k: &str| f.get(k).map(|v| v.trim().to_string()).unwrap_or_default();
        let p = {
            let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
            crate::pools::get(&db, &n2)?
        };
        let msg = match op.as_str() {
            "start" => pool_act(&st, &p, Action::Start)?,
            "shutdown" => pool_act(&st, &p, Action::Shutdown)?,
            "force-off" => pool_act(&st, &p, Action::ForceOff)?,
            "reset" => {
                let busy = not_off(&st, &p.vms);
                let mut n = 0;
                for (_, u) in &p.vms {
                    if st.hv.get(u).is_ok_and(|v| !v.state.is_active()) {
                        st.hv.reset_to_template(u)?;
                        n += 1;
                    }
                }
                if busy.is_empty() {
                    format!("Reset {} to the template {}.", vms(n), p.template)
                } else {
                    format!("Reset {} to the template {}; skipped {} (not shut off).", vms(n), p.template, busy.join(", "))
                }
            }
            "size" => {
                let count: u32 = get("count").parse().map_err(|_| anyhow::anyhow!("the number of VMs must be a whole number"))?;
                let have = p.vms.len() as u32;
                if count > have {
                    let (made, err) = grow_pool(&st, &p.name, count, get("start") == "yes");
                    if let Some(e) = err {
                        return Err(e.context(format!("made {made} of {}", vms((count - have) as usize))));
                    }
                    format!("Added {}; the pool has {count} now.", vms(made as usize))
                } else if count < have {
                    // the highest numbers go
                    let gone: Vec<_> = p.vms.iter().rev().take((have - count) as usize).cloned().collect();
                    let busy = not_off(&st, &gone);
                    if !busy.is_empty() {
                        anyhow::bail!("shut down {} first: shrinking deletes them", busy.join(", "));
                    }
                    delete_pool_vms(&st, &gone)?;
                    format!("Deleted {} and their disks; the pool has {count} now.", vms((have - count) as usize))
                } else {
                    format!("The pool has {count} VMs already.")
                }
            }
            "grant" | "revoke" => {
                let who = get("who");
                let (kind, target) = who
                    .split_once(':')
                    .and_then(|(k, n)| access::Kind::parse(k).map(|k| (k, n.to_string())))
                    .ok_or_else(|| anyhow::anyhow!("choose a user or group"))?;
                let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
                let group = kind == access::Kind::Group;
                if op == "grant" {
                    let role = Role::parse(&get("role")).ok_or_else(|| anyhow::anyhow!("choose a role"))?;
                    let n = crate::pools::grant(&db, p.id, kind, &target, role)?;
                    let verb = if role.manages() { "manage" } else { "use" };
                    if group { format!("Members of {n} {verb} this pool's VMs now.") } else { format!("{n} can {verb} this pool's VMs now.") }
                } else {
                    let n = crate::pools::revoke(&db, p.id, kind, &target)?;
                    if group { format!("The group {n} no longer has access to this pool.") } else { format!("{n} no longer has access to this pool.") }
                }
            }
            "delete" => {
                let busy = not_off(&st, &p.vms);
                if !busy.is_empty() {
                    anyhow::bail!("shut down {} first", busy.join(", "));
                }
                delete_pool_vms(&st, &p.vms)?;
                let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
                crate::pools::remove(&db, p.id)?;
                return Ok((p.name, true));
            }
            _ => anyhow::bail!("unknown change"),
        };
        Ok((msg, false))
    })
    .await;
    act.end(&r.as_ref().map(|(m, gone)| if *gone { "with its VMs and their disks".to_string() } else { m.clone() }));
    let (notice, error) = match r {
        Ok((pool, true)) => return hx_redirect(&format!("/pools?deleted={}", urlencode(&pool))),
        Ok((m, false)) => (Some(m), None),
        Err(e) => (None, Some(format!("{e:#}"))),
    };
    match pool_body(&st, &s.user.username, &name, notice, error).await {
        Ok(b) => render(b),
        Err(r) => r,
    }
}

// ---- ISO images ----

#[derive(Template)]
#[template(path = "iso_list.html")]
struct IsoList {
    /// Only administrators delete ISO images.
    admin: bool,
    isos: Vec<IsoFile>,
    error: Option<String>,
    notice: Option<String>,
}

#[derive(Template)]
#[template(path = "isos.html")]
struct IsosPage {
    c: Chrome,
    dir: String,
    list: IsoList,
}

async fn iso_list(st: &S, admin: bool, error: Option<String>, notice: Option<String>) -> IsoList {
    let hv = st.hv.clone();
    match blocking(move || hv.isos()).await {
        Ok(isos) => IsoList { admin, isos, error, notice },
        Err(e) => IsoList { admin, isos: vec![], error: Some(error.unwrap_or_else(|| format!("{e:#}"))), notice },
    }
}

async fn isos_page(State(st): State<S>, Auth(s): Auth) -> Response {
    if !s.user.may_upload() {
        return denied();
    }
    let list = iso_list(&st, s.user.is_admin(), None, None).await;
    render(IsosPage { c: chrome(&st, s, "isos").await, dir: st.isos_dir.display().to_string(), list })
}

pub fn valid_iso_name(n: &str) -> bool {
    n.len() <= 200
        && !n.starts_with(['.', '-'])
        && n.to_ascii_lowercase().ends_with(".iso")
        && n.chars().all(|c| c.is_ascii_alphanumeric() || "._-+".contains(c))
}

async fn iso_upload(State(st): State<S>, Auth(s): Auth, mut mp: Multipart) -> Response {
    if !s.user.may_upload() {
        return denied();
    }
    let admin = s.user.is_admin();
    let mut act = Act::new(&st, &s, "iso", "Upload ISO", "");
    let r: anyhow::Result<String> = async {
        while let Some(mut field) = mp.next_field().await? {
            if field.name() != Some("file") {
                continue;
            }
            let name = field.file_name().unwrap_or("").to_string();
            act.e.object = name.clone();
            if !valid_iso_name(&name) {
                anyhow::bail!("ISO file names must end in .iso and use only letters, digits and . _ - +");
            }
            let dest = st.isos_dir.join(&name);
            if dest.exists() {
                anyhow::bail!("there is already an ISO named {name}");
            }
            let tmp = st.isos_dir.join(format!(".upload-{}", std::process::id() as u64 ^ crate::db::now() as u64));
            let mut f = tokio::fs::File::create(&tmp).await?;
            let mut total: u64 = 0;
            let res: anyhow::Result<()> = async {
                while let Some(chunk) = field.chunk().await? {
                    total += chunk.len() as u64;
                    f.write_all(&chunk).await?;
                }
                f.sync_all().await?;
                Ok(())
            }
            .await;
            if let Err(e) = res {
                let _ = tokio::fs::remove_file(&tmp).await;
                return Err(e.context("the upload did not finish"));
            }
            tokio::fs::rename(&tmp, &dest).await?;
            let hv = st.hv.clone();
            let _ = blocking(move || hv.refresh_isos()).await;
            return Ok(format!("Uploaded {name} ({}).", crate::hv::size_label(total)));
        }
        anyhow::bail!("no file was sent")
    }
    .await;
    act.end(&r);
    match r {
        Ok(msg) => render(iso_list(&st, admin, None, Some(msg)).await),
        Err(e) => render(iso_list(&st, admin, Some(format!("{e:#}")), None).await),
    }
}

#[derive(Deserialize)]
struct IsoDeleteForm {
    name: String,
}

async fn iso_delete(State(st): State<S>, Auth(s): Auth, Form(f): Form<IsoDeleteForm>) -> Response {
    if !s.user.is_admin() {
        return denied();
    }
    let hv = st.hv.clone();
    let name = f.name.clone();
    let r = blocking(move || hv.delete_iso(&name)).await;
    Act::new(&st, &s, "iso", "Delete ISO", &f.name).end(&r.as_ref().map(|_| String::new()));
    match r {
        Ok(()) => render(iso_list(&st, true, None, Some(format!("Deleted {}.", f.name))).await),
        Err(e) => render(iso_list(&st, true, Some(format!("{e:#}")), None).await),
    }
}

// ---- accounts ----

#[derive(Template)]
#[template(path = "user_list.html")]
struct UserList {
    /// (user id, VM UUID, VM name, manages)
    vms: Vec<(i64, String, String, bool)>,
    /// (user id, group names)
    groups: Vec<(i64, Vec<String>)>,
    users: Vec<User>,
    me_id: i64,
    levels: [Level; 2],
    error: Option<String>,
    notice: Option<String>,
}

#[derive(Template)]
#[template(path = "users.html")]
struct UsersPage {
    c: Chrome,
    list: UserList,
    levels: [Level; 2],
}

impl UserList {
    fn groups_of(&self, id: &i64) -> Vec<String> {
        self.groups.iter().find(|g| g.0 == *id).map(|g| g.1.clone()).unwrap_or_default()
    }
    /// A user's VMs: (UUID, name, manages), by name.
    fn vms_of(&self, id: &i64) -> Vec<(String, String, bool)> {
        self.vms.iter().filter(|v| v.0 == *id).map(|v| (v.1.clone(), v.2.clone(), v.3)).collect()
    }
}

async fn user_list(st: &S, me_id: i64, notice: Option<String>, error: Option<String>) -> UserList {
    let hv = st.hv.clone();
    let all = blocking(move || hv.list()).await.unwrap_or_default();
    let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
    let (users, error) = match accounts::list_users(&db) {
        Ok(u) => (u, error),
        Err(e) => (vec![], Some(format!("{e:#}"))),
    };
    let mut vms = Vec::new();
    for u in users.iter().filter(|u| !u.is_admin()) {
        for (uuid, role) in access::for_user(&db, u.id).unwrap_or_default() {
            // (assignments of VMs deleted outside VMpire are not shown)
            if let Some(vm) = all.iter().find(|v| v.uuid.eq_ignore_ascii_case(&uuid)) {
                vms.push((u.id, vm.uuid.clone(), vm.name.clone(), role.manages()));
            }
        }
    }
    vms.sort_by(|a, b| a.2.to_lowercase().cmp(&b.2.to_lowercase()));
    let groups = users.iter().map(|u| (u.id, crate::groups::of_user(&db, u).unwrap_or_default())).collect();
    UserList { vms, groups, users, me_id, levels: Level::ALL, error, notice }
}

async fn users_page(State(st): State<S>, Auth(s): Auth) -> Response {
    if !s.user.is_admin() {
        return denied();
    }
    let list = user_list(&st, s.user.id, None, None).await;
    render(UsersPage { c: chrome(&st, s, "users").await, list, levels: Level::ALL })
}

async fn users_op(
    State(st): State<S>,
    Auth(s): Auth,
    Path(op): Path<String>,
    Form(f): Form<std::collections::HashMap<String, String>>,
) -> Response {
    if !s.user.is_admin() {
        return denied();
    }
    let name = f.get("name").map(|v| v.trim().to_string()).unwrap_or_default();
    let me = s.user.username.eq_ignore_ascii_case(&name);
    let what = match op.as_str() {
        "add" => "Add user",
        "level" => "Change level",
        "can-create" => "Change right to create VMs",
        "passwd" => "Set password",
        "remove" => "Remove user",
        _ => "Change user",
    };
    let act = Act::new(&st, &s, "account", what, &name);
    let st2 = st.clone();
    let r = blocking(move || -> anyhow::Result<String> {
        let get = |k: &str| f.get(k).map(|v| v.trim().to_string()).unwrap_or_default();
        let db = st2.db.lock().unwrap_or_else(|p| p.into_inner());
        match op.as_str() {
            "add" => {
                let level = Level::parse(&get("level")).ok_or_else(|| anyhow::anyhow!("unknown level"))?;
                let can_create = get("can_create") == "yes";
                // (the password is taken as typed: spaces count)
                let password = f.get("password").cloned().unwrap_or_default();
                accounts::add_user(&db, &name, &password, level, can_create)?;
                Ok(format!("Added {} {name}.", level.label().to_lowercase()))
            }
            "level" => {
                if me {
                    anyhow::bail!("you cannot change your own level");
                }
                let level = Level::parse(&get("level")).ok_or_else(|| anyhow::anyhow!("unknown level"))?;
                accounts::set_level(&db, &name, level)?;
                Ok(format!("{name} is now {}.", if level == Level::Admin { "an administrator" } else { "a user" }))
            }
            "can-create" => {
                let on = get("on") == "yes";
                accounts::set_can_create(&db, &name, on)?;
                if accounts::get_user(&db, &name)?.is_admin() {
                    return Ok(format!("{name} is an administrator and can create VMs anyway."));
                }
                Ok(format!("{name} {} create VMs.", if on { "can" } else { "can no longer" }))
            }
            "passwd" => {
                if me {
                    anyhow::bail!("change your own password on the My account page");
                }
                let password = f.get("password").cloned().unwrap_or_default();
                accounts::set_password(&db, &name, &password)?;
                Ok(format!("Set a new password for {name}; their sessions have ended."))
            }
            "remove" => {
                if me {
                    anyhow::bail!("you cannot remove your own account");
                }
                accounts::remove_user(&db, &name)?;
                Ok(format!("Removed {name}."))
            }
            _ => anyhow::bail!("unknown change"),
        }
    })
    .await;
    act.end(&r);
    let (notice, error) = match r {
        Ok(m) => (Some(m), None),
        Err(e) => (None, Some(format!("{e:#}"))),
    };
    render(user_list(&st, s.user.id, notice, error).await)
}

#[derive(Template)]
#[template(path = "group_list.html")]
struct GroupList {
    groups: Vec<crate::groups::Group>,
    /// Users who are not administrators (administrators need no groups).
    users: Vec<String>,
    /// (group id, VM UUID, VM name, manage)
    vms: Vec<(i64, String, String, bool)>,
    error: Option<String>,
    notice: Option<String>,
}

impl GroupList {
    fn non_members(&self, g: &crate::groups::Group) -> Vec<String> {
        self.users.iter().filter(|u| !g.has(u)).cloned().collect()
    }
    fn vms_of(&self, id: &i64) -> Vec<(String, String, bool)> {
        self.vms.iter().filter(|v| v.0 == *id).map(|v| (v.1.clone(), v.2.clone(), v.3)).collect()
    }
}

#[derive(Template)]
#[template(path = "groups.html")]
struct GroupsPage {
    c: Chrome,
    list: GroupList,
}

async fn group_list(st: &S, notice: Option<String>, error: Option<String>) -> GroupList {
    let hv = st.hv.clone();
    let all = blocking(move || hv.list()).await.unwrap_or_default();
    let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
    let (groups, error) = match crate::groups::list_groups(&db) {
        Ok(g) => (g, error),
        Err(e) => (vec![], Some(format!("{e:#}"))),
    };
    let users = accounts::list_users(&db).unwrap_or_default().into_iter().filter(|u| !u.is_admin()).map(|u| u.username).collect();
    let mut vms = Vec::new();
    for g in &groups {
        for (uuid, role) in access::for_group(&db, g.id).unwrap_or_default() {
            if let Some(vm) = all.iter().find(|v| v.uuid.eq_ignore_ascii_case(&uuid)) {
                vms.push((g.id, vm.uuid.clone(), vm.name.clone(), role.manages()));
            }
        }
    }
    vms.sort_by(|a, b| a.2.to_lowercase().cmp(&b.2.to_lowercase()));
    GroupList { groups, users, vms, error, notice }
}

async fn groups_page(State(st): State<S>, Auth(s): Auth) -> Response {
    if !s.user.is_admin() {
        return denied();
    }
    let list = group_list(&st, None, None).await;
    render(GroupsPage { c: chrome(&st, s, "groups").await, list })
}

async fn groups_op(
    State(st): State<S>,
    Auth(s): Auth,
    Path(op): Path<String>,
    Form(f): Form<std::collections::HashMap<String, String>>,
) -> Response {
    if !s.user.is_admin() {
        return denied();
    }
    let get = |k: &str| f.get(k).map(|v| v.trim().to_string()).unwrap_or_default();
    let what = match op.as_str() {
        "add" => "Add group",
        "remove" => "Remove group",
        "join" => "Add to group",
        "leave" => "Take out of group",
        _ => "Change group",
    };
    let named = if get("group").is_empty() { get("name") } else { get("group") };
    let act = Act::new(&st, &s, "group", what, &named);
    let r = {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        let (name, group, user) = (get("name"), get("group"), get("user"));
        match op.as_str() {
            "add" => crate::groups::add_group(&db, &name).map(|_| format!("Added the group {name}.")),
            "remove" => crate::groups::remove_group(&db, &name).map(|_| format!("Removed the group {name}.")),
            "join" => crate::groups::add_member(&db, &group, &user).map(|_| format!("Added {user} to {group}.")),
            "leave" => crate::groups::remove_member(&db, &group, &user).map(|_| format!("Took {user} out of {group}.")),
            _ => Err(anyhow::anyhow!("unknown change")),
        }
    };
    act.end(&r);
    let (notice, error) = match r {
        Ok(m) => (Some(m), None),
        Err(e) => (None, Some(format!("{e:#}"))),
    };
    render(group_list(&st, notice, error).await)
}

#[derive(Template)]
#[template(path = "password_form.html")]
struct PasswordForm {
    username: String,
    error: Option<String>,
    notice: Option<String>,
}

#[derive(Template)]
#[template(path = "account.html")]
struct AccountPage {
    c: Chrome,
    level: &'static str,
    since: String,
    pw: PasswordForm,
}

async fn account_page(State(st): State<S>, Auth(s): Auth) -> Response {
    let (level, since) = (s.user.level.label(), s.user.created());
    let pw = PasswordForm { username: s.user.username.clone(), error: None, notice: None };
    render(AccountPage { c: chrome(&st, s, "account").await, level, since, pw })
}

#[derive(Deserialize)]
struct PasswordInput {
    current: String,
    new: String,
    again: String,
}

async fn account_password(State(st): State<S>, Auth(s): Auth, jar: CookieJar, Form(f): Form<PasswordInput>) -> Response {
    let username = s.user.username.clone();
    let act = Act::new(&st, &s, "account", "Change own password", &username);
    if f.new != f.again {
        return render(PasswordForm { username, error: Some("The new passwords do not match.".into()), notice: None });
    }
    let token = jar.get(COOKIE).map(|c| c.value().to_string()).unwrap_or_default();
    let st2 = st.clone();
    let r = blocking(move || {
        let db = st2.db.lock().unwrap_or_else(|p| p.into_inner());
        accounts::change_own_password(&db, s.user.id, &f.current, &f.new, &token)
    })
    .await;
    act.end(&r.as_ref().map(|_| String::new()));
    match r {
        Ok(()) => render(PasswordForm { username, error: None, notice: Some("Your password is changed.".into()) }),
        Err(e) => {
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            render(PasswordForm { username, error: Some(format!("{e:#}.")), notice: None })
        }
    }
}

// ---- console ----

#[derive(Template)]
#[template(path = "console.html")]
struct ConsolePage {
    csrf: String,
    vm: VmSummary,
}

async fn console_page(State(st): State<S>, Auth(s): Auth, Path(uuid): Path<String>) -> Response {
    if let Err(r) = vm_role(&st, &s, &uuid) {
        return r;
    }
    let hv = st.hv.clone();
    match blocking(move || hv.get(&uuid)).await {
        Ok(vm) => render(ConsolePage { csrf: s.csrf, vm }),
        Err(_) => Redirect::to("/vms").into_response(),
    }
}

/// A WebSocket must come from VMpire's own pages (the cookie alone would
/// also be sent by another site's page).
pub(crate) fn same_origin(h: &HeaderMap) -> bool {
    let host = h.get(header::HOST).and_then(|v| v.to_str().ok());
    let origin = h.get(header::ORIGIN).and_then(|v| v.to_str().ok());
    match (host, origin) {
        (Some(host), Some(origin)) => origin == format!("https://{host}"),
        _ => false,
    }
}

async fn console_ws(
    State(st): State<S>,
    Auth(s): Auth,
    Path(uuid): Path<String>,
    headers: HeaderMap,
    jar: CookieJar,
    ws: WebSocketUpgrade,
) -> Response {
    if !same_origin(&headers) {
        return (StatusCode::FORBIDDEN, "wrong origin").into_response();
    }
    if let Err(r) = vm_role(&st, &s, &uuid) {
        return r;
    }
    let act = Act::on_vm(&st, &s, "connection", "Open console", &uuid).await;
    let hv = st.hv.clone();
    let vm = uuid.clone();
    let token = jar.get(COOKIE).map(|c| c.value().to_string()).unwrap_or_default();
    let stream = match blocking(move || hv.open_console(&uuid)).await {
        Ok(s) => s,
        Err(e) => {
            act.end(&Err(&e));
            return (StatusCode::CONFLICT, format!("{e:#}")).into_response();
        }
    };
    let stream = match stream.set_nonblocking(true).and_then(|_| tokio::net::UnixStream::from_std(stream)) {
        Ok(s) => s,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };
    ws.protocols(["binary"]).on_upgrade(move |socket| async move {
        let _open = connected(&st, act, "Close console");
        // ends with the login, or the role on the VM
        tokio::select! { _ = relay(socket, stream) => {}, _ = crate::desktop::revoked(&st, &token, &vm) => {} }
    })
}

/// Copies VNC bytes both ways until either side closes.
async fn relay(socket: WebSocket, stream: tokio::net::UnixStream) {
    use futures_util::{SinkExt, StreamExt};
    use tokio::io::AsyncReadExt;
    let (mut ws_tx, mut ws_rx) = socket.split();
    let (mut rd, mut wr) = stream.into_split();
    let to_browser = async {
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            match rd.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if ws_tx.send(Message::Binary(buf[..n].to_vec().into())).await.is_err() {
                        break;
                    }
                }
            }
        }
        let _ = ws_tx.close().await;
    };
    let to_vm = async {
        while let Some(Ok(m)) = ws_rx.next().await {
            let data = match m {
                Message::Binary(b) => b,
                Message::Close(_) => break,
                _ => continue,
            };
            if wr.write_all(&data).await.is_err() {
                break;
            }
        }
    };
    tokio::select! { _ = to_browser => {}, _ = to_vm => {} }
}

/// noVNC's code from the system package: only core/ and vendor/, plain names.
pub fn novnc_rel(path: &str) -> Option<&str> {
    if !(path.starts_with("core/") || path.starts_with("vendor/")) {
        return None;
    }
    if path.split('/').any(|c| c.is_empty() || c.starts_with('.') || c.contains(['\\', '%', '\0'])) {
        return None;
    }
    Some(path)
}

async fn novnc_file(State(st): State<S>, _a: Auth, Path(path): Path<String>) -> Response {
    let Some(rel) = novnc_rel(&path) else { return StatusCode::NOT_FOUND.into_response() };
    let kind = match rel.rsplit('.').next() {
        Some("js") | Some("mjs") => "text/javascript; charset=utf-8",
        Some("css") => "text/css",
        Some("svg") => "image/svg+xml",
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    match tokio::fs::read(st.novnc_dir.join(rel)).await {
        Ok(b) => ([(header::CONTENT_TYPE, kind), (header::CACHE_CONTROL, "max-age=3600")], b).into_response(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn novnc_paths() {
        assert_eq!(novnc_rel("core/rfb.js"), Some("core/rfb.js"));
        assert_eq!(novnc_rel("vendor/pako/lib/zlib/inflate.js"), Some("vendor/pako/lib/zlib/inflate.js"));
        for bad in ["vnc.html", "core/../../etc/passwd", "core//x.js", "core/.hidden", "core/%2e%2e/x", "app/ui.js"] {
            assert_eq!(novnc_rel(bad), None, "{bad}");
        }
    }

    #[test]
    fn connections() {
        let st = Arc::new(AppState {
            db: Arc::new(Mutex::new(crate::db::open_memory().unwrap())),
            hv: Arc::new(Hypervisor::new("test:///default")),
            isos_dir: PathBuf::new(),
            novnc_dir: PathBuf::new(),
            desktops: None,
            live: Default::default(),
            metrics: Default::default(),
            people: Default::default(),
            log_days: 90,
            post: None,
            helper: crate::helper::Helper { socket: PathBuf::new() },
        });
        let user = User { id: 1, username: "bob".into(), level: Level::User, can_create: false, created_at: 0 };
        let s = Session { user, csrf: String::new(), address: "192.0.2.7".into() };
        let open = |vm: &str| connected(&st, Act::new(&st, &s, "connection", "Open desktop", vm).vm(vm), "Close desktop");
        let log = || log::find(&st.db.lock().unwrap(), &Default::default(), 10).unwrap().iter().map(|e| format!("{} {}", e.what, e.object)).collect::<Vec<_>>();
        // a desktop's second connection is part of the first
        let (a, b, c) = (open("v1"), open("v1"), open("v2"));
        drop(a);
        assert_eq!(log(), ["Open desktop v2", "Open desktop v1"]);
        drop(b);
        assert_eq!(log()[0], "Close desktop v1");
        drop(c);
        assert_eq!((log().len(), st.live.0.lock().unwrap().len()), (4, 0));
    }

    #[test]
    fn origin() {
        let mut h = HeaderMap::new();
        h.insert(header::HOST, "vm.example:9443".parse().unwrap());
        assert!(!same_origin(&h));
        h.insert(header::ORIGIN, "https://vm.example:9443".parse().unwrap());
        assert!(same_origin(&h));
        h.insert(header::ORIGIN, "https://evil.example".parse().unwrap());
        assert!(!same_origin(&h));
    }
}
