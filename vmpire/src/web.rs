//! The web interface: axum routes, askama pages, htmx partials.

use crate::customize::Settings;
use crate::helper::Secret;
use crate::access::{self, Role};
use crate::accounts::{self, Level, Session, User};
use crate::edit::Edit;
use crate::hv::{Action, Hypervisor, IsoFile, VmDetails, VmState, VmSummary};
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
use std::collections::{BTreeMap, HashMap};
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
    /// Failed logins, to refuse guessing.
    pub guard: crate::guard::Guard,
    /// Lists of people that were previewed.
    pub lists: crate::roster::Waiting,
    /// Logins with the host's passwords.
    pub host: crate::host::HostLogins,
    /// How long the activity log goes back.
    pub log_days: u32,
    /// Where monthly reports are mailed, if anywhere.
    pub post: Option<crate::report::Post>,
    /// The service that works on the VMs' disks.
    pub helper: crate::helper::Helper,
    /// Disks exported, to be downloaded.
    pub exports: Arc<crate::export::Exports>,
    /// VMpire's own files (the list of cloud images).
    pub state_dir: PathBuf,
    /// The administrator's own distribution logos.
    pub logos_dir: PathBuf,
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
        .route("/vms/{uuid}/export", get(vm_export))
        .route("/vms/{uuid}/hw/{op}", post(vm_edit))
        .route("/vms/{uuid}/notes", post(vm_notes_save))
        .route("/vms/{uuid}/delete", post(vm_delete))
        .route("/vms/{uuid}/access/{op}", post(vm_access_op))
        .route("/vms/{uuid}/template", post(vm_make_template))
        .route("/vms/{uuid}/rename", post(vm_rename))
        .route("/templates", get(templates_page))
        .route("/vms/new-from-template", post(new_vm_from_template))
        .route("/pools", get(pools_page))
        .route("/pools/new", post(pool_new))
        .route("/pools/{name}", get(pool_page))
        .route("/pools/{name}/bulk", get(pool_bulk))
        .route("/pools/{name}/rows", get(pool_rows))
        .route("/pools/{name}/people", get(pool_people_page).post(pool_people).layer(DefaultBodyLimit::max(crate::roster::MAX_FILE + 65536)))
        .route("/pools/{name}/people/apply", post(pool_people_apply))
        .route("/pools/{name}/{op}", post(pool_op))
        .route("/templates/delete", post(template_delete))
        .route("/vms/{uuid}/{action}", post(vm_action))
        .route("/vms/{uuid}/console", get(console_page))
        .route("/vms/{uuid}/console/ws", get(console_ws))
        .route("/novnc/{*path}", get(novnc_file))
        .route("/users", get(users_page))
        .route("/users/{op}", post(users_op))
        .route("/users/{id}/profile", get(user_page).post(user_profile_save))
        .route("/users/{id}/picture", get(user_picture).post(user_picture_upload).layer(DefaultBodyLimit::max(crate::profiles::MAX_PICTURE + 65536)))
        .route("/users/{id}/picture/remove", post(user_picture_remove))
        .route("/users/{id}/notes", post(user_notes_save))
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
        .route("/templates/note", post(template_note))
        .route("/templates/rename", post(template_rename))
        .route("/templates/cloud-init", get(about_cloud_init))
        .route("/templates/list", get(template_list_part))
        .route("/templates/import/cancel", post(template_import_cancel))
        .route("/templates/import/images", post(cloud_images_check))
        .route("/templates/import", get(template_import_page).post(template_import).layer(DefaultBodyLimit::disable()))
        .route("/isos", get(isos_page))
        .route("/isos/upload", post(iso_upload).layer(DefaultBodyLimit::disable()))
        .route("/isos/delete", post(iso_delete))
        .route("/isos/cancel", post(iso_cancel))
        .route("/isos/list", get(iso_list_part))
        .route("/isos/download", post(iso_download))
        .route("/isos/images", post(iso_images_check))
        .route("/assets/htmx.min.js", get(|| asset("text/javascript", include_str!("../assets/htmx.min.js"))))
        .route("/favicon.ico", get(|| asset("image/svg+xml", include_str!("../../data/logo/vmpire-mark.svg"))))
        .route("/assets/touch-icon.png", get(|| asset("image/png", &include_bytes!("../assets/touch-icon.png")[..])))
        .route("/assets/wordmark.png", get(|| asset("image/png", &include_bytes!("../assets/wordmark.png")[..])))
        .route("/distro/{key}", get(distro_icon))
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

/// Differs whenever the pages' style or scripts do. It is in their addresses,
/// so that after an upgrade browsers do not use the ones they have kept.
pub(crate) fn assets_version() -> &'static str {
    static V: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        let all = [include_str!("../assets/style.css"), include_str!("../assets/app.js"), include_str!("../assets/console.js"), include_str!("../assets/htmx.min.js")];
        // (FNV-1a)
        let h = all.iter().flat_map(|a| a.bytes()).fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3));
        format!("{h:016x}")
    });
    &V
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

/// How a login ended.
enum Entry {
    In(String),
    No(String),
    TooMany(crate::guard::Refused),
}

/// Checks a login and logs it. Takes as long as the host takes, for an
/// account that logs in with the host's password; the database is not
/// locked meanwhile.
fn enter(st: &S, typed: &str, password: &str, from: &str) -> anyhow::Result<Entry> {
    let typed = typed.trim();
    let db = || st.db.lock().unwrap_or_else(|p| p.into_inner());
    let known = accounts::who(&db(), typed);
    let host = known.as_ref().filter(|u| u.host);
    let write = |ok: bool, detail: &str| {
        let e = log::Entry {
            user: known.as_ref().map(|u| u.username.clone()).unwrap_or_else(|| log::UNKNOWN.into()),
            address: from.into(),
            kind: "login".into(),
            what: "Log in".into(),
            ok,
            detail: detail.into(),
            ..Default::default()
        };
        log::write(&db(), &e, log::to_stderr);
    };
    // (counted by the account's name, however it was typed)
    let name = known.as_ref().map_or(typed, |u| &u.username);
    let tried = if host.is_some() { st.guard.begin_host(name, from) } else { st.guard.begin(name, from) };
    let tried = match tried {
        Ok(a) => a,
        // (refused: the password is not even looked at)
        Err(no) => {
            if no.first {
                write(false, "refused: too many failed logins");
            }
            return Ok(Entry::TooMany(no));
        }
    };
    let token = match host {
        None => accounts::login(&db(), name, password)?,
        Some(u) => {
            let a = st.host.ask(&u.username, password, from);
            match &a {
                // (unless the account was changed or removed meanwhile)
                crate::host::Answer::Yes => {
                    let db = db();
                    match accounts::get_user_by_id(&db, u.id) {
                        Ok(now) if now.host => Some(accounts::start_session(&db, u.id)?),
                        _ => None,
                    }
                }
                crate::host::Answer::Wrong => None,
                a => {
                    // (only a wrong password is a guess)
                    st.guard.undo(&tried);
                    write(false, &match a {
                        crate::host::Answer::Failed(e) => format!("the host's login system: {e}"),
                        crate::host::Answer::Expired => "the host's password has expired".into(),
                        _ => "the host does not let this account log in".into(),
                    });
                    return Ok(Entry::No(a.message().into()));
                }
            }
        }
    };
    let Some(token) = token else {
        write(false, "wrong user name or password");
        return Ok(Entry::No("Wrong user name or password.".into()));
    };
    st.guard.succeeded(&tried);
    let _ = accounts::touch(&db(), &token, from);
    write(true, if host.is_some() { "with the host's password" } else { "" });
    Ok(Entry::In(token))
}

