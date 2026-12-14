//! The web interface: axum routes, askama pages, htmx partials.

use crate::accounts::{self, Session};
use crate::hv::{Action, Hypervisor, VmSummary};
use askama::Template;
use axum::extract::{Form, FromRequestParts, Path, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header, request::Parts};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Router, middleware};
use axum_extra::extract::cookie::{Cookie, CookieJar, SameSite};
use rusqlite::Connection;
use serde::Deserialize;
use std::sync::{Arc, Mutex};

const COOKIE: &str = "vmpire_session";

pub struct AppState {
    pub db: Mutex<Connection>,
    pub hv: Arc<Hypervisor>,
}

type S = Arc<AppState>;

pub fn router(state: S) -> Router {
    Router::new()
        .route("/", get(|| async { Redirect::to("/vms") }))
        .route("/login", get(login_page).post(login))
        .route("/logout", post(logout))
        .route("/vms", get(vms_page))
        .route("/vms/table", get(vms_table))
        .route("/vms/{uuid}/{action}", post(vm_action))
        .route("/assets/htmx.min.js", get(|| asset("text/javascript", include_str!("../assets/htmx.min.js"))))
        .route("/favicon.ico", get(|| asset("image/svg+xml", include_str!("../assets/favicon.svg"))))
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

// ---- VMs ----

struct Button {
    slug: &'static str,
    label: &'static str,
    confirm: Option<&'static str>,
    danger: bool,
}

struct Row {
    vm: VmSummary,
    buttons: Vec<Button>,
}

fn rows(vms: Vec<VmSummary>) -> Vec<Row> {
    vms.into_iter()
        .map(|vm| {
            let buttons = Action::ALL
                .iter()
                .filter(|a| vm.can(a))
                .map(|a| Button {
                    slug: a.slug(),
                    label: a.label(),
                    confirm: a.confirm(),
                    danger: *a == Action::ForceOff,
                })
                .collect();
            Row { vm, buttons }
        })
        .collect()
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
    username: String,
    csrf: String,
    host: String,
    uri: String,
    table: VmTable,
}

async fn table(st: &S, error: Option<String>) -> VmTable {
    let hv = st.hv.clone();
    match blocking(move || hv.list()).await {
        Ok(vms) => VmTable { rows: rows(vms), error },
        Err(e) => VmTable { rows: vec![], error: Some(format!("{e:#}")) },
    }
}

async fn vms_page(State(st): State<S>, Auth(s): Auth) -> Response {
    let hv = st.hv.clone();
    let host = blocking(move || hv.host_name()).await.unwrap_or_else(|_| "this host".into());
    render(VmsPage {
        username: s.user.username,
        csrf: s.csrf,
        host,
        uri: st.hv.uri().to_string(),
        table: table(&st, None).await,
    })
}

async fn vms_table(State(st): State<S>, _a: Auth) -> Response {
    render(table(&st, None).await)
}

async fn vm_action(State(st): State<S>, _a: Auth, Path((uuid, action)): Path<(String, String)>, _h: HeaderMap) -> Response {
    let Some(action) = Action::parse(&action) else {
        return (StatusCode::NOT_FOUND, "no such action").into_response();
    };
    let hv = st.hv.clone();
    let r = blocking(move || hv.act(&uuid, action)).await;
    let error = r.err().map(|e| format!("{} failed: {e:#}", action.label()));
    render(table(&st, error).await)
}
