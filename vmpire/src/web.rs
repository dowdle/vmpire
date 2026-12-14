//! The web interface: axum routes, askama pages, htmx partials.

use crate::accounts::{self, Session};
use crate::edit::Edit;
use crate::hv::{Action, Hypervisor, IsoFile, VmDetails, VmSummary};
use crate::spec::{Firmware, Net, OsKind, VmSpec};
use askama::Template;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{DefaultBodyLimit, Form, FromRequestParts, Multipart, Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header, request::Parts};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Router, middleware};
use axum_extra::extract::cookie::{Cookie, CookieJar, SameSite};
use rusqlite::Connection;
use serde::Deserialize;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::io::AsyncWriteExt;

const COOKIE: &str = "vmpire_session";

pub struct AppState {
    pub db: Mutex<Connection>,
    pub hv: Arc<Hypervisor>,
    /// Where uploaded ISO files go (the vmpire-iso pool's directory).
    pub isos_dir: PathBuf,
    /// The system's noVNC (its core/ and vendor/ are served).
    pub novnc_dir: PathBuf,
}

type S = Arc<AppState>;

pub fn router(state: S) -> Router {
    Router::new()
        .route("/", get(|| async { Redirect::to("/vms") }))
        .route("/login", get(login_page).post(login))
        .route("/logout", post(logout))
        .route("/vms", get(vms_page))
        .route("/vms/table", get(vms_table))
        .route("/vms/new", get(new_vm_page).post(new_vm))
        .route("/vms/{uuid}", get(vm_page))
        .route("/vms/{uuid}/status", get(vm_status))
        .route("/vms/{uuid}/hw", get(vm_hw))
        .route("/vms/{uuid}/hw/{op}", post(vm_edit))
        .route("/vms/{uuid}/delete", post(vm_delete))
        .route("/vms/{uuid}/{action}", post(vm_action))
        .route("/vms/{uuid}/console", get(console_page))
        .route("/vms/{uuid}/console/ws", get(console_ws))
        .route("/novnc/{*path}", get(novnc_file))
        .route("/isos", get(isos_page))
        .route("/isos/upload", post(iso_upload).layer(DefaultBodyLimit::disable()))
        .route("/isos/delete", post(iso_delete))
        .route("/assets/htmx.min.js", get(|| asset("text/javascript", include_str!("../assets/htmx.min.js"))))
        .route("/favicon.ico", get(|| asset("image/svg+xml", include_str!("../assets/favicon.svg"))))
        .route("/assets/console.js", get(|| asset("text/javascript", include_str!("../assets/console.js"))))
        .route("/assets/app.js", get(|| asset("text/javascript", include_str!("../assets/app.js"))))
        .route("/assets/style.css", get(|| asset("text/css", include_str!("../assets/style.css"))))
        .layer(middleware::map_response(security_headers))
        .with_state(state)
}

async fn asset(kind: &'static str, body: &'static str) -> Response {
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
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> anyhow::Result<T> + Send + 'static) -> anyhow::Result<T> {
    tokio::task::spawn_blocking(f).await.map_err(|e| anyhow::anyhow!("{e}"))?
}