async fn login(State(st): State<S>, ConnectInfo(addr): ConnectInfo<SocketAddr>, jar: CookieJar, Form(f): Form<LoginForm>) -> Response {
    let r = blocking(move || enter(&st, &f.username, &f.password, &peer(Some(&ConnectInfo(addr))))).await;
    match r {
        Ok(Entry::In(token)) => {
            let c = Cookie::build((COOKIE, token))
                .path("/")
                .secure(true)
                .http_only(true)
                .same_site(SameSite::Strict)
                .build();
            (jar.add(c), Redirect::to("/")).into_response()
        }
        Ok(Entry::TooMany(no)) => {
            (StatusCode::TOO_MANY_REQUESTS, render(LoginPage { error: Some(no.message()) })).into_response()
        }
        Ok(Entry::No(why)) => {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            render(LoginPage { error: Some(why) })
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
    /// The address of the user's picture, if they have one.
    pub picture: Option<String>,
}

pub(crate) async fn chrome(st: &S, s: Session, nav: &'static str) -> Chrome {
    let hv = st.hv.clone();
    let host = blocking(move || hv.host_name()).await.unwrap_or_else(|_| "this host".into());
    let picture = {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        crate::profiles::get(&db, s.user.id).ok().filter(|p| p.has_picture()).map(|p| format!("/users/{}/picture?v={}", s.user.id, p.picture_at))
    };
    Chrome {
        picture,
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
    /// Its distribution's icon (HTML), if known.
    icon: String,
    vm: VmSummary,
    buttons: Vec<Button>,
    role: Option<Role>,
}

/// A part of the VM list: one VM, or those of a pool, which can be closed.
struct Part {
    pool: Option<String>,
    rows: Vec<Row>,
}

impl Part {
    fn name(&self) -> String {
        self.pool.as_deref().or(self.rows.first().map(|r| r.vm.name.as_str())).unwrap_or_default().to_lowercase()
    }
    /// How many of its VMs are in each state, for those that are in any.
    fn states(&self) -> Vec<(VmState, usize)> {
        use VmState::*;
        let n = |s| self.rows.iter().filter(|r| r.vm.state == s).count();
        [Crashed, Other, Paused, Suspended, Running, ShuttingDown, ShutOff].into_iter().map(|s| (s, n(s))).filter(|s| s.1 > 0).collect()
    }
}

/// Puts the VMs of each pool together, by their numbers, and all in the order
/// of their names. Who sees only one VM of a pool has it as any other VM.
fn parts(rows: Vec<Row>, pools: &[crate::pools::Pool]) -> Vec<Part> {
    let places: HashMap<&str, (usize, u32)> = pools.iter().enumerate().flat_map(|(i, p)| p.vms.iter().map(move |v| (v.1.as_str(), (i, v.0)))).collect();
    let mut of: BTreeMap<usize, Vec<(u32, Row)>> = BTreeMap::new();
    let mut out = Vec::new();
    for r in rows {
        match places.get(r.vm.uuid.to_ascii_lowercase().as_str()) {
            Some((i, n)) => of.entry(*i).or_default().push((*n, r)),
            None => out.push(Part { pool: None, rows: vec![r] }),
        }
    }
    for (i, mut rows) in of {
        rows.sort_by_key(|r| r.0);
        let pool = (rows.len() > 1).then(|| pools[i].name.clone());
        out.push(Part { pool, rows: rows.into_iter().map(|r| r.1).collect() });
    }
    out.sort_by_key(|p| p.name());
    out
}

#[derive(Template)]
#[template(path = "vm_table.html")]
struct VmTable {
    parts: Vec<Part>,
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
    let st2 = st.clone();
    let vms = blocking(move || {
        let vms = st2.hv.list()?;
        find_distros(&st2, vms.iter().map(|v| v.uuid.as_str()));
        Ok(vms)
    });
    match vms.await {
        Ok(vms) => {
            let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
            let distros = crate::distro::vms(&db).unwrap_or_default();
            let rows = vms
                .into_iter()
                .filter_map(|vm| {
                    let role = access::role(&db, user, &vm.uuid)?;
                    let icon = distros.get(&vm.uuid.to_ascii_lowercase()).map(|d| distro_img(d, "small")).unwrap_or_default();
                    Some(Row { icon, buttons: buttons(st, user, role, &vm), vm, role: Some(role) })
                })
                .collect();
            let parts = parts(rows, &crate::pools::list(&db).unwrap_or_default());
            VmTable { parts, error, admin: user.is_admin() }
        }
        Err(e) => VmTable { parts: vec![], error: Some(format!("{e:#}")), admin: user.is_admin() },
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
    /// The pool it belongs to, which gives it its name.
    pool: Option<String>,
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
    notes: NotesPanel,
    icon: String,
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
    /// Whose it is, if each VM of the pool belongs to one person.
    owner: Option<Option<String>>,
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
    let owner = crate::pools::owner(&db, uuid).unwrap_or_default();
    VmAccess { owner, uuid: uuid.to_string(), admin: user.is_admin(), list, users, groups, roles: Role::ALL, notice, error, pool }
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
    /// May give fixed addresses.
    admin: bool,
    d: VmDetails,
    isos: Vec<(String, String)>,
    nets: Vec<(String, String)>,
    cpus: crate::cpu::CpuChoices,
    storages: Vec<(String, String)>,
    /// Where its disks are: (device, location), of those in one.
    places: Vec<(String, String)>,
    /// The guest's settings, for who may change them; none for Windows.
    guest: Option<GuestFields>,
    /// Settings are kept, and applied again after a reset.
    kept: bool,
    /// Whose password a reset asks for.
    ask_for: Option<String>,
    no_helper: Option<&'static str>,
    /// A disk that can be downloaded, for who manages the VM.
    export: Option<crate::export::Export>,
    /// What the VM is busy with, and percent done: nothing can be changed.
    job: Option<(String, u64)>,
    notice: Option<String>,
    error: Option<String>,
}

async fn status(st: &S, user: &User, role: Role, uuid: String, error: Option<String>) -> Result<VmStatus, Response> {
    let hv = st.hv.clone();
    let can_template = may_template(user, role);
    let pool = {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        crate::pools::of_vm(&db, &uuid).ok().flatten().map(|p| p.0)
    };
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
            pool,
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
    let admin = user.is_admin();
    let (st2, user) = (st.clone(), user.clone());
    let r = blocking(move || {
        let storages = location_choices(&st2, &user);
        let (kept, again) = {
            let db = st2.db.lock().unwrap_or_else(|p| p.into_inner());
            (crate::customize::of_vm(&db, &uuid)?, crate::customize::after_reset(&db, &uuid, "x")?)
        };
        let guest = (role.manages() && !hv.os_kind(&uuid)?.starts_with("windows")).then(|| GuestFields { existing: true, ..GuestFields::new(&kept.clone().unwrap_or_default(), &user) });
        let ask_for = again.filter(|g| g.set_password).map(|g| g.user);
        let guest = (guest, kept.is_some(), ask_for);
        let d = hv.details(&uuid)?;
        let places = {
            let db = st2.db.lock().unwrap_or_else(|p| p.into_inner());
            storage::places_of(&storage::list(&db)?, &d)
        };
        Ok((guest, (d, places), hv.isos().unwrap_or_default(), net_choices(&hv), hv.cpu_choices().unwrap_or_default(), storages))
    })
    .await;
    match r {
        Ok(((guest, kept, ask_for), (d, places), isos, nets, cpus, storages)) => Ok(VmHw {
            guest,
            kept,
            ask_for,
            no_helper: st.helper.missing(),
            export: st.exports.get(&d.summary.uuid).filter(|_| role.manages()),
            cpus,
            storages,
            places,
            manage: role.manages() && job.is_none(),
            admin,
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
    let notes = vm_notes_panel(&st, role, &hw.d.summary.uuid, None, None, None);
    let icon = distro_img(&vm_distro(&st, &hw.d), "big");
    render(VmPage { c: chrome(&st, s, "vms").await, name: hw.d.summary.name.clone(), uuid: hw.d.summary.uuid.clone(), status, hw, access, notes, icon })
}

fn vm_notes_panel(st: &S, role: Role, uuid: &str, mine: Option<String>, notice: Option<String>, error: Option<String>) -> NotesPanel {
    let notes = {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        crate::profiles::notes(&db, &crate::profiles::Of::Vm(uuid)).unwrap_or_default()
    };
    let can_edit = role.manages();
    let hint = if can_edit {
        "What this VM is for, and anything worth knowing about it as it ages: changes, upgrades, who to ask. Those who manage it can change the notes; those who use it can read them."
    } else {
        "What this VM is for, and anything worth knowing about it, from those who manage it."
    };
    NotesPanel {
        id: "vm-notes",
        title: "Notes",
        hint: hint.into(),
        action: format!("/vms/{uuid}/notes"),
        can_edit,
        last: last_change(&notes),
        notes,
        mine,
        error,
        notice,
    }
}

async fn vm_notes_save(State(st): State<S>, Auth(s): Auth, Path(uuid): Path<String>, Form(f): Form<NotesInput>) -> Response {
    let role = match vm_role(&st, &s, &uuid) {
        Ok(r) if r.manages() => r,
        _ => return denied(),
    };
    let act = Act::on_vm(&st, &s, "vm", "Change notes", &uuid).await;
    let r = {
        let mut db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        crate::profiles::save_notes(&mut db, &crate::profiles::Of::Vm(&uuid), &f.notes, f.rev, &s.user.username, crate::db::now())
    };
    let r = r.map(|_| "Saved the notes.".to_string()).map_err(|e| format!("{e:#}"));
    act.end(&r);
    match r {
        Ok(m) => render(vm_notes_panel(&st, role, &uuid, None, Some(m), None)),
        Err(e) => render(vm_notes_panel(&st, role, &uuid, Some(f.notes), None, Some(e))),
    }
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
        "disk-compact" => "Compact disk",
        "disk-export" => "Export disk",
        "export-remove" => "Remove exported disk",
        "disk-remove" => "Remove disk",
        "cd" => "Change CD",
        "cd-remove" => "Remove CD drive",
        "cd-add" => "Add CD drive",
        "nic-add" => "Add network card",
        "nic-remove" => "Remove network card",
        "nic-address" => "Change fixed address",
        "boot" => "Change boot order",
        "reset" => "Reset to template",
        "customize" => "Set up guest",
        "customize-forget" => "Forget guest settings",
        _ => "Change VM",
    };
    let later = matches!(op.as_str(), "disk-move" | "disk-compact" | "disk-export") || (op == "disk-grow" && f.contains_key("choice"));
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
            "disk-compact" => return hv.compact_disk(&st2.helper, &u, &get("target"), move |r| act2.end(r)),
            "disk-export" => {
                let format = crate::export::Format::parse(&get("format"))?;
                return hv.export_disk(&st2.helper, st2.exports.clone(), &st2.isos_dir, &u, &get("target"), format, move |r| act2.end(r));
            }
            "export-remove" => return Ok(if st2.exports.remove(&u) { "Removed the exported file." } else { "The exported file is gone already." }.into()),
            // (the page offers the choice while the VM is shut off)
            "disk-grow" if later && get("inside") == "yes" => return hv.grow_disk_and_partition(&st2.helper, &u, &get("target"), num("gib")?, move |r| act2.end(r)),
            "disk-grow" if later => return hv.grow_disk_only(&st2.helper, &u, &get("target"), num("gib")?, move |r| act2.end(r)),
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
            "nic-address" => {
                if !user.is_admin() {
                    anyhow::bail!("only administrators give VMs fixed addresses");
                }
                let to = Some(get("address")).filter(|a| !a.is_empty()).map(|a| crate::addresses::parse(&a)).transpose()?;
                hv.set_address(&u, &get("mac"), to)?;
                return Ok(match to {
                    Some(a) => format!("Its address is always {a} from now on. A running guest takes it when it next asks for one, at the latest at its next start."),
                    None => "It gets any free address from now on.".into(),
                });
            }
            "boot" => Edit::BootCdFirst(get("first") == "cd"),
            "reset" => return reset_vm(&st2, &u, password(f.get("password").map(String::as_str).unwrap_or_default())?),
            "customize" => return customize_vm(&st2, &user, &u, &GuestInput::from_map(&f)),
            "customize-forget" => {
                let db = st2.db.lock().unwrap_or_else(|p| p.into_inner());
                crate::customize::keep_for_vm(&db, &u, None)?;
                return Ok("VMpire no longer sets this guest up after a reset.".into());
            }
            _ => anyhow::bail!("unknown change"),
        };
        hv.edit(&u, edit)
    })
    .await;
    // (work that has started tells how it ended)
    if !later || r.is_err() {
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

/// Downloads the disk that was exported; one that broke off can go on.
async fn vm_export(State(st): State<S>, Auth(s): Auth, Path(uuid): Path<String>, headers: axum::http::HeaderMap) -> Response {
    use tokio::io::{AsyncReadExt, AsyncSeekExt};
    if let Err(r) = vm_manager(&st, &s, &uuid) {
        return r;
    }
    let gone = || (StatusCode::NOT_FOUND, "The exported file is gone; export the disk again.").into_response();
    let Some(e) = st.exports.get(&uuid) else { return gone() };
    let Ok(mut file) = tokio::fs::File::open(e.path()).await else { return gone() };
    let get = |h: header::HeaderName| headers.get(h).and_then(|v| v.to_str().ok());
    // (the rest of another file is no use)
    let wanted = get(header::RANGE).filter(|_| get(header::IF_RANGE).is_none_or(|t| t == e.tag()));
    let part = match crate::export::range(wanted, e.size) {
        Ok(p) => p,
        Err(()) => return (StatusCode::RANGE_NOT_SATISFIABLE, [(header::CONTENT_RANGE, format!("bytes */{}", e.size))]).into_response(),
    };
    let (from, len) = part.unwrap_or((0, e.size));
    if file.seek(std::io::SeekFrom::Start(from)).await.is_err() {
        return gone();
    }
    if from == 0 {
        Act::on_vm(&st, &s, "vm", "Download exported disk", &uuid).await.ok(&e.name);
    }
    let body = futures_util::stream::try_unfold(file.take(len), |mut f| async move {
        let mut buf = vec![0; 256 * 1024];
        let n = f.read(&mut buf).await?;
        buf.truncate(n);
        Ok::<_, std::io::Error>((n > 0).then_some((buf, f)))
    });
    let mut r = axum::body::Body::from_stream(body).into_response();
    let mut set = |h: header::HeaderName, v: String| {
        if let Ok(v) = HeaderValue::from_str(&v) {
            r.headers_mut().insert(h, v);
        }
    };
    set(header::CONTENT_TYPE, "application/octet-stream".into());
    set(header::CONTENT_DISPOSITION, format!("attachment; filename=\"{}\"", e.name));
    set(header::CONTENT_LENGTH, len.to_string());
    set(header::ACCEPT_RANGES, "bytes".into());
    set(header::ETAG, e.tag());
    if part.is_some() {
        set(header::CONTENT_RANGE, format!("bytes {from}-{}/{}", from + len - 1, e.size));
        *r.status_mut() = StatusCode::PARTIAL_CONTENT;
    }
    r
}

/// Sets up the guest of a VM there is already.
fn customize_vm(st: &S, by: &User, uuid: &str, i: &GuestInput) -> anyhow::Result<String> {
    let (mut g, secret) = i.settings(by)?;
    if g.is_empty() {
        anyhow::bail!("there is nothing to change: every field is empty");
    }
    let (pool, kept) = {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        (crate::pools::of_vm(&db, uuid)?, crate::customize::of_vm(&db, uuid)?)
    };
    let kept = kept.unwrap_or_default();
    if !by.is_admin() {
        g.script = kept.script.clone();
    }
    // (what was installed and run stays in the settings for a reset)
    let now = g.since(&kept);
    st.hv.customize(uuid, &st.helper, &now, secret, None, false)?;
    let more = if now.at_first_start() { " Packages and scripts follow when it starts." } else { "" };
    if let Some((p, _)) = pool {
        return Ok(format!("Set up the guest: {}.{more} After a reset it gets the settings of the pool {p} again.", now.label()));
    }
    let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
    crate::customize::keep_for_vm(&db, uuid, Some(&g))?;
    let what = if now.is_empty() { "its packages and script were there already".into() } else { now.label() };
    Ok(format!("Set up the guest: {what}.{more}"))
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

#[derive(Deserialize)]
struct RenameForm {
    new: String,
}

/// Renames a shut-off VM. A pool's VMs are named by their numbers.
async fn vm_rename(State(st): State<S>, Auth(s): Auth, Path(uuid): Path<String>, Form(f): Form<RenameForm>) -> Response {
    if let Err(r) = vm_manager(&st, &s, &uuid) {
        return r;
    }
    let act = Act::on_vm(&st, &s, "vm", "Rename", &uuid).await;
    let (st2, u, new) = (st.clone(), uuid.clone(), f.new.trim().to_string());
    let r = blocking(move || {
        let pool = {
            let db = st2.db.lock().unwrap_or_else(|p| p.into_inner());
            crate::pools::of_vm(&db, &u)?
        };
        if let Some((p, _)) = pool {
            anyhow::bail!("it belongs to the pool {p}, whose VMs are named by their numbers");
        }
        st2.hv.rename_vm(&u, &new)?;
        Ok(new)
    })
    .await;
    act.end(&r.as_ref().map(|n| format!("to {n}")));
    match r {
        Ok(_) => hx_redirect(&format!("/vms/{uuid}")),
        Err(e) => match status(&st, &s.user, Role::Manage, uuid, Some(format!("Renaming failed: {e:#}"))).await {
            Ok(t) => render(t),
            Err(r) => r,
        },
    }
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

// ---- settings for the guest ----

#[derive(Template, Default)]
#[template(path = "guest_fields.html")]
struct GuestFields {
    hostname: String,
    timezone: String,
    user: String,
    set_password: bool,
    ssh_keys: String,
    ssh_passwords: bool,
    packages: String,
    script: String,
    /// Only administrators give scripts.
    admin: bool,
    /// For a VM there is already, rather than a new one.
    existing: bool,
    /// For a pool: its VMs have their own names.
    pool: bool,
    /// The password is asked for later, not here.
    ask: bool,
    /// Whether the template has cloud-init; None: it is chosen in the form
    /// (app.js then shows what is for that one).
    cloud: Option<bool>,
}

/// A template to choose in a form.
struct TemplateChoice {
    name: String,
    label: String,
    cloud: bool,
    note: String,
}

impl GuestFields {
    fn new(s: &Settings, user: &User) -> GuestFields {
        GuestFields {
            hostname: s.hostname.clone().unwrap_or_default(),
            timezone: s.timezone.clone().unwrap_or_default(),
            user: if s.user.is_empty() { "root".into() } else { s.user.clone() },
            set_password: s.set_password,
            ssh_keys: s.ssh_keys.join("\n"),
            ssh_passwords: s.ssh_passwords,
            packages: s.packages.join(" "),
            script: s.script.clone().unwrap_or_default(),
            admin: user.is_admin(),
            ..Default::default()
        }
    }
}

/// What a form with these fields says.
#[derive(Deserialize, Clone, Default)]
#[serde(default)]
struct GuestInput {
    customize: Option<String>,
    hostname: String,
    timezone: String,
    guest_user: String,
    password: String,
    set_password: Option<String>,
    ssh_keys: String,
    ssh_passwords: Option<String>,
    packages: String,
    script: String,
}

impl GuestInput {
    fn from_map(f: &std::collections::HashMap<String, String>) -> GuestInput {
        let get = |k: &str| f.get(k).cloned().unwrap_or_default();
        GuestInput {
            customize: f.get("customize").cloned(),
            hostname: get("hostname"),
            timezone: get("timezone"),
            guest_user: get("guest_user"),
            password: get("password"),
            set_password: f.get("set_password").cloned(),
            ssh_keys: get("ssh_keys"),
            ssh_passwords: f.get("ssh_passwords").cloned(),
            packages: get("packages"),
            script: get("script"),
        }
    }

    /// The settings as they stand, good or not.
    fn raw(&self) -> Settings {
        let some = |v: &str| Some(v.trim().to_string()).filter(|v| !v.is_empty());
        Settings {
            hostname: some(&self.hostname),
            timezone: some(&self.timezone),
            user: some(&self.guest_user).unwrap_or_else(|| "root".into()),
            set_password: self.set_password.is_some() || !self.password.is_empty(),
            ssh_keys: self.ssh_keys.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(String::from).collect(),
            ssh_passwords: self.ssh_passwords.is_some(),
            packages: self.packages.split(|c: char| c == ',' || c.is_whitespace()).filter(|p| !p.is_empty()).map(String::from).collect(),
            script: some(&self.script),
        }
    }

    fn settings(&self, by: &User) -> anyhow::Result<(Settings, Option<Secret>)> {
        let s = self.raw();
        if s.script.is_some() && !by.is_admin() {
            anyhow::bail!("only administrators give scripts to run");
        }
        s.check()?;
        Ok((s, password(&self.password)?))
    }
}

/// A password from a form, None if it is empty.
fn password(p: &str) -> anyhow::Result<Option<Secret>> {
    if p.is_empty() {
        return Ok(None);
    }
    crate::customize::check_password(p)?;
    Ok(Some(Secret(p.into())))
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
    customize: bool,
    guest: GuestFields,
    /// Why VMpire cannot set up guests here.
    no_helper: Option<&'static str>,
    name: String,
    template: String,
    start: bool,
    templates: Vec<TemplateChoice>,
    storage: String,
    storages: Vec<(String, String)>,
    disk_gib: String,
}

#[derive(Deserialize, Clone, Default)]
struct FromTemplateInput {
    #[serde(default)]
    name: String,
    #[serde(default)]
    template: String,
    #[serde(default)]
    storage: String,
    /// GiB; empty: as large as the template's
    #[serde(default)]
    disk_gib: String,
    start: Option<String>,
    #[serde(flatten)]
    guest: GuestInput,
}

impl FromTemplateInput {
    /// The first disk's least size, in bytes.
    fn grow(&self) -> anyhow::Result<Option<u64>> {
        let t = self.disk_gib.trim();
        if t.is_empty() {
            return Ok(None);
        }
        match t.parse::<u64>() {
            Ok(n) if (1..=64 * 1024).contains(&n) => Ok(Some(n << 30)),
            _ => anyhow::bail!("the disk size is in GiB, from 1 to 65536 (or empty: the template's)"),
        }
    }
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
            let cloud = i.t.cloud_init();
            let label = format!("{} ({}, {} CPUs, {}, {}{})", i.t.name, i.t.os_label(), i.vcpus, i.memory(), i.disk_summary(), if cloud { ", cloud-init" } else { "" });
            TemplateChoice { name: i.t.name.clone(), label, cloud, note: i.t.note().into() }
        })
        .collect();
    let storages = location_choices(st, user);
    Some(FromTemplateForm { customize: i.guest.customize.is_some(), guest: GuestFields::new(&i.guest.raw(), user), no_helper: st.helper.missing(), error, name: i.name, template: i.template, start: i.start.is_some(), templates, storage: i.storage, storages, disk_gib: i.disk_gib })
}

#[derive(Deserialize)]
struct NewVmQuery {
    template: Option<String>,
}

/// Makes a VM from a template and sets up its guest before it starts. If
/// that fails, there is no VM.
fn make_customized(st: &S, t: &crate::templates::Template, name: &str, start: bool, images: &str, grow: Option<u64>, g: &Settings, secret: Option<Secret>) -> anyhow::Result<String> {
    if t.os.starts_with("windows") {
        anyhow::bail!("only Linux guests can be set up; {} is made from a Windows VM", t.name);
    }
    if let Some(why) = st.helper.missing() {
        anyhow::bail!("{why}");
    }
    if t.cloud_init() {
        crate::cloudinit::check(g, secret.is_some())?;
    }
    let uuid = st.hv.create_from_template(t, name, false, images, grow)?;
    inherit_distro(st, &uuid, &t.name);
    if let Err(e) = st.hv.customize(&uuid, &st.helper, g, secret, None, true) {
        st.hv.delete_vm(&uuid, true).with_context(|| format!("setting up the guest failed ({e:#}), and the new VM could not be removed"))?;
        return Err(e.context("setting up the guest failed, so no VM was made"));
    }
    if start {
        st.hv.act(&uuid, Action::Start).context("the VM was created but did not start")?;
    }
    Ok(uuid)
}

/// A VM's distribution. One VMpire has not recorded (made before it
/// did) is taken from its template, its CD's ISO or its OS type, and kept
/// until its guest says.
fn vm_distro(st: &S, d: &crate::hv::VmDetails) -> String {
    let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
    let uuid = &d.summary.uuid;
    let kept = crate::distro::vm_entry(&db, uuid);
    if let Some((k, _)) = kept.as_ref().filter(|(_, how)| how != crate::distro::OS_TYPE) {
        return k.clone();
    }
    let found = d
        .template
        .as_deref()
        .and_then(|t| template_distro(&db, t, None))
        .filter(|k| k != "linux")
        .or_else(|| d.disks.iter().filter(|k| k.cdrom).find_map(|k| crate::distro::from_name(&k.file_name())).map(String::from));
    if let Some(f) = found {
        let _ = crate::distro::set_vm(&db, uuid, &f, crate::distro::ORIGIN, crate::db::now());
        return f;
    }
    // (only the OS type's label, "Linux" or "Windows 11 ...": kept as a
    // guess anything better replaces)
    let os = d.os.to_ascii_lowercase();
    let guess = if os.starts_with("windows") { "windows" } else if os.starts_with("linux") { "linux" } else { "" };
    if kept.as_ref().map(|k| k.0.as_str()) != Some(guess) {
        let _ = crate::distro::set_vm(&db, uuid, guess, crate::distro::OS_TYPE, crate::db::now());
    }
    guess.to_string()
}

/// Has the distribution of each of these VMs recorded, for lists of them: a
/// template that says nothing of its own is what one of its VMs says it is.
/// (Not while the database is locked.)
fn find_distros<'a>(st: &S, uuids: impl Iterator<Item = &'a str>) {
    let known = {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        crate::distro::vms(&db).unwrap_or_default()
    };
    let new: Vec<_> = uuids.filter(|u| !known.contains_key(&u.to_ascii_lowercase())).filter_map(|u| st.hv.details(u).ok()).collect();
    let mut from = None;
    for d in &new {
        if let Some(t) = &d.template {
            let from = from.get_or_insert_with(|| st.hv.made_from().unwrap_or_default());
            let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
            if template_distro(&db, t, None).is_none_or(|k| k == "linux")
                && let Some(k) = from.iter().filter(|f| f.1 == *t).find_map(|f| crate::distro::said_by(&db, &f.0))
            {
                let _ = crate::distro::set_template(&db, t, &k, crate::db::now());
            }
        }
        vm_distro(st, d);
    }
}

/// A template's distribution: recorded, or found in its name or what it
/// was made from (and then recorded).
fn template_distro(db: &rusqlite::Connection, name: &str, t: Option<&crate::templates::Template>) -> Option<String> {
    if let Some(k) = crate::distro::of_template(db, name) {
        return Some(k);
    }
    let owned;
    let t = match t {
        Some(t) => t,
        None => {
            owned = crate::templates::get(db, name).ok()?;
            &owned
        }
    };
    let found = crate::distro::from_name(&t.source_vm)
        .or_else(|| crate::distro::from_name(&t.name))
        .or_else(|| t.os.starts_with("windows").then_some("windows"))?;
    let _ = crate::distro::set_template(db, &t.name, found, crate::db::now());
    Some(found.to_string())
}

/// A VM made from a template gets its distribution, for its icon.
fn inherit_distro(st: &S, uuid: &str, template: &str) {
    let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(d) = template_distro(&db, template, None) {
        let _ = crate::distro::set_vm(&db, uuid, &d, crate::distro::ORIGIN, crate::db::now());
    }
}

/// Resets a VM to its template and sets up the guest again as it was.
/// Returns what there is to say besides that it was reset.
fn reset_vm(st: &S, uuid: &str, secret: Option<Secret>) -> anyhow::Result<String> {
    reset_vm_for(st, uuid, secret, None)
}

/// `person`: gets a user of their own in it.
fn reset_vm_for(st: &S, uuid: &str, secret: Option<Secret>, person: Option<crate::customize::Person>) -> anyhow::Result<String> {
    let name = st.hv.get(uuid)?.name;
    let g = {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        crate::customize::after_reset(&db, uuid, &name)?.or_else(|| person.is_some().then(|| Settings::default().named(&name)))
    };
    if g.is_some() && let Some(why) = st.helper.missing() {
        anyhow::bail!("its guest could not be set up again ({why}); nothing was changed");
    }
    let cloud = st.hv.uses_cloud_init(uuid)?;
    if cloud {
        // (cloud-init sets it up from nothing again: the user is made anew)
        let g = g.as_ref().ok_or_else(|| anyhow::anyhow!("{name} is a cloud image's VM, and VMpire has no settings to set up its guest again; nothing was changed"))?;
        crate::cloudinit::check(g, secret.is_some()).context("nothing was changed")?;
    }
    let mut said = st.hv.reset_to_template(uuid)?;
    {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        crate::pools::was_reset(&db, uuid)?;
    }
    if let Some(g) = g {
        let no_password = g.set_password && secret.is_none();
        st.hv.customize(uuid, &st.helper, &g, secret, person, true).with_context(|| format!("{name} was reset, but its guest was not set up again"))?;
        said += " Its guest was set up again.";
        if no_password {
            said += &if cloud {
                format!(" {} has no password now, as none was given: log in with an SSH key.", g.user)
            } else {
                format!(" {} has the template's password: none was given.", g.user)
            };
        }
    }
    Ok(said)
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
        let l = location(&st2, &user, &i.storage)?;
        let name = i.name.trim();
        let grow = i.grow()?;
        if i.guest.customize.is_none() {
            if t.cloud_init() {
                anyhow::bail!("{} is a cloud image: tick \"Set up the guest\" and give a user to log in as, with a password or an SSH key", t.name);
            }
            let uuid = st2.hv.create_from_template(&t, name, i.start.is_some(), &l.images_pool, grow)?;
            inherit_distro(&st2, &uuid, &t.name);
            return Ok(uuid);
        }
        let (mut g, secret) = i.guest.settings(&user)?;
        g.hostname.get_or_insert_with(|| crate::customize::hostname_for(name));
        let uuid = make_customized(&st2, &t, name, i.start.is_some(), &l.images_pool, grow, &g, secret)?;
        let db = st2.db.lock().unwrap_or_else(|p| p.into_inner());
        crate::customize::keep_for_vm(&db, &uuid, Some(&g))?;
        Ok(uuid)
    })
    .await;
    let act = Act::new(&st, &s, "vm", "Create", input.name.trim());
    match &r {
        Ok(uuid) => act.vm(uuid).ok(&format!("from the template {}{}", input.template, if input.guest.customize.is_some() { ", its guest set up" } else { "" })),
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
        let uuid = hv.create_vm(&spec, i.start.is_some(), &location(&st2, &user, &i.storage)?.images_pool)?;
        let distro = spec.iso.as_deref().and_then(crate::distro::from_name);
        if let Some(d) = distro.or(spec.os.slug().starts_with("windows").then_some("windows")) {
            let db = st2.db.lock().unwrap_or_else(|p| p.into_inner());
            let _ = crate::distro::set_vm(&db, &uuid, d, crate::distro::ORIGIN, crate::db::now());
        }
        Ok(uuid)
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
    // (the guest's own word on its distribution is kept, for its icon)
    if let Some(d) = g.os_id.as_deref().and_then(crate::distro::from_os_id) {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        if crate::distro::vm_entry(&db, &uuid) != Some((d.to_string(), crate::distro::GUEST.to_string())) {
            let _ = crate::distro::set_vm(&db, &uuid, d, crate::distro::GUEST, crate::db::now());
            // (others from its template may be known by it now)
            let _ = crate::distro::forget_guesses(&db);
        }
    }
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
            let r = crate::templates::insert(&db, &made.template, &user);
            if r.is_ok() {
                let _ = crate::distro::template_from_vm(&db, &name, &u, crate::db::now());
            }
            r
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

/// A download or an import under way.
struct Running {
    name: String,
    what: String,
    percent: u64,
    /// The user may cancel it.
    can_cancel: bool,
}

impl VmHw {
    fn place(&self, target: &str) -> Option<&str> {
        self.places.iter().find(|p| p.0 == target).map(|p| p.1.as_str())
    }
    /// All its disks are there: none can be moved to it.
    fn all_in(&self, location: &str) -> bool {
        self.d.disks.iter().filter(|k| !k.cdrom).all(|k| self.place(&k.target) == Some(location))
    }
}

impl Running {
    fn new(st: &S, user: &User, key: &str, name: &str, what: String, percent: u64) -> Running {
        let (can_cancel, cancelled) = st.hv.cancellable(key, &user.username, user.is_admin());
        let what = if cancelled { format!("cancelling ({what})") } else { what };
        Running { name: name.into(), what, percent, can_cancel }
    }
}

#[derive(Deserialize)]
struct CancelForm {
    name: String,
}

/// Cancels a job and notes who did. What went wrong, if it did.
fn cancel(st: &S, s: &Session, kind: &str, what: &str, key: &str, name: &str) -> Option<String> {
    let r = st.hv.cancel(key, &s.user.username, s.user.is_admin()).map(|_| String::new());
    Act::new(st, s, kind, what, name).end(&r);
    r.err().map(|e| format!("Cannot cancel {name}: {e:#}"))
}

async fn template_import_cancel(State(st): State<S>, Auth(s): Auth, Form(f): Form<CancelForm>) -> Response {
    if !may_import(&s.user) {
        return denied();
    }
    let error = cancel(&st, &s, "template", "Cancel import", &crate::moves::import_key(&f.name), &f.name);
    render(template_list(&st, s.user, None, error).await)
}

async fn iso_cancel(State(st): State<S>, Auth(s): Auth, Form(f): Form<CancelForm>) -> Response {
    if !s.user.is_admin() {
        return denied();
    }
    let error = cancel(&st, &s, "iso", "Cancel download", &format!("{ISO_DOWNLOAD}{}", f.name.to_lowercase()), &f.name);
    render(iso_list(&st, &s.user, error, None).await)
}

#[derive(Template)]
#[template(path = "template_list.html")]
struct TemplateList {
    user: User,
    items: Vec<crate::templates::TemplateInfo>,
    /// Where each is kept, and where it could go (administrators).
    places: Vec<String>,
    storages: Vec<(String, String)>,
    /// Why each cannot be deleted; empty: it can.
    in_use: Vec<String>,
    /// Images being imported.
    imports: Vec<Running>,
    may_import: bool,
    /// Each template's distribution icon (HTML).
    icons: Vec<String>,
    error: Option<String>,
    notice: Option<String>,
}

impl TemplateList {
    /// The template with this number is in that location already.
    fn is_in(&self, at: &usize, location: &str) -> bool {
        self.places.get(*at).is_some_and(|p| p == location)
    }
}

#[derive(Template)]
#[template(path = "templates.html")]
struct TemplatesPage {
    c: Chrome,
    list: TemplateList,
    /// For who may import images.
    import: Option<(ImportForm, CloudImages)>,
}

async fn template_list(st: &S, user: User, mut notice: Option<String>, mut error: Option<String>) -> TemplateList {
    // (how imports ended is told once, on whichever page asks first)
    let mut imports = Vec::new();
    let moves = if user.is_admin() { st.hv.job_keys("template:") } else { vec![] };
    for key in st.hv.job_keys("import:").into_iter().chain(moves) {
        let (kind, name) = key.split_once(':').unwrap_or_default();
        let moving = kind == "template";
        if let Some((what, n)) = st.hv.job(&key) {
            imports.push(Running::new(st, &user, &key, name, if moving { format!("being moved: {what}") } else { what }, n));
        } else if let Some(r) = st.hv.job_result(&key) {
            let (to, m) = match r {
                Ok(m) => (&mut notice, m),
                Err(e) if moving => (&mut error, format!("Moving failed: {e}")),
                Err(e) => (&mut error, format!("Importing the image as {name} failed: {e}")),
            };
            *to = Some(match to.take() {
                Some(t) => format!("{t} {m}"),
                None => m,
            });
        }
    }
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
    let items: Vec<crate::templates::TemplateInfo> = blocking(move || Ok(all.into_iter().map(|t| hv.template_info(t)).collect())).await.unwrap_or_default();
    let may_import = may_import(&user);
    let icons = {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        items
            .iter()
            .map(|i: &crate::templates::TemplateInfo| {
                let d = template_distro(&db, &i.t.name, Some(&i.t)).unwrap_or_else(|| "linux".into());
                distro_img(&d, "small")
            })
            .collect()
    };
    let in_use = {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        items
            .iter()
            .map(|i| {
                let pools = crate::pools::using_template(&db, i.t.id).unwrap_or_default();
                match (i.used_by.len(), pools.len()) {
                    (0, 0) => String::new(),
                    (0, _) => format!("To delete it, first delete the pool {}, which has no VMs now.", pools.join(" and the pool ")),
                    (n, 0) => format!("To delete it, first delete {}.", if n == 1 { "the VM that uses it".into() } else { format!("the {n} VMs that use it") }),
                    (_, _) => format!("To delete it, first delete the pool {}, and any other VMs that use it.", pools.join(" and the pool ")),
                }
            })
            .collect()
    };
    TemplateList { in_use, user, items, places, storages, imports, may_import, icons, error, notice }
}

#[derive(Deserialize)]
struct TemplatesQuery {
    made: Option<String>,
    /// A cloud image from the list, to fill the import form in with.
    image: Option<String>,
}

async fn templates_page(State(st): State<S>, Auth(s): Auth, Query(q): Query<TemplatesQuery>) -> Response {
    if !s.user.may_create() {
        return denied();
    }
    let notice = q.made.map(|n| format!("Made the template {n}."));
    let list = template_list(&st, s.user.clone(), notice, None).await;
    let import = if may_import(&s.user) { Some(import_parts(&st, &s.user, q.image).await) } else { None };
    render(TemplatesPage { c: chrome(&st, s, "templates").await, list, import })
}

// ---- templates from disk images ----

#[derive(Template)]
#[template(path = "import_form.html")]
struct ImportForm {
    error: Option<String>,
    i: ImportInput,
    /// Downloads by VMpire (administrators).
    may_download: bool,
    oses: Vec<(String, String)>,
    firmwares: Vec<(String, String)>,
    nets: Vec<(String, String)>,
    storages: Vec<(String, String)>,
    no_helper: Option<&'static str>,
    formats: &'static str,
}

/// The distributions' cloud images, on the Templates page.
#[derive(Template)]
#[template(path = "cloud_images.html")]
struct CloudImages {
    c: crate::catalog::Catalog,
    may_download: bool,
    checked: String,
    notice: Option<String>,
    error: Option<String>,
}

fn cloud_images(st: &S, user: &User, notice: Option<String>, error: Option<String>) -> CloudImages {
    let c = crate::catalog::load(&st.state_dir);
    let checked = match c.checked {
        Some(t) => format!("Last checked {}.", log::local(t, c"%B %e, %Y, %H:%M")),
        None => "As known when this version of VMpire was made; not checked since.".into(),
    };
    CloudImages { c, may_download: user.is_admin(), checked, notice, error }
}

/// Check for newer images: administrators, since VMpire asks the servers.
async fn cloud_images_check(State(st): State<S>, Auth(s): Auth) -> Response {
    if !s.user.is_admin() {
        return denied();
    }
    let act = Act::new(&st, &s, "template", "Check cloud images", "");
    let dir = st.state_dir.clone();
    let before = crate::catalog::load(&dir);
    let r = blocking(move || crate::catalog::refresh(&dir, crate::db::now())).await;
    let (notice, error) = match &r {
        Ok(c) => {
            let changed: Vec<String> = c
                .images
                .iter()
                .filter(|i| !before.images.iter().any(|b| b.url == i.url && b.build == i.build))
                .map(|i| if i.build.is_empty() { i.label() } else { format!("{} (build {})", i.label(), i.build) })
                .collect();
            // (one line each for the distributions that could not be read)
            let all = c.images.iter().filter(|i| i.cloud_init).count();
            let n = all - c.problems.len().min(all);
            let msg = if changed.is_empty() {
                format!("Checked {n} of {all} distributions: no newer images.")
            } else {
                format!("Checked {n} of {all} distributions. Newer: {}.", changed.join(", "))
            };
            act.end(&Ok::<_, String>(msg.clone()));
            (Some(msg), None)
        }
        Err(e) => {
            act.end(&Err::<String, _>(format!("{e:#}")));
            (None, Some(format!("{e:#}")))
        }
    };
    render(cloud_images(&st, &s.user, notice, error))
}

/// What the import form says; all text, as multipart forms send it.
#[derive(Clone, Default)]
struct ImportInput {
    name: String,
    os: String,
    firmware: String,
    vcpus: String,
    memory_gib: String,
    disk_gib: String,
    net: String,
    storage: String,
    cloud_init: bool,
    url: String,
    checksum: String,
}

impl ImportInput {
    fn set(&mut self, field: &str, v: String) {
        match field {
            "name" => self.name = v,
            "os" => self.os = v,
            "firmware" => self.firmware = v,
            "vcpus" => self.vcpus = v,
            "memory_gib" => self.memory_gib = v,
            "disk_gib" => self.disk_gib = v,
            "net" => self.net = v,
            "storage" => self.storage = v,
            "cloud_init" => self.cloud_init = true,
            "url" => self.url = v,
            "checksum" => self.checksum = v,
            _ => {}
        }
    }
}

async fn import_form(st: &S, user: &User, i: Option<ImportInput>, error: Option<String>) -> ImportForm {
    let hv = st.hv.clone();
    let mut nets = blocking(move || Ok(net_choices(&hv))).await.unwrap_or_default();
    nets.push(("none".into(), "No network".into()));
    let i = i.unwrap_or_else(|| ImportInput {
        os: "linux".into(),
        firmware: "uefi".into(),
        vcpus: "2".into(),
        memory_gib: "2".into(),
        disk_gib: "20".into(),
        net: nets.iter().find(|n| !n.0.starts_with("bridge:")).map(|n| n.0.clone()).unwrap_or_default(),
        cloud_init: true,
        ..Default::default()
    });
    ImportForm {
        error,
        i,
        may_download: user.is_admin(),
        oses: OsKind::ALL.iter().map(|o| (o.slug().into(), o.label().into())).collect(),
        firmwares: Firmware::ALL.iter().map(|f| (f.slug().into(), f.label().into())).collect(),
        nets,
        storages: location_choices(st, user),
        no_helper: st.helper.missing(),
        formats: crate::images::FORMAT_NAMES,
    }
}

fn may_import(u: &User) -> bool {
    u.may_create() && u.may_upload()
}

/// Importing was a page of its own once: old links go to its tab.
async fn template_import_page(Auth(_): Auth, Query(q): Query<TemplatesQuery>) -> Redirect {
    let image = q.image.map(|i| format!("?image={}", urlencode(&i))).unwrap_or_default();
    Redirect::to(&format!("/templates{image}#import-image"))
}

/// The import form, filled in with a cloud image if one is chosen, and the
/// list of them.
async fn import_parts(st: &S, user: &User, image: Option<String>) -> (ImportForm, CloudImages) {
    let mut form = import_form(st, user, None, None).await;
    let images = cloud_images(st, user, None, None);
    if let Some(key) = image
        && form.may_download
        && let Some(i) = images.c.images.iter().find(|i| i.id() == key)
    {
        let taken = {
            let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
            crate::templates::exists(&db, &i.template).unwrap_or(false)
        };
        form.i.name = if taken { String::new() } else { i.template.clone() };
        form.i.url = i.url.clone();
        form.i.checksum = i.sums.clone();
        form.i.cloud_init = i.cloud_init;
        form.i.os = "linux".into();
        if taken {
            form.error = Some(format!("There is already a template named {}: give this one another name.", i.template));
        }
    }
    (form, images)
}

/// What the Checksum field gives: a checksum, or the address of a checksum
/// file, to be read for the line that names the image.
enum SumSource {
    Given(crate::images::Checksum),
    File(String),
}

fn sum_source(s: &str) -> anyhow::Result<Option<SumSource>> {
    let s = s.trim();
    if s.starts_with("https://") || s.starts_with("http://") {
        if !s.starts_with("https://") {
            anyhow::bail!("give the checksum file's address with https://, so that it cannot be changed on the way");
        }
        crate::images::check_url(s)?;
        return Ok(Some(SumSource::File(s.to_string())));
    }
    Ok(crate::images::Checksum::parse(s)?.map(SumSource::Given))
}

/// The template the form asks for, checked, before anything is uploaded.
fn import_plan(st: &S, user: &User, i: &ImportInput, source: &str) -> anyhow::Result<crate::images::NewTemplate> {
    let name = i.name.trim().to_string();
    let os = OsKind::parse(&i.os).ok_or_else(|| anyhow::anyhow!("unknown operating system type"))?;
    let firmware = Firmware::parse(&i.firmware).ok_or_else(|| anyhow::anyhow!("unknown firmware"))?;
    let vcpus: u32 = i.vcpus.trim().parse().map_err(|_| anyhow::anyhow!("CPUs must be a whole number"))?;
    let gib: f64 = i.memory_gib.trim().parse().map_err(|_| anyhow::anyhow!("memory must be a number of GiB"))?;
    let disk_gib: u64 = i.disk_gib.trim().parse().map_err(|_| anyhow::anyhow!("the disk size must be a whole number of GiB"))?;
    if i.cloud_init && os != OsKind::Linux {
        anyhow::bail!("cloud-init is for Linux images here; untick it for other systems");
    }
    if let Some(why) = st.helper.missing() {
        anyhow::bail!("{why}");
    }
    let spec = VmSpec {
        name: name.clone(),
        os,
        firmware,
        vcpus,
        cpu: crate::cpu::CpuType::default(),
        memory_mib: (gib * 1024.0).round() as u64,
        disk_gib,
        net: parse_net(&st.hv, &i.net)?,
        iso: None,
        tpm: false,
        never_share: false,
        give_back: true,
    }
    .normalized();
    spec.check().map_err(|e| anyhow::anyhow!("{}", e.to_string().replace("VM names", "template names")))?;
    let taken = {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        crate::templates::exists(&db, &name)?
    };
    if taken {
        anyhow::bail!("there is already a template named {name}");
    }
    st.hv.not_busy(&crate::moves::import_key(&name))?;
    let templates_pool = location(st, user, &i.storage)?.templates_pool;
    Ok(crate::images::NewTemplate { name, spec, cloud_init: i.cloud_init, templates_pool, source: source.into() })
}

/// The last part of an address or file name, to say where an image came from.
fn image_source(s: &str) -> String {
    let s = s.split(['?', '#']).next().unwrap_or(s);
    let last = s.trim_end_matches('/').rsplit(['/', '\\']).next().unwrap_or(s);
    let last: String = last.chars().filter(|c| !c.is_control()).take(100).collect();
    if last.is_empty() { "a disk image".into() } else { last }
}

async fn template_import(State(st): State<S>, Auth(s): Auth, mut mp: Multipart) -> Response {
    if !may_import(&s.user) {
        return denied();
    }
    let mut i = ImportInput::default();
    let mut act = Act::new(&st, &s, "template", "Import image", "");
    let staged = crate::images::staged_name();
    let dir = st.isos_dir.clone();
    // Ok(true): uploaded (to `staged`); Ok(false): to be downloaded
    let r: anyhow::Result<(bool, crate::images::NewTemplate)> = async {
        let mut plan = None;
        while let Some(mut field) = mp.next_field().await? {
            let fname = field.name().unwrap_or_default().to_string();
            if fname != "file" {
                i.set(&fname, field.text().await?);
                continue;
            }
            let file = field.file_name().unwrap_or_default().to_string();
            if file.is_empty() {
                continue;
            }
            // (the file comes last: the rest is checked before it is sent on)
            let (st2, user, i2, source) = (st.clone(), s.user.clone(), i.clone(), image_source(&file));
            let p = blocking(move || import_plan(&st2, &user, &i2, &source)).await?;
            act.e.object = p.name.clone();
            let max = crate::images::free_space(&dir)?.saturating_sub(crate::images::SPARE);
            let path = dir.join(&staged);
            let mut f = tokio::fs::OpenOptions::new().write(true).create_new(true).mode(0o640).open(&path).await?;
            let res: anyhow::Result<()> = async {
                let mut total: u64 = 0;
                while let Some(chunk) = field.chunk().await? {
                    total += chunk.len() as u64;
                    if total > max {
                        anyhow::bail!("the image is larger than the {} there is room for", crate::hv::size_label(max));
                    }
                    f.write_all(&chunk).await?;
                }
                f.sync_all().await?;
                Ok(())
            }
            .await;
            if let Err(e) = res {
                let _ = tokio::fs::remove_file(&path).await;
                return Err(e.context("the upload did not finish"));
            }
            plan = Some((true, p));
        }
        if let Some(p) = plan {
            return Ok(p);
        }
        let url = i.url.trim().to_string();
        if url.is_empty() {
            anyhow::bail!("choose an image file{}", if s.user.is_admin() { ", or give its address" } else { "" });
        }
        if !s.user.is_admin() {
            anyhow::bail!("only administrators have VMpire download images");
        }
        crate::images::check_url(&url)?;
        sum_source(&i.checksum)?;
        let (st2, user, i2, source) = (st.clone(), s.user.clone(), i.clone(), image_source(&url));
        let p = blocking(move || import_plan(&st2, &user, &i2, &source)).await?;
        act.e.object = p.name.clone();
        Ok((false, p))
    }
    .await;
    let (uploaded, plan) = match r {
        Ok(x) => x,
        Err(e) => {
            act.end(&Err::<String, _>(format!("{e:#}")));
            return render(import_form(&st, &s.user, Some(i), Some(format!("{e:#}"))).await);
        }
    };
    let download = (!uploaded).then(|| (i.url.trim().to_string(), sum_source(&i.checksum).ok().flatten()));
    let (st2, user, name, staged2) = (st.clone(), s.user.clone(), plan.name.clone(), staged.clone());
    let what = if uploaded { "looking at the image" } else { "downloading" };
    let stop = crate::moves::Stop::new(&s.user.username, &format!("the import of {name}"));
    let started = st.hv.in_background_until(
        Some(stop.clone()),
        &crate::moves::import_key(&name),
        what,
        move |tell| {
            let r = (|| {
                let path = st2.isos_dir.join(&staged);
                if let Some((url, sum)) = &download {
                    let sum = match sum {
                        Some(SumSource::File(list)) => {
                            tell("reading the checksum file", 0);
                            let text = crate::catalog::fetch(list)?;
                            Some(crate::catalog::checksum_for(&text, &image_source(url)).context("cannot use the checksum file")?)
                        }
                        Some(SumSource::Given(c)) => Some(c.clone()),
                        None => None,
                    };
                    let max = crate::images::free_space(&st2.isos_dir)?.saturating_sub(crate::images::SPARE);
                    crate::images::download(url, &path, max, &stop, &|got, total| {
                        let of = total.map(|t| format!(" of {}", crate::hv::size_label(t))).unwrap_or_default();
                        tell(&format!("downloading: {}{of}", crate::hv::size_label(got)), total.map(|t| got * 100 / t.max(1)).unwrap_or(0));
                    })?;
                    if let Some(sum) = &sum {
                        tell("comparing the checksum", 100);
                        sum.check(&path, &stop)?;
                    }
                }
                let t = st2.hv.import_image(&st2.helper, &staged, &plan, &stop, tell)?;
                if let Err(e) = stop.keep() {
                    let _ = st2.hv.delete_template_images(&t);
                    return Err(e);
                }
                let recorded = {
                    let db = st2.db.lock().unwrap_or_else(|p| p.into_inner());
                    let r = crate::templates::insert(&db, &t, &user);
                    let distro = crate::distro::from_name(&plan.source).or(plan.spec.os.slug().starts_with("windows").then_some("windows"));
                    if let (Ok(()), Some(d)) = (&r, distro) {
                        let _ = crate::distro::set_template(&db, &t.name, d, crate::db::now());
                    }
                    r
                };
                if let Err(e) = recorded {
                    let _ = st2.hv.delete_template_images(&t);
                    return Err(e.context("cannot record the template"));
                }
                let how = if plan.cloud_init { ", its VMs set up by cloud-init" } else { "" };
                Ok(format!("Made the template {} from {}{how}.", t.name, plan.source))
            })();
            st2.hv.remove_staged(&st2.isos_dir, &staged);
            r
        },
        move |r| act.end(r),
    );
    if let Err(e) = started {
        st.hv.remove_staged(&st.isos_dir, &staged2);
        return render(import_form(&st, &s.user, Some(i), Some(format!("{e:#}"))).await);
    }
    hx_redirect("/templates")
}

async fn template_list_part(State(st): State<S>, Auth(s): Auth) -> Response {
    if !s.user.may_create() {
        return denied();
    }
    render(template_list(&st, s.user, None, None).await)
}

#[derive(Deserialize)]
struct TemplateMoveForm {
    name: String,
    storage: String,
}

/// Starts moving a template; VMs linked to it follow (relink.rs).
async fn template_move(State(st): State<S>, Auth(s): Auth, Form(f): Form<TemplateMoveForm>) -> Response {
    if !s.user.is_admin() {
        return denied();
    }
    let act = Act::new(&st, &s, "template", "Move template", &f.name);
    let refused = Act::new(&st, &s, "template", "Move template", &f.name);
    let (st2, user) = (st.clone(), s.user.clone());
    let r = blocking(move || {
        let to = location(&st2, &user, &f.storage)?;
        let t = crate::templates::get(&st2.db.lock().unwrap_or_else(|p| p.into_inner()), &f.name)?;
        st2.hv.move_template(&st2.helper, t, &to, st2.db.clone(), move |r| act.end(r))
    })
    .await;
    // (what was started is shown by its progress)
    let error = r.err().map(|e| format!("{e:#}"));
    if let Some(e) = &error {
        refused.end(&Err::<String, _>(e));
    }
    render(template_list(&st, s.user, None, error).await)
}

#[derive(Deserialize)]
struct TemplateNoteForm {
    name: String,
    note: String,
}

/// What to know about a template, by those who may delete it.
async fn template_note(State(st): State<S>, Auth(s): Auth, Form(f): Form<TemplateNoteForm>) -> Response {
    if !s.user.may_create() {
        return denied();
    }
    let act = Act::new(&st, &s, "template", "Change note", &f.name);
    let r = {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        crate::templates::get(&db, &f.name).and_then(|t| {
            if !t.deletable_by(&s.user) {
                anyhow::bail!("only administrators and the template's maker change its note");
            }
            crate::templates::set_note(&db, &t.name, &f.note)
        })
    };
    let r = r.map(|_| format!("Saved the note about {}.", f.name)).map_err(|e| format!("{e:#}"));
    act.end(&r);
    let (notice, error) = match r {
        Ok(m) => (Some(m), None),
        Err(e) => (None, Some(e)),
    };
    render(template_list(&st, s.user, notice, error).await)
}

#[derive(Deserialize)]
struct TemplateRenameForm {
    name: String,
    new: String,
}

/// By those who may delete it. VMs and pools made from it go on as before.
async fn template_rename(State(st): State<S>, Auth(s): Auth, Form(f): Form<TemplateRenameForm>) -> Response {
    if !s.user.may_create() {
        return denied();
    }
    let act = Act::new(&st, &s, "template", "Rename template", &f.name);
    let (st2, user, name, new) = (st.clone(), s.user.clone(), f.name.clone(), f.new.trim().to_string());
    let r = blocking(move || {
        use crate::moves::{import_key, pool_key, template_key};
        let lock = || st2.db.lock().unwrap_or_else(|p| p.into_inner());
        let (t, pools) = {
            let db = lock();
            let t = crate::templates::get(&db, &name)?;
            crate::relink::check_settled(&db, &t)?;
            let pools = crate::pools::using_template(&db, t.id)?;
            (t, pools)
        };
        if !t.deletable_by(&user) {
            anyhow::bail!("only administrators and the template's maker rename it");
        }
        let _busy = st2.hv.claim(&template_key(&t.name), "renaming")?;
        if st2.hv.job(&import_key(&new)).is_some() {
            anyhow::bail!("an image is being imported as {new}");
        }
        for p in pools {
            st2.hv.not_busy(&pool_key(&p)).with_context(|| format!("the pool {p} uses it"))?;
        }
        crate::templates::rename(&lock(), &t.name, &new)?;
        let left = st2.hv.rename_made_from(&t.name, &new).map_or_else(|e| format!(" Its VMs still show the old name: {e:#}."), |l| if l.is_empty() { String::new() } else { format!(" These VMs still show the old name: {}.", l.join(", ")) });
        Ok(format!("Renamed the template {} to {new}.{left}", t.name))
    })
    .await
    .map_err(|e| format!("Renaming {} failed: {e:#}", f.name));
    act.end(&r);
    let (notice, error) = match r {
        Ok(m) => (Some(m), None),
        Err(e) => (None, Some(e)),
    };
    render(template_list(&st, s.user, notice, error).await)
}

#[derive(Template)]
#[template(path = "about_cloud_init.html")]
struct AboutCloudInit {
    c: Chrome,
}

/// Any user may read it: guest settings of their VMs speak of it too.
async fn about_cloud_init(State(st): State<S>, Auth(s): Auth) -> Response {
    render(AboutCloudInit { c: chrome(&st, s, "templates").await })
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
        st2.hv.not_busy(&crate::moves::template_key(&t.name))?;
        crate::relink::check_settled(&st2.db.lock().unwrap_or_else(|p| p.into_inner()), &t)?;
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
        let _ = crate::distro::forget_template(&db, &t.name);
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
    /// Whose it is, in a pool whose VMs each belong to one person.
    place: crate::pools::Place,
    icon: String,
    /// The full name of whose it is, if they have given one.
    full_name: String,
}

impl PoolRow {
    /// What the list's filter looks in.
    fn find(&self) -> String {
        [&self.name, self.place.owner.as_ref().unwrap_or(&String::new()), &self.full_name, self.place.used_by.as_ref().unwrap_or(&String::new())].map(String::as_str).join("\n")
    }
}

struct PoolSummary {
    name: String,
    template: String,
    vms: usize,
    running: usize,
    assigned: Vec<access::Assignment>,
    /// How many of its VMs belong to someone, if each is for one person.
    given: Option<usize>,
    created: String,
}

#[derive(Template)]
#[template(path = "pool_list.html")]
struct PoolList {
    pools: Vec<PoolSummary>,
    templates: Vec<TemplateChoice>,
    storages: Vec<(String, String)>,
    /// For a new pool's guests.
    guest: GuestFields,
    no_helper: Option<&'static str>,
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
    /// Who can be given a VM of their own: everyone without one, and groups.
    people: Vec<String>,
    all_groups: Vec<String>,
    roles: [Role; 2],
    notice: Option<String>,
    error: Option<String>,
    /// Who has its VMs open, for before stopping them.
    others: Option<String>,
    /// What its VMs' guests are given.
    settings: Option<Settings>,
    guest: GuestFields,
    no_helper: Option<&'static str>,
    /// What is being done to its VMs, and percent done.
    job: Option<(String, u64)>,
    /// How its VMs use the host's memory, as set or as its first VM has it.
    give_back: bool,
    never_share: bool,
    /// The same for their CPUs and memory (GiB); empty if not known.
    vcpus: String,
    memory_gib: String,
    /// Its VMs have no CD drive, and VMs with one that run.
    no_cd: bool,
    cd_running: Vec<String>,
}

/// Takes the CD drives out of a shut-off VM if its pool has none. Returns
/// how many it had.
fn pool_cd(st: &S, pool_id: i64, uuid: &str) -> anyhow::Result<usize> {
    let none = {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        crate::pools::no_cd(&db, pool_id)?
    };
    if !none {
        return Ok(0);
    }
    let cds: Vec<String> = st.hv.details(uuid)?.disks.into_iter().filter(|d| d.cdrom).map(|d| d.target).collect();
    for target in &cds {
        st.hv.edit(uuid, Edit::RemoveCd { target: target.clone() })?;
    }
    Ok(cds.len())
}

/// Gives a pool VM the pool's memory settings, where it has some.
fn pool_memory(st: &S, pool_id: i64, uuid: &str) -> anyhow::Result<()> {
    let (give_back, never_share) = {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        crate::pools::memory(&db, pool_id)?
    };
    if let Some(on) = give_back {
        st.hv.edit(uuid, Edit::GiveBack(on))?;
    }
    if let Some(on) = never_share {
        st.hv.edit(uuid, Edit::NeverShare(on))?;
    }
    Ok(())
}

/// Gives a pool VM the pool's CPUs and memory, where it has some.
fn pool_hardware(st: &S, pool_id: i64, uuid: &str) -> anyhow::Result<()> {
    let (vcpus, memory) = {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        crate::pools::hardware(&db, pool_id)?
    };
    if vcpus.is_some() || memory.is_some() {
        let d = st.hv.details(uuid)?;
        st.hv.edit(uuid, Edit::CpuMemory { vcpus: vcpus.unwrap_or(d.config_vcpus), memory_mib: memory.unwrap_or(d.config_memory_mib) })?;
    }
    Ok(())
}

/// CPUs and memory from a form; empty: None, the template's.
fn cpu_memory(vcpus: &str, gib: &str) -> anyhow::Result<(Option<u32>, Option<u64>)> {
    let some = |v: &str| Some(v.trim().to_string()).filter(|v| !v.is_empty());
    let vcpus = some(vcpus).map(|v| v.parse::<u32>()).transpose().map_err(|_| anyhow::anyhow!("CPUs must be a whole number"))?;
    let gib = some(gib).map(|v| v.parse::<f64>()).transpose().map_err(|_| anyhow::anyhow!("memory must be a number of GiB"))?;
    let mib = gib.map(|g| (g * 1024.0).round() as u64);
    crate::edit::check_cpu_memory(vcpus.unwrap_or(1), mib.unwrap_or(1024))?;
    Ok((vcpus, mib))
}

fn pool_settings(st: &S, p: &crate::pools::Pool) -> Option<Settings> {
    let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
    crate::customize::of_pool(&db, p.id).unwrap_or_default()
}

#[derive(Template)]
#[template(path = "pool_bulk.html")]
struct PoolBulk {
    p: String,
    /// Whose password a reset asks for.
    ask_for: Option<String>,
    others: Option<String>,
    /// How many of its VMs belong to someone.
    given: usize,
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
    render(PoolBulk { given: given(&pool, pool_places(&st, &pool).iter()), ask_for: pool_settings(&st, &pool).filter(|g| g.set_password).map(|g| g.user), p: pool.name, others })
}

/// How many of the pool's VMs belong to someone.
fn given<'a>(p: &crate::pools::Pool, places: impl Iterator<Item = &'a crate::pools::Place>) -> usize {
    if p.assigned { places.filter(|x| x.owner.is_some()).count() } else { 0 }
}

impl PoolBody {
    fn given(&self) -> usize {
        given(&self.pool, self.rows.iter().map(|r| &r.place))
    }
    /// VMs that belong to somebody, and to nobody.
    fn taken(&self) -> Vec<&PoolRow> {
        self.rows.iter().filter(|r| r.vm.is_some() && r.place.owner.is_some()).collect()
    }
    fn free(&self) -> Vec<&PoolRow> {
        self.rows.iter().filter(|r| r.vm.is_some() && r.place.owner.is_none()).collect()
    }
    /// The roles to give on the pool as a whole.
    fn pool_roles(&self) -> Vec<Role> {
        self.roles.into_iter().filter(|r| r.manages() || !self.pool.assigned).collect()
    }
    fn bulk(&self) -> PoolBulk {
        PoolBulk { given: self.given(), ask_for: self.ask_for(), p: self.pool.name.clone(), others: self.others.clone() }
    }
    /// Whose password is asked for when VMs are made or reset.
    fn ask_for(&self) -> Option<String> {
        self.settings.as_ref().filter(|g| g.set_password).map(|g| g.user.clone())
    }
    fn list_rows(&self) -> PoolRows<'_> {
        PoolRows { p: &self.pool.name, assigned: self.pool.assigned, rows: &self.rows }
    }
}

/// The pool's VMs and their states, which follow what happens to them.
#[derive(Template)]
#[template(path = "pool_rows.html")]
struct PoolRows<'a> {
    p: &'a str,
    /// Each VM belongs to one person.
    assigned: bool,
    rows: &'a [PoolRow],
}

impl PoolRows<'_> {
    fn running(&self) -> usize {
        self.rows.iter().filter(|r| r.vm.as_ref().is_some_and(|v| v.state.is_active())).count()
    }
    /// What it shows now; it is drawn again when this changes.
    fn was(&self) -> String {
        let all: String = self.rows.iter().map(|r| format!("{} {} {} {} {:?} {:?}\n", r.full_name, r.uuid, r.name, r.vm.as_ref().map_or("", |v| v.state.slug()), r.place.owner, r.place.used_by)).collect();
        format!("{:x}", all.bytes().fold(0u64, |h, b| h.wrapping_mul(31).wrapping_add(u64::from(b))))
    }
}

async fn pool_rows(State(st): State<S>, Auth(s): Auth, Path(name): Path<String>, Query(q): Query<BulkQuery>) -> Response {
    if !s.user.is_admin() {
        return denied();
    }
    let pool = {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        crate::pools::get(&db, &name)
    };
    let Ok(pool) = pool else { return StatusCode::NO_CONTENT.into_response() };
    let st2 = st.clone();
    let p2 = pool.clone();
    let places = pool_places(&st, &pool);
    let Ok(rows) = blocking(move || Ok(rows_of(&st2, &p2, &places))).await else { return StatusCode::NO_CONTENT.into_response() };
    let t = PoolRows { p: &pool.name, assigned: pool.assigned, rows: &rows };
    if t.was() == q.was { StatusCode::NO_CONTENT.into_response() } else { render(t) }
}

#[derive(Template)]
#[template(path = "pool.html")]
struct PoolPage {
    c: Chrome,
    body: PoolBody,
}

/// Whose the pool's VMs are.
fn pool_places(st: &S, p: &crate::pools::Pool) -> Vec<crate::pools::Place> {
    let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
    crate::pools::places(&db, p.id).unwrap_or_default()
}

fn rows_of(st: &S, p: &crate::pools::Pool, places: &[crate::pools::Place]) -> Vec<PoolRow> {
    find_distros(st, p.vms.iter().map(|v| v.1.as_str()));
    let (distros, names) = {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        (crate::distro::vms(&db).unwrap_or_default(), crate::profiles::full_names(&db).unwrap_or_default())
    };
    p.vms
        .iter()
        .map(|(n, u)| {
            let vm = st.hv.get(u).ok();
            let icon = distros.get(&u.to_ascii_lowercase()).map(|d| distro_img(d, "small")).unwrap_or_default();
            let place = places.iter().find(|x| x.number == *n).cloned().unwrap_or_else(|| crate::pools::Place { number: *n, uuid: u.clone(), owner: None, used_by: None });
            let full_name = place.owner.as_ref().and_then(|o| names.get(o)).cloned().unwrap_or_default();
            PoolRow { icon, full_name, number: *n, name: vm.as_ref().map(|v| v.name.clone()).unwrap_or_else(|| p.vm_name(*n)), uuid: u.clone(), vm, place }
        })
        .collect()
}