fn render(t: impl Template) -> Response {
    match t.render() {
        Ok(s) => Html(s).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("template error: {e}")).into_response(),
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
            Ok(Some(s)) => s,
            Ok(None) => return Err(to_login()),
            Err(e) => return Err((StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response()),
        };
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

async fn login(State(st): State<S>, jar: CookieJar, Form(f): Form<LoginForm>) -> Response {
    let r = blocking({
        let st = st.clone();
        move || {
            let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
            accounts::login(&db, f.username.trim(), &f.password)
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
            (jar.add(c), Redirect::to("/vms")).into_response()
        }
        Ok(None) => {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            render(LoginPage { error: Some("Wrong user name or password.".into()) })
        }
        Err(e) => render(LoginPage { error: Some(format!("Cannot log in: {e}")) }),
    }
}

async fn logout(State(st): State<S>, _a: Auth, jar: CookieJar) -> Response {
    if let Some(c) = jar.get(COOKIE) {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        let _ = accounts::logout(&db, c.value());
    }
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
}

async fn chrome(st: &S, s: Session, nav: &'static str) -> Chrome {
    let hv = st.hv.clone();
    let host = blocking(move || hv.host_name()).await.unwrap_or_else(|_| "this host".into());
    Chrome { username: s.user.username, csrf: s.csrf, host, nav }
}

fn hx_redirect(to: &str) -> Response {
    ([("hx-redirect", to.to_string())], "").into_response()
}

// ---- VM list ----

struct Button {
    slug: &'static str,
    label: &'static str,
    confirm: Option<&'static str>,
    danger: bool,
}

fn buttons(vm: &VmSummary) -> Vec<Button> {
    Action::ALL
        .iter()
        .filter(|a| vm.can(a))
        .map(|a| Button { slug: a.slug(), label: a.label(), confirm: a.confirm(), danger: *a == Action::ForceOff })
        .collect()
}

struct Row {
    vm: VmSummary,
    buttons: Vec<Button>,
}

#[derive(Template)]
#[template(path = "vm_table.html")]
struct VmTable {
    rows: Vec<Row>,
    error: Option<String>,
}

#[derive(Template)]
#[template(path = "vms.html")]
struct VmsPage {
    c: Chrome,
    uri: String,
    notice: Option<String>,
    table: VmTable,
}

async fn table(st: &S, error: Option<String>) -> VmTable {
    let hv = st.hv.clone();
    match blocking(move || hv.list()).await {
        Ok(vms) => VmTable { rows: vms.into_iter().map(|vm| Row { buttons: buttons(&vm), vm }).collect(), error },
        Err(e) => VmTable { rows: vec![], error: Some(format!("{e:#}")) },
    }
}

#[derive(Deserialize)]
struct VmsQuery {
    deleted: Option<String>,
}

async fn vms_page(State(st): State<S>, Auth(s): Auth, Query(q): Query<VmsQuery>) -> Response {
    let notice = q.deleted.map(|n| format!("Deleted the VM {n}."));
    render(VmsPage { c: chrome(&st, s, "vms").await, uri: st.hv.uri().to_string(), notice, table: table(&st, None).await })
}

async fn vms_table(State(st): State<S>, _a: Auth) -> Response {
    render(table(&st, None).await)
}

// ---- one VM ----

#[derive(Template)]
#[template(path = "vm_status.html")]
struct VmStatus {
    vm: VmSummary,
    buttons: Vec<Button>,
    error: Option<String>,
}

#[derive(Template)]
#[template(path = "vm.html")]
struct VmPage {
    c: Chrome,
    name: String,
    status: VmStatus,
    hw: VmHw,
}

#[derive(Template)]
#[template(path = "vm_hw.html")]
struct VmHw {
    d: VmDetails,
    isos: Vec<(String, String)>,
    nets: Vec<(String, String)>,
    notice: Option<String>,
    error: Option<String>,
}

async fn status(st: &S, uuid: String, error: Option<String>) -> Result<VmStatus, Response> {
    let hv = st.hv.clone();
    match blocking(move || hv.get(&uuid)).await {
        Ok(vm) => Ok(VmStatus { buttons: buttons(&vm), vm, error }),
        Err(_) => Err(hx_redirect("/vms")),
    }
}

fn net_choices(networks: &[String]) -> Vec<(String, String)> {
    let mut nets: Vec<(String, String)> =
        networks.iter().map(|n| (format!("net:{n}"), format!("Virtual network: {n}"))).collect();
    nets.push(("user".into(), "User-mode (passt): outgoing access only, no setup".into()));
    nets
}

async fn hw(st: &S, uuid: String, notice: Option<String>, error: Option<String>) -> Result<VmHw, Response> {
    let hv = st.hv.clone();
    let r = blocking(move || Ok((hv.details(&uuid)?, hv.isos().unwrap_or_default(), hv.networks().unwrap_or_default()))).await;
    match r {
        Ok((d, isos, networks)) => Ok(VmHw {
            d,
            isos: isos.iter().map(|f| (f.name.clone(), f.name.clone())).collect(),
            nets: net_choices(&networks),
            notice,
            error,
        }),
        Err(_) => Err(hx_redirect("/vms")),
    }
}

async fn vm_page(State(st): State<S>, Auth(s): Auth, Path(uuid): Path<String>) -> Response {
    let hw = match hw(&st, uuid, None, None).await {
        Ok(h) => h,
        Err(_) => return Redirect::to("/vms").into_response(),
    };
    let status = VmStatus { buttons: buttons(&hw.d.summary), vm: hw.d.summary.clone(), error: None };
    render(VmPage { c: chrome(&st, s, "vms").await, name: hw.d.summary.name.clone(), status, hw })
}

#[derive(Deserialize)]
struct StatusQuery {
    was: Option<String>,
}

/// The status bar; when the state changed since the page last looked, the
/// hardware section is told to refresh too.
async fn vm_status(State(st): State<S>, _a: Auth, Path(uuid): Path<String>, Query(q): Query<StatusQuery>) -> Response {
    match status(&st, uuid, None).await {
        Ok(t) => {
            let changed = q.was.as_deref().is_some_and(|w| w != t.vm.state.slug());
            let mut r = render(t);
            if changed {
                r.headers_mut().insert("hx-trigger", HeaderValue::from_static("vm-changed"));
            }
            r
        }
        Err(r) => r,
    }
}

async fn vm_hw(State(st): State<S>, _a: Auth, Path(uuid): Path<String>) -> Response {
    match hw(&st, uuid, None, None).await {
        Ok(t) => render(t),
        Err(r) => r,
    }
}

async fn vm_edit(
    State(st): State<S>,
    _a: Auth,
    Path((uuid, op)): Path<(String, String)>,
    Form(f): Form<std::collections::HashMap<String, String>>,
) -> Response {
    let hv = st.hv.clone();
    let u = uuid.clone();
    let r = blocking(move || {
        let get = |k: &str| f.get(k).map(|v| v.trim().to_string()).unwrap_or_default();
        let num = |k: &str| -> anyhow::Result<u64> { get(k).parse().map_err(|_| anyhow::anyhow!("{k} must be a whole number")) };
        let edit = match op.as_str() {
            "cpu-mem" => {
                let gib: f64 = get("memory_gib").parse().map_err(|_| anyhow::anyhow!("memory must be a number of GiB"))?;
                Edit::CpuMemory { vcpus: num("vcpus")? as u32, memory_mib: (gib * 1024.0).round() as u64 }
            }
            "autostart" => Edit::Autostart(get("on") == "yes"),
            "disk-add" => Edit::AddDisk { gib: num("gib")? },
            "disk-grow" => Edit::GrowDisk { target: get("target"), gib: num("gib")? },
            "disk-remove" => Edit::RemoveDisk { target: get("target"), delete_image: true },
            "cd" => {
                let iso = get("iso");
                Edit::Cd { target: get("target"), iso: if iso.is_empty() { None } else { Some(hv.iso_path(&iso)?) } }
            }
            "nic-add" => {
                let n = get("net");
                Edit::AddNic { net: if n == "user" { Net::User } else { Net::Network(n.strip_prefix("net:").unwrap_or(&n).to_string()) } }
            }
            "nic-remove" => Edit::RemoveNic { mac: get("mac") },
            "boot" => Edit::BootCdFirst(get("first") == "cd"),
            _ => anyhow::bail!("unknown change"),
        };
        hv.edit(&u, edit)
    })
    .await;
    let (notice, error) = match r {
        Ok(m) => (Some(m), None),
        Err(e) => (None, Some(format!("{e:#}"))),
    };
    match hw(&st, uuid, notice, error).await {
        Ok(t) => render(t),
        Err(r) => r,
    }
}

#[derive(Deserialize)]
struct ActionQuery {
    view: Option<String>,
}

async fn vm_action(
    State(st): State<S>,
    _a: Auth,
    Path((uuid, action)): Path<(String, String)>,
    Query(q): Query<ActionQuery>,
) -> Response {
    let Some(action) = Action::parse(&action) else {
        return (StatusCode::NOT_FOUND, "no such action").into_response();
    };
    let hv = st.hv.clone();
    let u = uuid.clone();
    let r = blocking(move || hv.act(&u, action)).await;
    let error = r.err().map(|e| format!("{} failed: {e:#}", action.label()));
    if q.view.as_deref() == Some("status") {
        match status(&st, uuid, error).await {
            Ok(t) => {
                let mut r = render(t);
                r.headers_mut().insert("hx-trigger", HeaderValue::from_static("vm-changed"));
                r
            }
            Err(r) => r,
        }
    } else {
        render(table(&st, error).await)
    }
}

#[derive(Deserialize)]
struct DeleteForm {
    disks: Option<String>,
}

async fn vm_delete(State(st): State<S>, _a: Auth, Path(uuid): Path<String>, Form(f): Form<DeleteForm>) -> Response {
    let hv = st.hv.clone();
    let u = uuid.clone();
    let delete_disks = f.disks.as_deref() == Some("yes");
    let r = blocking(move || {
        let name = hv.get(&u)?.name;
        let rep = hv.delete_vm(&u, delete_disks)?;
        Ok((name, rep))
    })
    .await;
    match r {
        Ok((name, rep)) => {
            if !rep.kept.is_empty() {
                eprintln!("vmpired: deleted VM {name}; kept disks: {}", rep.kept.join(", "));
            }
            hx_redirect(&format!("/vms?deleted={}", urlencode(&name)))
        }
        Err(e) => match status(&st, uuid, Some(format!("Delete failed: {e:#}"))).await {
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
    memory_gib: String,
    disk_gib: u64,
    net: String,
    iso: String,
    tpm: bool,
    start: bool,
    oses: Vec<(String, String)>,
    firmwares: Vec<(String, String)>,
    nets: Vec<(String, String)>,
    isos: Vec<(String, String)>,
}

#[derive(Template)]
#[template(path = "new_vm.html")]
struct NewVmPage {
    c: Chrome,
    form: NewVmForm,
}

#[derive(Deserialize, Clone)]
struct NewVmInput {
    name: String,
    os: String,
    firmware: String,
    vcpus: u32,
    memory_gib: String,
    disk_gib: u64,
    net: String,
    iso: String,
    tpm: Option<String>,
    start: Option<String>,
}

async fn new_vm_form(st: &S, input: Option<NewVmInput>, error: Option<String>) -> NewVmForm {
    let hv = st.hv.clone();
    let (networks, isos) = blocking(move || Ok((hv.networks().unwrap_or_default(), hv.isos().unwrap_or_default())))
        .await
        .unwrap_or_default();
    let mut nets: Vec<(String, String)> =
        networks.iter().map(|n| (format!("net:{n}"), format!("Virtual network: {n}"))).collect();
    nets.push(("user".into(), "User-mode (passt): outgoing access only, no setup".into()));
    nets.push(("none".into(), "No network".into()));
    let i = input.unwrap_or(NewVmInput {
        name: String::new(),
        os: "linux".into(),
        firmware: "uefi".into(),
        vcpus: 2,
        memory_gib: "4".into(),
        disk_gib: 40,
        net: nets[0].0.clone(),
        iso: String::new(),
        tpm: None,
        start: Some("yes".into()),
    });
    NewVmForm {
        error,
        name: i.name,
        os: i.os,
        firmware: i.firmware,
        vcpus: i.vcpus,
        memory_gib: i.memory_gib,
        disk_gib: i.disk_gib,
        net: i.net,
        iso: i.iso,
        tpm: i.tpm.is_some(),
        start: i.start.is_some(),
        oses: OsKind::ALL.iter().map(|o| (o.slug().into(), o.label().into())).collect(),
        firmwares: Firmware::ALL.iter().map(|f| (f.slug().into(), f.label().into())).collect(),
        nets,
        isos: isos.iter().map(|f| (f.name.clone(), format!("{} ({})", f.name, f.size_label()))).collect(),
    }
}

async fn new_vm_page(State(st): State<S>, Auth(s): Auth) -> Response {
    let form = new_vm_form(&st, None, None).await;
    render(NewVmPage { c: chrome(&st, s, "vms").await, form })
}

async fn new_vm(State(st): State<S>, _a: Auth, Form(input): Form<NewVmInput>) -> Response {
    let hv = st.hv.clone();
    let i = input.clone();
    let r = blocking(move || {
        let os = OsKind::parse(&i.os).ok_or_else(|| anyhow::anyhow!("unknown operating system type"))?;
        let firmware = Firmware::parse(&i.firmware).ok_or_else(|| anyhow::anyhow!("unknown firmware"))?;
        let gib: f64 = i.memory_gib.trim().parse().map_err(|_| anyhow::anyhow!("memory must be a number of GiB"))?;
        let net = match i.net.as_str() {
            "none" => Net::None,
            "user" => Net::User,
            n => Net::Network(n.strip_prefix("net:").unwrap_or(n).to_string()),
        };
        let iso = if i.iso.is_empty() { None } else { Some(hv.iso_path(&i.iso)?) };
        let spec = VmSpec {
            name: i.name.trim().to_string(),
            os,
            firmware,
            vcpus: i.vcpus,
            memory_mib: (gib * 1024.0).round() as u64,
            disk_gib: i.disk_gib,
            net,
            iso,
            tpm: i.tpm.is_some(),
        }
        .normalized();
        hv.create_vm(&spec, i.start.is_some())
    })
    .await;
    match r {
        Ok(uuid) => hx_redirect(&format!("/vms/{uuid}")),
        Err(e) => render(new_vm_form(&st, Some(input), Some(format!("{e:#}"))).await),
    }
}

// ---- ISO images ----

#[derive(Template)]
#[template(path = "iso_list.html")]
struct IsoList {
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

async fn iso_list(st: &S, error: Option<String>, notice: Option<String>) -> IsoList {
    let hv = st.hv.clone();
    match blocking(move || hv.isos()).await {
        Ok(isos) => IsoList { isos, error, notice },
        Err(e) => IsoList { isos: vec![], error: Some(error.unwrap_or_else(|| format!("{e:#}"))), notice },
    }
}

async fn isos_page(State(st): State<S>, Auth(s): Auth) -> Response {
    let list = iso_list(&st, None, None).await;
    render(IsosPage { c: chrome(&st, s, "isos").await, dir: st.isos_dir.display().to_string(), list })
}

pub fn valid_iso_name(n: &str) -> bool {
    n.len() <= 200
        && !n.starts_with(['.', '-'])
        && n.to_ascii_lowercase().ends_with(".iso")
        && n.chars().all(|c| c.is_ascii_alphanumeric() || "._-+".contains(c))
}

async fn iso_upload(State(st): State<S>, _a: Auth, mut mp: Multipart) -> Response {
    let r: anyhow::Result<String> = async {
        while let Some(mut field) = mp.next_field().await? {
            if field.name() != Some("file") {
                continue;
            }
            let name = field.file_name().unwrap_or("").to_string();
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
    match r {
        Ok(msg) => render(iso_list(&st, None, Some(msg)).await),
        Err(e) => render(iso_list(&st, Some(format!("{e:#}")), None).await),
    }
}

#[derive(Deserialize)]
struct IsoDeleteForm {
    name: String,
}

async fn iso_delete(State(st): State<S>, _a: Auth, Form(f): Form<IsoDeleteForm>) -> Response {
    let hv = st.hv.clone();
    let name = f.name.clone();
    match blocking(move || hv.delete_iso(&name)).await {
        Ok(()) => render(iso_list(&st, None, Some(format!("Deleted {}.", f.name))).await),
        Err(e) => render(iso_list(&st, Some(format!("{e:#}")), None).await),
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
    let hv = st.hv.clone();
    match blocking(move || hv.get(&uuid)).await {
        Ok(vm) => render(ConsolePage { csrf: s.csrf, vm }),
        Err(_) => Redirect::to("/vms").into_response(),
    }
}

/// A WebSocket must come from VMpire's own pages (the cookie alone would
/// also be sent by another site's page).
fn same_origin(h: &HeaderMap) -> bool {
    let host = h.get(header::HOST).and_then(|v| v.to_str().ok());
    let origin = h.get(header::ORIGIN).and_then(|v| v.to_str().ok());
    match (host, origin) {
        (Some(host), Some(origin)) => origin == format!("https://{host}"),
        _ => false,
    }
}

async fn console_ws(
    State(st): State<S>,
    _a: Auth,
    Path(uuid): Path<String>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if !same_origin(&headers) {
        return (StatusCode::FORBIDDEN, "wrong origin").into_response();
    }
    let hv = st.hv.clone();
    let stream = match blocking(move || hv.open_console(&uuid)).await {
        Ok(s) => s,
        Err(e) => return (StatusCode::CONFLICT, format!("{e:#}")).into_response(),
    };
    let stream = match stream.set_nonblocking(true).and_then(|_| tokio::net::UnixStream::from_std(stream)) {
        Ok(s) => s,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };
    ws.protocols(["binary"]).on_upgrade(move |socket| relay(socket, stream))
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