async fn pool_list(st: &S, notice: Option<String>, error: Option<String>) -> PoolList {
    let (pools, templates, error) = {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        let t = crate::templates::list(&db).unwrap_or_default().into_iter().map(|t| TemplateChoice { cloud: t.cloud_init(), note: t.note().into(), label: String::new(), name: t.name }).collect();
        match crate::pools::list(&db) {
            Ok(p) => {
                let p: Vec<_> = p.into_iter().map(|p| { 
                    let mut a = crate::pools::access(&db, p.id).unwrap_or_default();
                    let given = p.assigned.then(|| given(&p, crate::pools::places(&db, p.id).unwrap_or_default().iter()));
                    a.retain(|a| !p.assigned || a.role.manages());
                    (p, (a, given))
                }).collect();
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
    let st2 = st.clone();
    let pools = blocking(move || {
        Ok(pools
            .into_iter()
            .map(|(p, (assigned, given))| {
                let rows = rows_of(&st2, &p, &[]);
                PoolSummary {
                    running: rows.iter().filter(|r| r.vm.as_ref().is_some_and(|v| v.state.is_active())).count(),
                    vms: rows.len(),
                    created: p.created(),
                    name: p.name,
                    template: p.template,
                    assigned,
                    given,
                }
            })
            .collect())
    })
    .await
    .unwrap_or_default();
    let guest = GuestFields { user: "root".into(), admin: true, pool: true, ..Default::default() };
    PoolList { guest, no_helper: st.helper.missing(), pools, templates, storages, error, notice }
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

/// Whether the addresses for new VMs with these numbers can be had.
fn pool_addresses_free(st: &S, p: &crate::pools::Pool, template_xml: &str, numbers: &[u32]) -> anyhow::Result<()> {
    if p.first_address.is_none() {
        return Ok(());
    }
    let s = st.hv.subnet(&crate::addresses::network_of(template_xml)?)?;
    for n in numbers {
        if let Some(a) = p.address(*n)? {
            s.check_new(a).with_context(|| format!("the fixed address of {}", p.vm_name(*n)))?;
        }
    }
    Ok(())
}

/// Makes VMs for the pool with the lowest free numbers until it has
/// `count`. Returns how many were made and the first failure.
fn grow_pool(st: &S, pool: &str, count: u32, start: bool, secret: Option<Secret>, tell: &dyn Fn(&str, u64)) -> (u32, Option<anyhow::Error>) {
    let r = (|| -> anyhow::Result<(crate::pools::Pool, crate::templates::Template, storage::Location, Option<Settings>)> {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        let p = crate::pools::get(&db, pool)?;
        let t = crate::templates::get(&db, &p.template)?;
        let l = storage::of_vm_pool(&db, p.id)?;
        let g = crate::customize::of_pool(&db, p.id)?;
        drop(db);
        st.hv.usable(&l)?;
        Ok((p, t, l, g))
    })();
    let (p, t, l, g) = match r {
        Ok(x) => x,
        Err(e) => return (0, Some(e)),
    };
    if count > crate::pools::MAX_VMS {
        return (0, Some(anyhow::anyhow!("a pool holds at most {} VMs", crate::pools::MAX_VMS)));
    }
    let want = (count as usize).saturating_sub(p.vms.len());
    if let Err(e) = pool_addresses_free(st, &p, &t.domain_xml, &p.free_numbers(want)) {
        return (0, Some(e));
    }
    let mut made = 0;
    for n in p.free_numbers(want) {
        let name = p.vm_name(n);
        tell(&format!("making {name}"), u64::from(made) * 100 / want as u64);
        let r = match &g {
            Some(g) => make_customized(st, &t, &name, false, &l.images_pool, None, &g.named(&name), secret.clone()),
            None if t.cloud_init() => Err(anyhow::anyhow!("{} is a cloud image: its VMs need settings for their guests (a user to log in as)", t.name)),
            None => st.hv.create_from_template(&t, &name, false, &l.images_pool, None).inspect(|uuid| inherit_distro(st, uuid, &t.name)),
        };
        // (made shut off: the pool's settings are there when it starts)
        let r = r.and_then(|uuid| {
            {
                let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
                crate::pools::add_vm(&db, p.id, n, &uuid)?;
            }
            pool_hardware(st, p.id, &uuid).with_context(|| format!("{name} was made, but its CPUs and memory were not changed"))?;
            pool_memory(st, p.id, &uuid).with_context(|| format!("{name} was made, but its memory settings were not changed"))?;
            pool_cd(st, p.id, &uuid).with_context(|| format!("{name} was made, but its CD drive could not be taken out"))?;
            if let Some(a) = p.address(n)? {
                st.hv.set_new_address(&uuid, a).with_context(|| format!("{name} was made, but without its fixed address"))?;
            }
            if start {
                st.hv.act(&uuid, Action::Start).with_context(|| format!("{name} was made but did not start"))?;
            }
            Ok(())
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
    /// (a number: the flattened fields only allow text here)
    count: String,
    #[serde(default)]
    storage: String,
    /// The first VM's number and (if not empty) fixed address.
    #[serde(default)]
    first: String,
    #[serde(default)]
    address: String,
    /// Empty: the template's.
    #[serde(default)]
    vcpus: String,
    #[serde(default)]
    memory_gib: String,
    /// Each VM belongs to one person.
    assigned: Option<String>,
    start: Option<String>,
    #[serde(flatten)]
    guest: GuestInput,
}

async fn pool_new(State(st): State<S>, Auth(s): Auth, Form(f): Form<PoolNewForm>) -> Response {
    if !s.user.is_admin() {
        return denied();
    }
    let act = Act::new(&st, &s, "pool", "Create pool", f.name.trim());
    let template = f.template.clone();
    let template2 = template.clone();
    let (st2, user, act2) = (st.clone(), s.user.clone(), act.clone());
    // (None: it goes on in the background)
    let r = blocking(move || {
        let name = f.name.trim().to_string();
        let count: u32 = f.count.trim().parse().map_err(|_| anyhow::anyhow!("the number of VMs must be a whole number"))?;
        if !(1..=crate::pools::MAX_VMS).contains(&count) {
            anyhow::bail!("a pool holds 1 to {} VMs", crate::pools::MAX_VMS);
        }
        let first = match f.first.trim() {
            "" => 1,
            n => n.parse().ok().filter(|n| *n <= crate::pools::MAX_FIRST).ok_or_else(|| anyhow::anyhow!("the first number must be a whole number up to {}", crate::pools::MAX_FIRST))?,
        };
        let address = Some(f.address.trim()).filter(|a| !a.is_empty()).map(crate::addresses::parse).transpose()?;
        let (vcpus, memory) = cpu_memory(&f.vcpus, &f.memory_gib)?;
        let customize = f.guest.customize.is_some();
        let (g, secret) = if customize { f.guest.settings(&user)? } else { Default::default() };
        {
            let l = location(&st2, &user, &f.storage)?;
            let db = st2.db.lock().unwrap_or_else(|p| p.into_inner());
            let t = crate::templates::get(&db, &f.template)?;
            if customize && t.os.starts_with("windows") {
                anyhow::bail!("only Linux guests can be set up; {} is made from a Windows VM", t.name);
            }
            if customize && let Some(why) = st2.helper.missing() {
                anyhow::bail!("{why}");
            }
            if t.cloud_init() {
                if !customize {
                    anyhow::bail!("{} is a cloud image: tick \"Set up the guests\" and give a user to log in as, with a password or an SSH key", t.name);
                }
                crate::cloudinit::check(&g, secret.is_some())?;
            }
            crate::pools::check_name(&name)?;
            let plan = crate::pools::Pool { id: 0, name: name.clone(), template: t.name.clone(), created_at: 0, first_number: first, first_address: address, assigned: f.assigned.is_some(), vms: vec![] };
            pool_addresses_free(&st2, &plan, &t.domain_xml, &plan.free_numbers(count as usize))?;
            crate::pools::create(&db, &name, t.id, user.id)?;
            crate::pools::set_first_number(&db, &name, first)?;
            crate::pools::set_first_address(&db, &name, address)?;
            crate::pools::set_assigned(&db, &name, f.assigned.is_some())?;
            storage::set_of_vm_pool(&db, &name, l.id)?;
            crate::pools::set_hardware(&db, crate::pools::get(&db, &name)?.id, vcpus, memory)?;
            if customize {
                let id = crate::pools::get(&db, &name)?.id;
                crate::customize::keep_for_pool(&db, id, Some(&Settings { hostname: None, ..g }))?;
            }
        }
        let start = f.start.is_some();
        if !customize {
            let (made, err) = grow_pool(&st2, &name, count, start, None, &|_, _| {});
            return Ok((name, Some((made, count, err))));
        }
        grow_in_background(&st2, &name, count, count, start, secret, move |r| act2.end(&r.as_ref().map(|m| format!("{m} From the template {template}, guests set up"))))?;
        Ok((name, None))
    })
    .await;
    match &r {
        Ok((_, None)) => {}
        Ok((_, Some((made, _, None)))) => act.ok(&format!("{} from the template {}", vms(*made as usize), template2)),
        Ok((_, Some((made, want, Some(e))))) => act.end(&Err::<String, _>(format!("made {made} of {want} VMs: {e:#}"))),
        Err(e) => act.end(&Err::<String, _>(format!("{e:#}"))),
    }
    match r {
        Ok((name, Some((made, want, Some(e))))) => render(pool_list(&st, None, Some(format!("Made the pool {name} with {made} of {want} VMs: {e:#}"))).await),
        Ok((name, _)) => hx_redirect(&format!("/pools/{}", urlencode(&name))),
        Err(e) => render(pool_list(&st, None, Some(format!("{e:#}"))).await),
    }
}

/// Grows a pool whose guests are set up, which takes some seconds a VM.
fn grow_in_background(st: &S, pool: &str, count: u32, more: u32, start: bool, secret: Option<Secret>, done: impl FnOnce(&Result<String, String>) + Send + 'static) -> anyhow::Result<()> {
    let (st2, name) = (st.clone(), pool.to_string());
    st.hv.in_background(
        &crate::moves::pool_key(pool),
        "making VMs",
        move |tell| match grow_pool(&st2, &name, count, start, secret, tell) {
            (made, None) => Ok(format!("Made {}.", vms(made as usize))),
            (made, Some(e)) => Err(e.context(format!("made {made} of {}", vms(more as usize)))),
        },
        done,
    )
}

/// Resets the pool's shut-off VMs.
fn reset_pool(st: &S, p: &crate::pools::Pool, secret: Option<Secret>, tell: &dyn Fn(&str, u64)) -> anyhow::Result<String> {
    let busy = not_off(st, &p.vms);
    let mut n = 0;
    let mut failed = Vec::new();
    for (i, (number, u)) in p.vms.iter().enumerate() {
        if st.hv.get(u).is_ok_and(|v| !v.state.is_active()) {
            tell(&format!("resetting {}", p.vm_name(*number)), (i * 100 / p.vms.len()) as u64);
            match reset_vm(st, u, secret.clone()) {
                Ok(_) => n += 1,
                Err(e) => failed.push(format!("{}: {e:#}", p.vm_name(*number))),
            }
        }
    }
    let skipped = if busy.is_empty() { String::new() } else { format!("; skipped {} (not shut off)", busy.join(", ")) };
    let said = format!("Reset {} to the template {}{skipped}.", vms(n), p.template);
    if !failed.is_empty() {
        anyhow::bail!("{said} Failed: {}", failed.join("; "));
    }
    Ok(said)
}

async fn pool_body(st: &S, user: &User, name: &str, mut notice: Option<String>, mut error: Option<String>) -> Result<PoolBody, Response> {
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
            let have: Vec<String> = crate::pools::places(&db, p.id).unwrap_or_default().into_iter().filter_map(|x| x.owner).collect();
            let people: Vec<String> = accounts::list_users(&db).unwrap_or_default().into_iter().filter(|u| !u.is_admin() && !have.contains(&u.username)).map(|u| u.username).collect();
            let all_groups: Vec<String> = crate::groups::list_groups(&db).unwrap_or_default().into_iter().map(|g| g.name).collect();
            (p, list, users, groups, people, all_groups)
        })
    };
    let (pool, list, users, groups, people, all_groups) = match r {
        Ok(x) => x,
        Err(e) => return Err((StatusCode::NOT_FOUND, format!("{e:#}")).into_response()),
    };
    let st2 = st.clone();
    let p2 = pool.clone();
    let places = pool_places(st, &pool);
    let rows = blocking(move || Ok(rows_of(&st2, &p2, &places))).await.unwrap_or_default();
    let others = pool_others(st, &pool, &user.username);
    let key = crate::moves::pool_key(&pool.name);
    match st.hv.job_result(&key) {
        Some(Ok(m)) if notice.is_none() => notice = Some(m),
        Some(Err(e)) if error.is_none() => error = Some(e),
        _ => {}
    }
    let settings = pool_settings(st, &pool);
    let set = {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        crate::pools::memory(&db, pool.id).unwrap_or_default()
    };
    let hardware = {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        crate::pools::hardware(&db, pool.id).unwrap_or_default()
    };
    let first = match pool.vms.first() {
        Some((_, u)) => {
            let (hv, u) = (st.hv.clone(), u.clone());
            blocking(move || hv.details(&u)).await.ok().map(|d| (d.give_back, d.never_share, d.config_vcpus, d.config_memory_mib))
        }
        None => None,
    };
    let no_cd = {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        crate::pools::no_cd(&db, pool.id).unwrap_or_default()
    };
    let cd_running = if no_cd {
        let (hv, vms) = (st.hv.clone(), pool.vms.clone());
        blocking(move || {
            Ok(vms.iter().filter_map(|(_, u)| hv.details(u).ok()).filter(|d| d.summary.state.is_active() && d.disks.iter().any(|k| k.cdrom)).map(|d| d.summary.name).collect())
        })
        .await
        .unwrap_or_default()
    } else {
        vec![]
    };
    let give_back = set.0.or(first.map(|f| f.0)).unwrap_or(true);
    let never_share = set.1.or(first.map(|f| f.1)).unwrap_or(false);
    let vcpus = hardware.0.or(first.map(|f| f.2)).map(|n| n.to_string()).unwrap_or_default();
    let memory_gib = hardware.1.or(first.map(|f| f.3)).map(|m| (m as f64 / 1024.0).to_string()).unwrap_or_default();
    let cloud = crate::templates::get(&st.db.lock().unwrap_or_else(|p| p.into_inner()), &pool.template).ok().map(|t| t.cloud_init());
    let guest = GuestFields { pool: true, ask: true, cloud, ..GuestFields::new(&settings.clone().unwrap_or_default(), user) };
    Ok(PoolBody { vcpus, memory_gib, no_cd, cd_running, give_back, never_share, settings, guest, no_helper: st.helper.missing(), job: st.hv.job(&key), others, pool, rows, list, users, groups, people, all_groups, roles: Role::ALL, notice, error })
}

async fn pool_page(State(st): State<S>, Auth(s): Auth, Path(name): Path<String>) -> Response {
    if !s.user.is_admin() {
        return denied();
    }
    match pool_body(&st, &s.user, &name, None, None).await {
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
        "guest" => "Change pool's guest settings",
        "memory" => "Change pool's memory settings",
        "cpu-mem" => "Change pool's CPUs, memory",
        "cd" => "Change pool's CD drives",
        "addresses" => "Change pool's fixed addresses",
        "one-each" => "Change who a pool is for",
        "assign" => "Assign pool VM",
        "take-back" => "Take pool VM back",
        "take-back-all" => "Take all pool VMs back",
        "grant" => "Give access to pool",
        "revoke" => "Take pool access away",
        "delete" => "Delete pool",
        _ => "Change pool",
    };
    let act = Act::new(&st, &s, "pool", what, &name);
    let (st2, act2, user) = (st.clone(), act.clone(), s.user.clone());
    let n2 = name.clone();
    let later = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let begun = later.clone();
    let r = blocking(move || -> anyhow::Result<(String, bool)> {
        let st = st2;
        let get = |k: &str| f.get(k).map(|v| v.trim().to_string()).unwrap_or_default();
        let p = {
            let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
            crate::pools::get(&db, &n2)?
        };
        let key = crate::moves::pool_key(&p.name);
        if !matches!(op.as_str(), "grant" | "revoke") {
            st.hv.not_busy(&key)?;
        }
        let settings = pool_settings(&st, &p);
        // (what tells how it ended, once it goes on in the background)
        let background = || begun.store(true, std::sync::atomic::Ordering::Relaxed);
        let msg = match op.as_str() {
            "start" => pool_act(&st, &p, Action::Start)?,
            "shutdown" => pool_act(&st, &p, Action::Shutdown)?,
            "force-off" => pool_act(&st, &p, Action::ForceOff)?,
            "reset" if settings.is_some() => {
                if let Some(why) = st.helper.missing() {
                    anyhow::bail!("the guests could not be set up again ({why}); nothing was changed");
                }
                let (st2, secret) = (st.clone(), password(&get("password"))?);
                st.hv.in_background(&key, "resetting VMs", move |tell| reset_pool(&st2, &p, secret, tell), move |r| act2.end(r))?;
                background();
                return Ok((String::new(), false));
            }
            "reset" => reset_pool(&st, &p, None, &|_, _| {})?,
            "cd" => {
                let on = get("no_cd") == "yes";
                {
                    let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
                    crate::pools::set_no_cd(&db, p.id, on)?;
                }
                if !on {
                    "VMs added from now on have the template's CD drive. VMs there are stay as they are; add one on a VM's page.".to_string()
                } else {
                    let (mut taken, mut running, mut failed) = (0, Vec::new(), Vec::new());
                    for (n, u) in &p.vms {
                        let Ok(vm) = st.hv.get(u) else { continue };
                        if vm.state.is_active() {
                            if st.hv.details(u).is_ok_and(|d| d.disks.iter().any(|k| k.cdrom)) {
                                running.push(vm.name);
                            }
                            continue;
                        }
                        match pool_cd(&st, p.id, u) {
                            Ok(k) => taken += usize::from(k > 0),
                            Err(e) => failed.push(format!("{}: {e:#}", p.vm_name(*n))),
                        }
                    }
                    if !failed.is_empty() {
                        anyhow::bail!("took the CD drive out of {}; not: {}", vms(taken), failed.join("; "));
                    }
                    let left = if running.is_empty() { String::new() } else { format!(" Running, so not changed: {}. Shut them down and save this again.", running.join(", ")) };
                    format!("Took the CD drive out of {}; VMs added from now on have none.{left}", vms(taken))
                }
            }
            "cpu-mem" => {
                let (Some(vcpus), Some(mib)) = cpu_memory(&get("vcpus"), &get("memory_gib"))? else { anyhow::bail!("give the number of CPUs and the memory") };
                {
                    let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
                    crate::pools::set_hardware(&db, p.id, Some(vcpus), Some(mib))?;
                }
                let (mut done, mut running, mut failed) = (0, 0, Vec::new());
                for (n, u) in &p.vms {
                    match pool_hardware(&st, p.id, u) {
                        Ok(()) => {
                            done += 1;
                            running += usize::from(st.hv.get(u).is_ok_and(|v| v.state.is_active()));
                        }
                        Err(e) => failed.push(format!("{}: {e:#}", p.vm_name(*n))),
                    }
                }
                if !failed.is_empty() {
                    anyhow::bail!("changed {}; not: {}", vms(done), failed.join("; "));
                }
                let size = |mib: u64| crate::hv::size_label(mib * 1024 * 1024);
                let cpus = if vcpus == 1 { "1 CPU".to_string() } else { format!("{vcpus} CPUs") };
                let all = if done > 1 { format!(" With all of them running, that is up to {} of memory.", size(mib * done as u64)) } else { String::new() };
                let later = if running > 0 { format!(" {} that run take it at their next full start (shut down, then start).", vms(running)) } else { String::new() };
                format!("Set {cpus} and {} of memory for {}, and for VMs added from now on.{all}{later}", size(mib), vms(done))
            }
            "memory" => {
                let (give_back, never_share) = (get("give_back") == "yes", get("never_share") == "yes");
                {
                    let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
                    crate::pools::set_memory(&db, p.id, give_back, never_share)?;
                }
                let (mut done, mut running, mut failed) = (0, 0, Vec::new());
                for (n, u) in &p.vms {
                    match pool_memory(&st, p.id, u) {
                        Ok(()) => {
                            done += 1;
                            running += usize::from(st.hv.get(u).is_ok_and(|v| v.state.is_active()));
                        }
                        Err(e) => failed.push(format!("{}: {e:#}", p.vm_name(*n))),
                    }
                }
                if !failed.is_empty() {
                    anyhow::bail!("changed {}; not: {}", vms(done), failed.join("; "));
                }
                let later = if running > 0 { format!(" {} that run take it at their next full start (shut down, then start).", vms(running)) } else { String::new() };
                format!("Changed {}, and VMs added from now on get it too.{later}", vms(done))
            }
            "guest" => {
                let i = GuestInput::from_map(&f);
                let (g, _) = i.settings(&user)?;
                let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
                let on = i.customize.is_some();
                crate::customize::keep_for_pool(&db, p.id, on.then_some(&Settings { hostname: None, ..g }))?;
                if on { "Saved. VMs get these settings when they are added or reset.".into() } else { "The pool's guests are not set up any more. VMs there are stay as they are until they are reset.".to_string() }
            }
            "addresses" => {
                let first = Some(get("address")).filter(|a| !a.is_empty()).map(|a| crate::addresses::parse(&a)).transpose()?;
                let p = crate::pools::Pool { first_address: first, ..p };
                let all = p.vms.iter().map(|(n, u)| Ok((u.clone(), p.address(*n)?))).collect::<anyhow::Result<Vec<_>>>()?;
                st.hv.set_addresses(&all)?;
                let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
                crate::pools::set_first_address(&db, &p.name, first)?;
                match first {
                    Some(a) => format!("{} has {a} and the others follow. Running guests take their addresses when they next ask, at the latest at their next start.", p.vm_name(p.first_number)),
                    None => "Its VMs get any free addresses from now on.".into(),
                }
            }
            "size" => {
                let count: u32 = get("count").parse().map_err(|_| anyhow::anyhow!("the number of VMs must be a whole number"))?;
                let have = p.vms.len() as u32;
                if count > have && settings.is_some() {
                    if count > crate::pools::MAX_VMS {
                        anyhow::bail!("a pool holds at most {} VMs", crate::pools::MAX_VMS);
                    }
                    grow_in_background(&st, &p.name, count, count - have, get("start") == "yes", password(&get("password"))?, move |r| act2.end(r))?;
                    background();
                    return Ok((String::new(), false));
                } else if count > have {
                    let (made, err) = grow_pool(&st, &p.name, count, get("start") == "yes", None, &|_, _| {});
                    if let Some(e) = err {
                        return Err(e.context(format!("made {made} of {}", vms((count - have) as usize))));
                    }
                    format!("Added {}; the pool has {count} now.", vms(made as usize))
                } else if count < have {
                    // the highest numbers go
                    let gone: Vec<_> = p.vms.iter().rev().take((have - count) as usize).cloned().collect();
                    let owned: Vec<String> = pool_places(&st, &p).into_iter().filter(|x| p.assigned && gone.iter().any(|g| g.0 == x.number)).filter_map(|x| x.owner.map(|o| format!("{} ({o})", p.vm_name(x.number)))).collect();
                    if !owned.is_empty() {
                        anyhow::bail!("take back {} first: shrinking deletes them", owned.join(", "));
                    }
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
            "one-each" => {
                let on = get("assigned") == "yes";
                let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
                crate::pools::set_assigned(&db, &p.name, on)?;
                if on {
                    "Each VM belongs to one person from now on: assign them below.".into()
                } else {
                    "Everyone with a role on the pool has it on all its VMs again. Whose each VM was is kept, in case you change this back.".to_string()
                }
            }
            "assign" => {
                let who = get("who");
                let (kind, target) = who.split_once(':').and_then(|(k, n)| access::Kind::parse(k).map(|k| (k, n.to_string()))).ok_or_else(|| anyhow::anyhow!("choose a user or group"))?;
                let number = Some(get("number")).filter(|n| !n.is_empty()).map(|n| n.parse()).transpose().map_err(|_| anyhow::anyhow!("choose a VM"))?;
                let missing: Vec<String> = p.vms.iter().filter(|(_, u)| st.hv.get(u).is_err()).map(|v| v.1.clone()).collect();
                let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
                let got = crate::pools::assign(&db, &p, kind, &target, number, &missing)?;
                format!("{}.", got.iter().map(|(who, n)| format!("{who} has {}", p.vm_name(*n))).collect::<Vec<_>>().join(", "))
            }
            "take-back" => {
                let number: u32 = get("number").parse().map_err(|_| anyhow::anyhow!("choose a VM"))?;
                let vm = p.vm_name(number);
                let reset = get("reset") == "yes";
                let u = p.vms.iter().find(|v| v.0 == number).map(|v| v.1.clone()).ok_or_else(|| anyhow::anyhow!("there is no {vm}"))?;
                let secret = if reset { password(&get("password"))? } else { None };
                if reset && st.hv.get(&u)?.state.is_active() {
                    anyhow::bail!("shut down {vm} first: only a shut-off VM can be reset");
                }
                if reset && settings.is_some() && let Some(why) = st.helper.missing() {
                    anyhow::bail!("its guest could not be set up again ({why}); nothing was changed");
                }
                let take = {
                    let (st, p) = (st.clone(), p.clone());
                    move || {
                        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
                        crate::pools::take_back(&db, &p, number)
                    }
                };
                if !reset {
                    format!("{vm} is no longer {}'s. Their files are still in it: reset it before someone else gets it.", take()?)
                } else {
                    // (first, so that they cannot start it meanwhile)
                    let (st2, vm2) = (st.clone(), vm.clone());
                    st.hv.in_background(
                        &key,
                        &format!("resetting {vm}"),
                        move |_| {
                            let who = take()?;
                            let said = reset_vm(&st2, &u, secret).with_context(|| format!("{vm2} is no longer {who}'s, but was not reset"))?;
                            Ok(format!("{vm2} is no longer {who}'s. {said}"))
                        },
                        move |r| act2.end(r),
                    )?;
                    background();
                    return Ok((String::new(), false));
                }
            }
            "take-back-all" => {
                let reset = get("reset") == "yes";
                let secret = if reset { password(&get("password"))? } else { None };
                // (also those that somebody had before, and are not reset yet)
                let had: Vec<(u32, String)> = pool_places(&st, &p).into_iter().filter(|x| x.owner.is_some() || x.used_by.is_some()).map(|x| (x.number, x.uuid)).collect();
                if reset {
                    let busy = not_off(&st, &had);
                    if !busy.is_empty() {
                        anyhow::bail!("shut down {} first: only shut-off VMs can be reset; nothing was changed", busy.join(", "));
                    }
                    if settings.is_some() && let Some(why) = st.helper.missing() {
                        anyhow::bail!("the guests could not be set up again ({why}); nothing was changed");
                    }
                }
                let take = {
                    let (st, p) = (st.clone(), p.clone());
                    move || {
                        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
                        match crate::pools::take_back_all(&db, &p)? {
                            0 if !reset => Err(anyhow::anyhow!("none of its VMs belongs to anyone")),
                            n => Ok(format!("Took back {}.", vms(n))),
                        }
                    }
                };
                if !reset {
                    format!("{} Their files are still there. A new list with a password for each person resets the VMs it gives out; the others must be reset before someone gets them.", take()?)
                } else {
                    // (first, so that nobody can start one meanwhile)
                    let (st2, p2) = (st.clone(), crate::pools::Pool { vms: had, ..p.clone() });
                    st.hv.in_background(
                        &key,
                        "resetting VMs",
                        move |tell| {
                            let said = take()?;
                            let more = reset_pool(&st2, &p2, secret, tell).with_context(|| said.clone())?;
                            Ok(format!("{said} {more}"))
                        },
                        move |r| act2.end(r),
                    )?;
                    background();
                    return Ok((String::new(), false));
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
                    if p.assigned && !role.manages() {
                        anyhow::bail!("each VM of this pool belongs to one person: assign them a VM instead");
                    }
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
    if !later.load(std::sync::atomic::Ordering::Relaxed) {
        act.end(&r.as_ref().map(|(m, gone)| if *gone { "with its VMs and their disks".to_string() } else { m.clone() }));
    }
    let (notice, error) = match r {
        Ok((pool, true)) => return hx_redirect(&format!("/pools?deleted={}", urlencode(&pool))),
        Ok((m, false)) => (Some(m).filter(|m| !m.is_empty()), None),
        Err(e) => (None, Some(format!("{e:#}"))),
    };
    match pool_body(&st, &s.user, &name, notice, error).await {
        Ok(b) => render(b),
        Err(r) => r,
    }
}

// ---- people from a list ----

use crate::roster::{self, Passwords, Web, Wish};

#[derive(Template)]
#[template(path = "pool_people.html")]
struct PeoplePage {
    c: Chrome,
    pool: String,
    body: PeopleBody,
}

struct Preview {
    plan: roster::Plan,
    ignored: Vec<String>,
    /// To go ahead with; none if it has errors.
    token: Option<String>,
}

struct PeopleDone {
    /// Names and new passwords for VMpire's pages.
    webs: Vec<(String, String)>,
}

#[derive(Template)]
#[template(path = "people_body.html")]
struct PeopleBody {
    pool: String,
    guest_user: Option<String>,
    host_on: bool,
    wish: Wish,
    preview: Option<Preview>,
    done: Option<PeopleDone>,
    notice: Option<String>,
    error: Option<String>,
}

impl PeopleBody {
    fn vm_name(&self, n: &u32) -> String {
        crate::pools::vm_name(&self.pool, *n)
    }
    fn vms(&self, n: usize) -> String {
        vms(n)
    }
}

const FIRST_WISH: Wish = Wish { passwords: Passwords::New, web: Web::Nothing, start: false };

fn first_wish(st: &S) -> Wish {
    Wish { web: if st.host.on { Web::Host } else { Web::Nothing }, ..FIRST_WISH }
}

/// The pool, if a list can be used for it.
fn people_pool(st: &S, name: &str) -> anyhow::Result<crate::pools::Pool> {
    let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
    let p = crate::pools::get(&db, name)?;
    if !p.assigned {
        anyhow::bail!("tick \"Each VM belongs to one person\" on the pool's page first");
    }
    Ok(p)
}

/// Whom the passwords of a list are for in the VMs: the user of the pool's
/// guest settings, or root. None: they cannot be set (cloud-init has no
/// root, so there the pool has to name someone).
fn pool_guest_user(st: &S, p: &crate::pools::Pool) -> Option<String> {
    let linux = {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        crate::templates::get(&db, &p.template).is_ok_and(|t| !t.os.starts_with("windows"))
    };
    let named = pool_settings(st, p).map(|g| g.user).filter(|u| !u.is_empty());
    if pool_cloud(st, p) {
        return named.filter(|u| u != "root");
    }
    linux.then(|| named.unwrap_or_else(|| "root".into()))
}

fn pool_cloud(st: &S, p: &crate::pools::Pool) -> bool {
    p.vms.iter().find_map(|(_, u)| st.hv.uses_cloud_init(u).ok()).unwrap_or(false)
}

/// What a list would do as things are now.
fn people_plan(st: &S, p: &crate::pools::Pool, list: &roster::List, wish: Wish) -> anyhow::Result<roster::Plan> {
    let mut f = roster::Facts { guest_user: pool_guest_user(st, p), cloud: pool_cloud(st, p), ..Default::default() };
    for (n, u) in &p.vms {
        match st.hv.get(u) {
            Ok(v) if v.state.is_active() => drop(f.running.insert(*n)),
            Ok(_) => {}
            Err(_) => drop(f.missing.insert(*n)),
        }
    }
    {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        f.places = crate::pools::places(&db, p.id)?;
        f.accounts = accounts::list_users(&db)?.into_iter().map(|u| (u.username.to_lowercase(), roster::Account { admin: u.is_admin(), name: u.username })).collect();
    }
    if wish.web == Web::Host {
        // (a directory may be slow, or far away: not for longer than this)
        let begun = std::time::Instant::now();
        for r in &list.rows {
            if begun.elapsed() > std::time::Duration::from_secs(20) {
                break;
            }
            if accounts::valid_username(&r.username) && crate::host::uid(&r.username).is_none() {
                f.strangers.insert(r.username.to_lowercase());
            }
        }
    }
    let mut plan = roster::plan(p, list, &f, wish.passwords);
    if plan.resets() > 0 && let Some(why) = st.helper.missing() {
        plan.problems.push(format!("the starting passwords cannot be put in: {why}"));
    }
    Ok(plan)
}

fn people_body(st: &S, name: &str, wish: Wish) -> PeopleBody {
    let (guest_user, error) = match people_pool(st, name) {
        Ok(p) => (pool_guest_user(st, &p), None),
        Err(e) => (None, Some(format!("{e:#}"))),
    };
    PeopleBody { host_on: st.host.on, pool: name.into(), guest_user, wish, preview: None, done: None, notice: None, error }
}

async fn pool_people_page(State(st): State<S>, Auth(s): Auth, Path(name): Path<String>) -> Response {
    if !s.user.is_admin() {
        return denied();
    }
    let exists = {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        crate::pools::get(&db, &name)
    };
    let name = match exists {
        Ok(p) => p.name,
        Err(e) => return (StatusCode::NOT_FOUND, format!("{e:#}")).into_response(),
    };
    let body = people_body(&st, &name, first_wish(&st));
    render(PeoplePage { c: chrome(&st, s, "pools").await, pool: name, body })
}

/// Reads a list and shows what it would do. Changes nothing.
async fn pool_people(State(st): State<S>, Auth(s): Auth, Path(name): Path<String>, mut mp: Multipart) -> Response {
    if !s.user.is_admin() {
        return denied();
    }
    let mut wish = first_wish(&st);
    let read: anyhow::Result<Vec<u8>> = async {
        let mut bytes = Vec::new();
        while let Some(mut field) = mp.next_field().await? {
            match field.name().unwrap_or_default().to_string().as_str() {
                "file" => {
                    while let Some(chunk) = field.chunk().await? {
                        bytes.extend_from_slice(&chunk);
                        if bytes.len() > roster::MAX_FILE {
                            anyhow::bail!("the file can be at most 1 MiB");
                        }
                    }
                }
                "passwords" => wish.passwords = Passwords::parse(&field.text().await?).ok_or_else(|| anyhow::anyhow!("choose whose starting passwords to put in"))?,
                "web" => wish.web = Web::parse(&field.text().await?).filter(|w| *w != Web::Host || st.host.on).ok_or_else(|| anyhow::anyhow!("choose how new accounts log in"))?,
                "start" => wish.start = field.text().await? == "yes",
                _ => {}
            }
        }
        Ok(bytes)
    }
    .await;
    let (st2, n2, user) = (st.clone(), name.clone(), s.user.id);
    let r = blocking(move || {
        let p = people_pool(&st2, &n2)?;
        let list = roster::parse(&read?)?;
        let plan = people_plan(&st2, &p, &list, wish)?;
        let ignored = list.ignored.clone();
        let token = plan.ok().then(|| st2.lists.put(user, &p.name, list, wish, plan.clone()));
        Ok(Preview { plan, ignored, token })
    })
    .await;
    let mut b = people_body(&st, &name, wish);
    match r {
        Ok(p) => b.preview = Some(p),
        Err(e) => b.error = Some(format!("{e:#}")),
    }
    render(b)
}

/// Puts the starting passwords in, VM by VM, and starts the VMs.
fn people_vms(st: &S, p: &crate::pools::Pool, work: Vec<(u32, Option<roster::Row>)>, start: bool, tell: &dyn Fn(&str, u64)) -> anyhow::Result<String> {
    let (mut set, mut failed) = (0, Vec::new());
    let all = work.len();
    for (i, (n, row)) in work.into_iter().enumerate() {
        let vm = p.vm_name(n);
        tell(&format!("setting up {vm}"), (i * 100 / all) as u64);
        let r = (|| {
            let u = p.vms.iter().find(|v| v.0 == n).map(|v| v.1.clone()).ok_or_else(|| anyhow::anyhow!("it is gone"))?;
            if let Some(r) = row {
                let person = r.person().transpose()?;
                reset_vm_for(st, &u, r.password, person)?;
                set += 1;
            }
            if start && !st.hv.get(&u)?.state.is_active() {
                st.hv.act(&u, Action::Start).context("it did not start")?;
            }
            anyhow::Ok(())
        })();
        if let Err(e) = r {
            failed.push(format!("{vm}: {e:#}"));
        }
    }
    let said = format!("Put starting passwords into {}.", vms(set));
    if !failed.is_empty() {
        anyhow::bail!("{said} Failed: {}", failed.join("; "));
    }
    Ok(if set == 0 { format!("Started {}.", vms(all)) } else { said })
}

async fn pool_people_apply(State(st): State<S>, Auth(s): Auth, Path(name): Path<String>, Form(f): Form<std::collections::HashMap<String, String>>) -> Response {
    if !s.user.is_admin() {
        return denied();
    }
    let token = f.get("token").cloned().unwrap_or_default();
    let Some(held) = st.lists.take(s.user.id, &name, &token) else {
        let mut b = people_body(&st, &name, first_wish(&st));
        b.error = Some("That list is no longer here: choose the file again. Nothing was changed.".into());
        return render(b);
    };
    let act = Act::new(&st, &s, "pool", "Give pool VMs to people from a list", &name);
    let (st2, n2, act0, act2, user) = (st.clone(), name.clone(), act.clone(), act.clone(), s.user.id);
    let wish = held.wish;
    // (Err: things have changed, and this is what would be done now)
    let r = blocking(move || -> anyhow::Result<Result<(String, Vec<(String, String)>), Preview>> {
        let st = st2;
        let key = crate::moves::pool_key(&n2);
        st.hv.not_busy(&key)?;
        let p = people_pool(&st, &n2)?;
        let plan = people_plan(&st, &p, &held.list, wish)?;
        if plan != held.plan {
            let ignored = held.list.ignored.clone();
            let token = plan.ok().then(|| st.lists.put(user, &p.name, held.list, wish, plan.clone()));
            return Ok(Err(Preview { plan, ignored, token }));
        }
        // (hashing takes a while: before the database is locked)
        let webs: Vec<(String, String)> = if wish.web == Web::Random {
            let without = {
                let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
                let ids = accounts::without_password(&db)?;
                accounts::list_users(&db)?.into_iter().filter(|u| ids.contains(&u.id)).map(|u| u.username).collect::<Vec<_>>()
            };
            plan.lines.iter().filter(|l| l.new || without.contains(&l.username)).map(|l| (l.username.clone(), accounts::random_password())).collect()
        } else {
            vec![]
        };
        let hashes = webs.iter().map(|(n, p)| Ok((n.clone(), accounts::hash_password(p)?))).collect::<anyhow::Result<std::collections::HashMap<_, _>>>()?;
        {
            let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
            roster::apply(&db, &p, &plan, &hashes, wish.web == Web::Host)?;
            // (the resets below, and later ones, set this user's password)
            let g = crate::customize::of_pool(&db, p.id)?.unwrap_or_default();
            if plan.lines.iter().any(|l| l.for_root) && !g.set_password {
                let user = if g.user.is_empty() { "root".into() } else { g.user.clone() };
                crate::customize::keep_for_pool(&db, p.id, Some(&Settings { set_password: true, user, ..g }))?;
            }
        }
        let work: Vec<(u32, Option<roster::Row>)> = plan
            .lines
            .iter()
            .zip(held.list.rows)
            .filter(|(l, _)| l.password || (wish.start && !l.had))
            .filter_map(|(l, r)| Some((l.number?, l.password.then_some(r))))
            .collect();
        let mut said = format!("New accounts: {}. VMs given out: {}.", plan.accounts(), plan.given());
        act.ok(&said);
        if !work.is_empty() {
            let st2 = st.clone();
            let later = Act { e: log::Entry { what: "Set up pool VMs from a list".into(), ..act2.e.clone() }, ..act2 };
            let more = if plan.resets() > 0 { " The starting passwords are being put into the VMs now; the pool's page shows how far that is." } else { " The VMs are being started." };
            st.hv.in_background(&key, "setting up VMs", move |tell| people_vms(&st2, &p, work, wish.start, tell), move |r| later.end(r)).context("the accounts were made and the VMs given out, but the VMs were not set up")?;
            said += more;
        }
        Ok(Ok((said, webs)))
    })
    .await;
    let mut b = people_body(&st, &name, wish);
    match r {
        Ok(Ok((said, webs))) => (b.notice, b.done) = (Some(said), Some(PeopleDone { webs })),
        Ok(Err(p)) => {
            b.error = Some("Something has changed since you looked, so nothing was done yet. This is what would be done now.".into());
            b.preview = Some(p);
        }
        Err(e) => {
            act0.end(&Err::<String, _>(format!("{e:#}")));
            b.error = Some(format!("{e:#}"));
        }
    }
    render(b)
}

// ---- ISO images ----

#[derive(Template)]
#[template(path = "iso_list.html")]
struct IsoList {
    /// Only administrators delete ISO images.
    admin: bool,
    isos: Vec<IsoFile>,
    /// Downloads under way.
    downloads: Vec<Running>,
    error: Option<String>,
    notice: Option<String>,
}

#[derive(Template)]
#[template(path = "isos.html")]
struct IsosPage {
    c: Chrome,
    dir: String,
    admin: bool,
    list: IsoList,
    images: IsoImages,
}

/// Where to get installer ISOs, on the ISO images page.
#[derive(Template)]
#[template(path = "iso_images.html")]
struct IsoImages {
    c: crate::catalog::Catalog<crate::isocatalog::Iso>,
    admin: bool,
    /// The ISO images there are already.
    have: std::collections::HashSet<String>,
    checked: String,
    notice: Option<String>,
    error: Option<String>,
}

fn checked_label(t: Option<i64>) -> String {
    match t {
        Some(t) => format!("Last checked {}.", log::local(t, c"%B %e, %Y, %H:%M")),
        None => "As known when this version of VMpire was made; not checked since.".into(),
    }
}

async fn iso_images(st: &S, admin: bool, notice: Option<String>, error: Option<String>) -> IsoImages {
    let c = crate::isocatalog::load(&st.state_dir);
    let hv = st.hv.clone();
    let have = blocking(move || hv.isos()).await.unwrap_or_default().into_iter().map(|i| i.name).collect();
    IsoImages { checked: checked_label(c.checked), c, admin, have, notice, error }
}

const ISO_DOWNLOAD: &str = "isodl:";

async fn iso_list(st: &S, user: &User, mut error: Option<String>, mut notice: Option<String>) -> IsoList {
    let admin = user.is_admin();
    // (how downloads ended is told once, on whichever page asks first)
    let mut downloads = Vec::new();
    for key in st.hv.job_keys(ISO_DOWNLOAD) {
        if let Some((what, n)) = st.hv.job(&key) {
            // (what it does starts with the name, as it is written)
            let (name, what) = what.split_once(": ").map(|(a, b)| (a.to_string(), b.to_string())).unwrap_or_default();
            downloads.push(Running::new(st, user, &key, &name, what, n));
        } else if let Some(r) = st.hv.job_result(&key) {
            let (to, m) = match r {
                Ok(m) => (&mut notice, m),
                Err(e) => (&mut error, e),
            };
            *to = Some(match to.take() {
                Some(t) => format!("{t} {m}"),
                None => m,
            });
        }
    }
    let hv = st.hv.clone();
    match blocking(move || hv.isos()).await {
        Ok(isos) => IsoList { admin, isos, downloads, error, notice },
        Err(e) => IsoList { admin, isos: vec![], downloads, error: Some(error.unwrap_or_else(|| format!("{e:#}"))), notice },
    }
}

async fn isos_page(State(st): State<S>, Auth(s): Auth) -> Response {
    if !s.user.may_upload() {
        return denied();
    }
    let admin = s.user.is_admin();
    let list = iso_list(&st, &s.user, None, None).await;
    let images = iso_images(&st, admin, None, None).await;
    render(IsosPage { c: chrome(&st, s, "isos").await, dir: st.isos_dir.display().to_string(), admin, list, images })
}

async fn iso_list_part(State(st): State<S>, Auth(s): Auth) -> Response {
    if !s.user.may_upload() {
        return denied();
    }
    render(iso_list(&st, &s.user, None, None).await)
}

/// Check for newer ISOs: administrators, since VMpire asks the servers.
async fn iso_images_check(State(st): State<S>, Auth(s): Auth) -> Response {
    if !s.user.is_admin() {
        return denied();
    }
    let act = Act::new(&st, &s, "iso", "Check installer ISOs", "");
    let dir = st.state_dir.clone();
    let before = crate::isocatalog::load(&dir);
    let r = blocking(move || crate::isocatalog::refresh(&dir, crate::db::now())).await;
    let (notice, error) = match &r {
        Ok(c) => {
            let mut changed: Vec<String> = c
                .images
                .iter()
                .filter(|i| !before.images.iter().any(|b| b.url == i.url && b.build == i.build))
                .map(|i| if i.build.is_empty() { i.release.clone() } else { format!("{} {} ({})", i.release, i.edition, i.build) })
                .collect();
            changed.dedup();
            let msg = if changed.is_empty() { "No newer ISOs.".to_string() } else { format!("Newer: {}.", changed.join(", ")) };
            act.end(&Ok::<_, String>(msg.clone()));
            (Some(msg), None)
        }
        Err(e) => {
            act.end(&Err::<String, _>(format!("{e:#}")));
            (None, Some(format!("{e:#}")))
        }
    };
    render(iso_images(&st, true, notice, error).await)
}

#[derive(Deserialize)]
struct IsoDownloadForm {
    /// An ISO of the list.
    id: Option<String>,
    /// Or an address, with a checksum or checksum file's address.
    url: Option<String>,
    checksum: Option<String>,
}

/// Has VMpire download an ISO image (administrators).
async fn iso_download(State(st): State<S>, Auth(s): Auth, Form(f): Form<IsoDownloadForm>) -> Response {
    if !s.user.is_admin() {
        return denied();
    }
    let mut act = Act::new(&st, &s, "iso", "Download ISO", "");
    let r: anyhow::Result<(String, String, Option<SumSource>)> = (|| {
        let (url, name, sums) = match f.id.as_deref().filter(|i| !i.is_empty()) {
            Some(id) => {
                let i = crate::isocatalog::by_id(&st.state_dir, id)?;
                let sums = (!i.sums.is_empty()).then(|| SumSource::File(i.sums.clone()));
                (i.url.clone(), i.name().to_string(), sums)
            }
            None => {
                let url = f.url.as_deref().unwrap_or_default().trim().to_string();
                crate::images::check_url(&url)?;
                let sums = sum_source(f.checksum.as_deref().unwrap_or_default())?;
                let name = image_source(&url);
                (url, name, sums)
            }
        };
        act.e.object = name.clone();
        if !valid_iso_name(&name) {
            anyhow::bail!("{name}: ISO file names must end in .iso and use only letters, digits and . _ - +");
        }
        if st.isos_dir.join(&name).exists() {
            anyhow::bail!("there is already an ISO named {name}");
        }
        Ok((url, name, sums))
    })();
    let (url, name, sums) = match r {
        Ok(x) => x,
        Err(e) => {
            act.end(&Err::<String, _>(format!("{e:#}")));
            return render(iso_list(&st, &s.user, Some(format!("{e:#}")), None).await);
        }
    };
    let staged = crate::images::staged_name();
    let (st2, staged2, name2) = (st.clone(), staged.clone(), name.clone());
    let stop = crate::moves::Stop::new(&s.user.username, &format!("the download of {name}"));
    let started = st.hv.in_background_until(
        Some(stop.clone()),
        &format!("{ISO_DOWNLOAD}{}", name.to_lowercase()),
        &format!("{name}: starting"),
        move |tell| {
            let r = (|| {
                let path = st2.isos_dir.join(&staged2);
                let sum = match &sums {
                    Some(SumSource::File(list)) => {
                        tell(&format!("{name2}: reading the checksum file"), 0);
                        let text = crate::catalog::fetch(list)?;
                        Some(crate::catalog::checksum_for(&text, &image_source(&url)).context("cannot use the checksum file")?)
                    }
                    Some(SumSource::Given(c)) => Some(c.clone()),
                    None => None,
                };
                let max = crate::images::free_space(&st2.isos_dir)?.saturating_sub(crate::images::SPARE);
                crate::images::download(&url, &path, max, &stop, &|got, total| {
                    let of = total.map(|t| format!(" of {}", crate::hv::size_label(t))).unwrap_or_default();
                    tell(&format!("{name2}: downloading {}{of}", crate::hv::size_label(got)), total.map(|t| got * 100 / t.max(1)).unwrap_or(0));
                })?;
                if let Some(sum) = &sum {
                    tell(&format!("{name2}: comparing the checksum"), 100);
                    sum.check(&path, &stop)?;
                }
                let mut head = vec![0u8; 0x8006];
                let n = std::io::Read::read(&mut std::fs::File::open(&path)?, &mut head)?;
                if n < head.len() || &head[0x8001..0x8006] != b"CD001" {
                    anyhow::bail!("the download is not an ISO image");
                }
                let dest = st2.isos_dir.join(&name2);
                if dest.exists() {
                    anyhow::bail!("there is already an ISO named {name2}");
                }
                stop.keep()?;
                std::fs::rename(&path, &dest)?;
                let _ = st2.hv.refresh_isos();
                let size = std::fs::metadata(&dest).map(|m| m.len()).unwrap_or(0);
                let checked = if sum.is_some() { ", its checksum compared" } else { "" };
                Ok(format!("Downloaded {name2} ({}{checked}).", crate::hv::size_label(size)))
            })();
            st2.hv.remove_staged(&st2.isos_dir, &staged2);
            r.map_err(|e| e.context(format!("downloading {name2} failed")))
        },
        move |r| act.end(r),
    );
    match started {
        Ok(()) => render(iso_list(&st, &s.user, None, None).await),
        Err(e) => {
            st.hv.remove_staged(&st.isos_dir, &staged);
            render(iso_list(&st, &s.user, Some(format!("{e:#}")), None).await)
        }
    }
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
        Ok(msg) => render(iso_list(&st, &s.user, None, Some(msg)).await),
        Err(e) => render(iso_list(&st, &s.user, Some(format!("{e:#}")), None).await),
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
        Ok(()) => render(iso_list(&st, &s.user, None, Some(format!("Deleted {}.", f.name))).await),
        Err(e) => render(iso_list(&st, &s.user, Some(format!("{e:#}")), None).await),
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
    /// Full names by user name, for those with one.
    names: HashMap<String, String>,
    me_id: i64,
    levels: [Level; 2],
    /// When each user's picture was set, for those with one.
    pictures: std::collections::HashMap<i64, i64>,
    /// Who cannot log in, having no password yet.
    without: Vec<i64>,
    /// Accounts can log in with the host's passwords.
    host_on: bool,
    error: Option<String>,
    notice: Option<String>,
}

#[derive(Template)]
#[template(path = "users.html")]
struct UsersPage {
    c: Chrome,
    list: UserList,
    levels: [Level; 2],
    host_on: bool,
}

impl UserList {
    fn picture_of(&self, id: &i64) -> Option<String> {
        self.pictures.get(id).map(|t| format!("/users/{id}/picture?v={t}"))
    }
    fn groups_of(&self, id: &i64) -> Vec<String> {
        self.groups.iter().find(|g| g.0 == *id).map(|g| g.1.clone()).unwrap_or_default()
    }
    fn full_name(&self, username: &str) -> &str {
        self.names.get(username).map_or("", String::as_str)
    }
    /// What the list's filter looks in.
    fn find(&self, u: &User) -> String {
        let mut all = vec![u.username.clone(), self.full_name(&u.username).into()];
        all.extend(self.groups_of(&u.id));
        all.extend(self.vms_of(&u.id).into_iter().map(|v| v.1));
        all.join("\n")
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
    let pictures = crate::profiles::pictures(&db).unwrap_or_default();
    let without = accounts::without_password(&db).unwrap_or_default();
    let names = crate::profiles::full_names(&db).unwrap_or_default();
    UserList { names, host_on: st.host.on, without, vms, groups, users, me_id, levels: Level::ALL, pictures, error, notice }
}

async fn users_page(State(st): State<S>, Auth(s): Auth) -> Response {
    if !s.user.is_admin() {
        return denied();
    }
    let list = user_list(&st, s.user.id, None, None).await;
    render(UsersPage { host_on: st.host.on, c: chrome(&st, s, "users").await, list, levels: Level::ALL })
}

/// What to add if the host has no such user.
fn stranger(name: &str) -> String {
    if crate::host::uid(name).is_some() { String::new() } else { format!(" But the host knows no user {name} now: names must be as whoami shows them there.") }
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
        "host-login" => "Change how a user logs in",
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
                if get("host") != "yes" {
                    accounts::add_user(&db, &name, &password, level, can_create)?;
                    return Ok(format!("Added {} {name}.", level.label().to_lowercase()));
                }
                if !st2.host.on {
                    anyhow::bail!("host logins are turned off");
                }
                accounts::add_host_user(&db, &name, level, can_create)?;
                drop(db);
                Ok(format!("Added {} {name}, who logs in with the host's password.{}", level.label().to_lowercase(), stranger(&name)))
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
                st2.guard.forget(&name);
                Ok(format!("Set a new password for {name}; their sessions have ended."))
            }
            "host-login" => {
                if me {
                    anyhow::bail!("you cannot change how you log in yourself");
                }
                let on = get("on") == "yes";
                if on && !st2.host.on {
                    anyhow::bail!("host logins are turned off");
                }
                accounts::set_host_login(&db, &name, on)?;
                st2.guard.forget(&name);
                drop(db);
                Ok(if on { format!("{name} logs in with the host's password from now on.{}", stranger(&name)) } else { format!("{name} no longer logs in with the host's password. Set a VMpire password for them below.") })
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
    /// They log in with the host's password, which is not changed here.
    host: bool,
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
    profile: ProfilePanel,
    notes: NotesPanel,
}

async fn account_page(State(st): State<S>, Auth(s): Auth) -> Response {
    let (level, since) = (s.user.level.label(), s.user.created());
    let pw = PasswordForm { username: s.user.username.clone(), host: s.user.host, error: None, notice: None };
    let profile = profile_panel(&st, &s.user, &s.user, None, None);
    let notes = user_notes_panel(&st, &s.user, &s.user, None, None, None);
    render(AccountPage { c: chrome(&st, s, "account").await, level, since, pw, profile, notes })
}

// ---- distribution icons ----

/// A distribution's icon: the administrator's own logo from the logos
/// folder, or VMpire's badge. (For anyone logged in: they are the same
/// for everyone. The page policy, set for every response, keeps any
/// script in an SVG from running, should one be opened on its own.)
async fn distro_icon(Auth(_s): Auth, State(st): State<S>, Path(key): Path<String>) -> Response {
    let key = key.trim_end_matches(".svg");
    if !crate::distro::known(key) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let (bytes, kind) = match crate::distro::own_logo(&st.logos_dir, key).and_then(|(p, k)| std::fs::read(p).ok().map(|b| (b, k))) {
        Some((b, k)) if b.len() <= 1 << 20 => (b, k),
        _ => (crate::distro::badge(key).unwrap_or_default().into_bytes(), "image/svg+xml"),
    };
    (
        [
            (header::CONTENT_TYPE, kind.to_string()),
            (header::CACHE_CONTROL, "private, max-age=3600".to_string()),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
        ],
        bytes,
    )
        .into_response()
}

/// The icon of a distribution, as HTML (for templates).
pub(crate) fn distro_img(key: &str, class: &str) -> String {
    if !crate::distro::known(key) {
        return String::new();
    }
    let name = crate::distro::name(key);
    format!("<img class=\"distro {class}\" src=\"/distro/{key}\" alt=\"{name}\" title=\"{name}\">")
}

// ---- profiles and notes ----

/// A user's profile, as they or an administrator see it.
#[derive(Template)]
#[template(path = "profile_panel.html")]
struct ProfilePanel {
    uid: i64,
    username: String,
    initial: String,
    /// The viewer's own profile.
    own: bool,
    p: crate::profiles::Profile,
    error: Option<String>,
    notice: Option<String>,
}

fn profile_panel(st: &S, viewer: &User, of: &User, notice: Option<String>, error: Option<String>) -> ProfilePanel {
    let p = {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        crate::profiles::get(&db, of.id).unwrap_or_default()
    };
    ProfilePanel {
        uid: of.id,
        username: of.username.clone(),
        initial: of.username.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default(),
        own: viewer.id == of.id,
        p,
        error,
        notice,
    }
}

/// Notes kept by two sides: a user and the administrators, or a VM's
/// managers (and read by those who use it).
#[derive(Template)]
#[template(path = "notes_panel.html")]
struct NotesPanel {
    id: &'static str,
    title: &'static str,
    hint: String,
    action: String,
    can_edit: bool,
    notes: crate::profiles::Notes,
    last: String,
    /// What was typed but not saved, because the notes changed meanwhile.
    mine: Option<String>,
    error: Option<String>,
    notice: Option<String>,
}

fn last_change(n: &crate::profiles::Notes) -> String {
    if n.at == 0 { "Not saved yet.".into() } else { format!("Last changed by {} on {}.", n.by, n.when()) }
}

fn user_notes_panel(st: &S, viewer: &User, of: &User, mine: Option<String>, notice: Option<String>, error: Option<String>) -> NotesPanel {
    let notes = {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        crate::profiles::notes(&db, &crate::profiles::Of::User(of.id)).unwrap_or_default()
    };
    let hint = if viewer.id == of.id {
        "Notes between you and VMpire's administrators: both can read and change them. Add to them rather than rewrite what the other wrote.".to_string()
    } else {
        format!("Notes between {} and the administrators: both can read and change them.", of.username)
    };
    NotesPanel { id: "notes", title: "Notes", hint, action: format!("/users/{}/notes", of.id), can_edit: true, last: last_change(&notes), notes, mine, error, notice }
}

/// The user a profile request is about, if the viewer may see and change
/// it: their own, or anyone's for administrators.
fn profile_user(st: &S, viewer: &User, id: i64) -> Option<User> {
    if viewer.id != id && !viewer.is_admin() {
        return None;
    }
    let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
    accounts::get_user_by_id(&db, id).ok()
}

#[derive(Template)]
#[template(path = "user_page.html")]
struct UserPage {
    c: Chrome,
    username: String,
    profile: ProfilePanel,
    notes: NotesPanel,
}

async fn user_page(State(st): State<S>, Auth(s): Auth, Path(id): Path<i64>) -> Response {
    if s.user.id == id {
        return Redirect::to("/account").into_response();
    }
    let Some(of) = profile_user(&st, &s.user, id) else { return denied() };
    let profile = profile_panel(&st, &s.user, &of, None, None);
    let notes = user_notes_panel(&st, &s.user, &of, None, None, None);
    render(UserPage { c: chrome(&st, s, "users").await, username: of.username.clone(), profile, notes })
}

#[derive(Deserialize)]
struct ProfileInput {
    full_name: String,
    email: String,
    about: String,
}

async fn user_profile_save(State(st): State<S>, Auth(s): Auth, Path(id): Path<i64>, Form(f): Form<ProfileInput>) -> Response {
    let Some(of) = profile_user(&st, &s.user, id) else { return denied() };
    let act = Act::new(&st, &s, "account", "Change profile", &of.username);
    let r = {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        crate::profiles::set_details(&db, of.id, &f.full_name, &f.email, &f.about)
    };
    let r = r.map(|()| "Saved the profile.".to_string()).map_err(|e| format!("{e:#}"));
    act.end(&r);
    match r {
        Ok(m) => render(profile_panel(&st, &s.user, &of, Some(m), None)),
        Err(e) => render(profile_panel(&st, &s.user, &of, None, Some(e))),
    }
}

async fn user_picture_upload(State(st): State<S>, Auth(s): Auth, Path(id): Path<i64>, mut mp: Multipart) -> Response {
    let Some(of) = profile_user(&st, &s.user, id) else { return denied() };
    let act = Act::new(&st, &s, "account", "Change picture", &of.username);
    let r: anyhow::Result<String> = async {
        while let Some(mut field) = mp.next_field().await? {
            if field.name() != Some("picture") {
                continue;
            }
            let mut bytes = Vec::new();
            while let Some(chunk) = field.chunk().await? {
                bytes.extend_from_slice(&chunk);
                if bytes.len() > crate::profiles::MAX_PICTURE {
                    anyhow::bail!("the picture can be at most 2 MiB");
                }
            }
            let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
            crate::profiles::set_picture(&db, of.id, &bytes, crate::db::now())?;
            return Ok("Saved the picture.".to_string());
        }
        anyhow::bail!("choose a picture")
    }
    .await;
    let r = r.map_err(|e| format!("{e:#}"));
    act.end(&r);
    match r {
        Ok(m) => render(profile_panel(&st, &s.user, &of, Some(m), None)),
        Err(e) => render(profile_panel(&st, &s.user, &of, None, Some(e))),
    }
}

async fn user_picture_remove(State(st): State<S>, Auth(s): Auth, Path(id): Path<i64>) -> Response {
    let Some(of) = profile_user(&st, &s.user, id) else { return denied() };
    let act = Act::new(&st, &s, "account", "Remove picture", &of.username);
    let r = {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        crate::profiles::remove_picture(&db, of.id)
    };
    let r = r.map(|()| "Removed the picture.".to_string()).map_err(|e| format!("{e:#}"));
    act.end(&r);
    match r {
        Ok(m) => render(profile_panel(&st, &s.user, &of, Some(m), None)),
        Err(e) => render(profile_panel(&st, &s.user, &of, None, Some(e))),
    }
}

/// A user's picture, for them and administrators.
async fn user_picture(State(st): State<S>, Auth(s): Auth, Path(id): Path<i64>) -> Response {
    if s.user.id != id && !s.user.is_admin() {
        return denied();
    }
    let pic = {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        crate::profiles::picture(&db, id)
    };
    match pic {
        Ok(Some((bytes, kind))) => (
            [
                (header::CONTENT_TYPE, kind),
                (header::CACHE_CONTROL, "private, max-age=31536000".to_string()),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
            ],
            bytes,
        )
            .into_response(),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

#[derive(Deserialize)]
struct NotesInput {
    notes: String,
    rev: i64,
}

async fn user_notes_save(State(st): State<S>, Auth(s): Auth, Path(id): Path<i64>, Form(f): Form<NotesInput>) -> Response {
    let Some(of) = profile_user(&st, &s.user, id) else { return denied() };
    let act = Act::new(&st, &s, "account", "Change notes", &of.username);
    let r = {
        let mut db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        crate::profiles::save_notes(&mut db, &crate::profiles::Of::User(of.id), &f.notes, f.rev, &s.user.username, crate::db::now())
    };
    let r = r.map(|_| "Saved the notes.".to_string()).map_err(|e| format!("{e:#}"));
    act.end(&r);
    match r {
        Ok(m) => render(user_notes_panel(&st, &s.user, &of, None, Some(m), None)),
        Err(e) => render(user_notes_panel(&st, &s.user, &of, Some(f.notes), None, Some(e))),
    }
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
    let host = s.user.host;
    if f.new != f.again {
        return render(PasswordForm { username, host, error: Some("The new passwords do not match.".into()), notice: None });
    }
    let token = jar.get(COOKIE).map(|c| c.value().to_string()).unwrap_or_default();
    let st2 = st.clone();
    let r = blocking(move || {
        let db = st2.db.lock().unwrap_or_else(|p| p.into_inner());
        if f.new.len() < 8 {
            anyhow::bail!("passwords need at least 8 characters");
        }
        let a = st2.guard.begin(&s.user.username, &s.address).map_err(|no| anyhow::anyhow!("{}", no.message().trim_end_matches('.')))?;
        accounts::change_own_password(&db, s.user.id, &f.current, &f.new, &token)?;
        st2.guard.succeeded(&a);
        Ok(())
    })
    .await;
    act.end(&r.as_ref().map(|_| String::new()));
    match r {
        Ok(()) => render(PasswordForm { username, host, error: None, notice: Some("Your password is changed.".into()) }),
        Err(e) => {
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            render(PasswordForm { username, host, error: Some(format!("{e:#}.")), notice: None })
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
    fn vm_list_by_pool() {
        let row = |name: &str, uuid: &str, state| Row {
            icon: String::new(),
            vm: VmSummary { name: name.into(), uuid: uuid.into(), state, vcpus: 1, memory_mib: 512, autostart: false },
            buttons: vec![],
            role: None,
        };
        let db = crate::db::open_memory().unwrap();
        db.pragma_update(None, "foreign_keys", false).unwrap(); // (nobody made these)
        db.execute_batch(
            "INSERT INTO templates (id, name, os, disks, domain_xml, source_vm, created_by, created_at) VALUES (1, 't', 'linux', '', '', 'x', 1, 1);
             INSERT INTO pools (id, name, template_id, created_by, created_at) VALUES (1, 'Lab', 1, 1, 1), (2, 'web', 1, 1, 1);
             INSERT INTO pool_vms (pool_id, number, vm_uuid) VALUES (1, 100, 'a100'), (1, 99, 'a99'), (2, 1, 'b1'), (2, 2, 'b2');",
        )
        .unwrap();
        let pools = crate::pools::list(&db).unwrap();
        // (of the pool web only one VM is seen)
        let rows = vec![row("alone", "c1", VmState::Running), row("Lab-100", "A100", VmState::Crashed), row("Lab-99", "a99", VmState::Running), row("web-02", "b2", VmState::ShutOff), row("mail", "c2", VmState::Running)];
        let p = parts(rows, &pools);
        let seen: Vec<_> = p.iter().map(|p| (p.pool.as_deref(), p.rows.iter().map(|r| r.vm.name.as_str()).collect::<Vec<_>>())).collect();
        assert_eq!(seen, [(None, vec!["alone"]), (Some("Lab"), vec!["Lab-99", "Lab-100"]), (None, vec!["mail"]), (None, vec!["web-02"])]);
        assert_eq!(p[1].states(), [(VmState::Crashed, 1), (VmState::Running, 1)]);
        let html = VmTable { parts: p, error: None, admin: false }.render().unwrap();
        assert!(html.contains("pool, 2 VMs") && html.contains("1 crashed") && !html.contains("/pools/"));
    }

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
            guard: Default::default(), lists: Default::default(), host: crate::host::HostLogins { on: false, socket: "/nonexistent".into() },
            log_days: 90,
            post: None,
            helper: crate::helper::Helper { socket: PathBuf::new() },
            exports: Default::default(),
            state_dir: PathBuf::new(),
            logos_dir: PathBuf::new(),
        });
        let user = User { id: 1, username: "bob".into(), level: Level::User, can_create: false, created_at: 0, host: false };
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
