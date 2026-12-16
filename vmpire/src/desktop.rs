//! "Open desktop": Entanglement's web page in a VM, reached through the
//! host. Each VM gets a port of its own on the host, where VMpire answers
//! with its own certificate, checks the login and the role on the VM, and
//! passes requests on to the guest's web page. So VMs on a NAT network,
//! which only the host can reach, can be used from anywhere the host can.
//!
//! A port each, not a path under VMpire's own address: what the guest sends
//! is the guest's, and must not run as part of VMpire's pages. Browsers
//! send cookies to every port of a host, so the login cookie does arrive
//! here; it is checked, and never passed on.

use crate::reach::{self, ENTANGLEMENT_PORT, Web};
use crate::web::{Act, AppState, COOKIE, blocking, connected, peer, same_origin};
use crate::{access, accounts};
use anyhow::{Context, Result, anyhow, bail};
use axum::body::Body;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Uri, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum_extra::extract::cookie::CookieJar;
use axum_server::accept::NoDelayAcceptor;
use axum_server::tls_rustls::{RustlsAcceptor, RustlsConfig};
use hyper_util::rt::TokioIo;
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, SocketAddr};
use std::ops::RangeInclusive;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How long a guest's address is remembered.
const ADDRESS_KEPT: Duration = Duration::from_secs(30);
/// How often an open desktop's login and role are checked again.
const RECHECK: Duration = Duration::from_secs(30);

pub struct Desktops {
    ports: RangeInclusive<u16>,
    /// VMpire's own address and port.
    main: SocketAddr,
    tls: RustlsConfig,
    /// Ports being served (the lock also keeps port giving one at a time).
    open: tokio::sync::Mutex<HashSet<u16>>,
    /// Where each VM's Entanglement was last found.
    found: Mutex<HashMap<String, (IpAddr, Instant)>>,
}

impl Desktops {
    pub fn new(ports: RangeInclusive<u16>, main: SocketAddr, mut tls: rustls::ServerConfig) -> Desktops {
        // WebSockets are passed on as HTTP/1.1 upgrades
        tls.alpn_protocols = vec![b"http/1.1".to_vec()];
        Desktops {
            ports,
            main,
            tls: RustlsConfig::from_config(Arc::new(tls)),
            open: Default::default(),
            found: Default::default(),
        }
    }
}

// ---- which port is whose ----

fn key(uuid: &str) -> String {
    uuid.trim().to_ascii_lowercase()
}

pub fn port_of(db: &Connection, uuid: &str) -> Result<Option<u16>> {
    Ok(db.query_row("SELECT port FROM desktop_ports WHERE vm_uuid = ?1", params![key(uuid)], |r| r.get(0)).optional()?)
}

pub fn vm_on(db: &Connection, port: u16) -> Result<Option<String>> {
    Ok(db.query_row("SELECT vm_uuid FROM desktop_ports WHERE port = ?1", params![port], |r| r.get(0)).optional()?)
}

fn ports(db: &Connection) -> Result<Vec<(u16, String)>> {
    let mut st = db.prepare("SELECT port, vm_uuid FROM desktop_ports ORDER BY port")?;
    let v = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
    Ok(v)
}

/// The VM is gone, or needs another port.
pub fn forget_vm(db: &Connection, uuid: &str) -> Result<()> {
    db.execute("DELETE FROM desktop_ports WHERE vm_uuid = ?1", params![key(uuid)])?;
    Ok(())
}

/// The VM's port: the one it has, if it is in the range and not in `avoid`,
/// else the lowest free one. None when all are taken.
fn give_port(db: &Connection, uuid: &str, range: &RangeInclusive<u16>, avoid: &HashSet<u16>) -> Result<Option<u16>> {
    if let Some(p) = port_of(db, uuid)? {
        if range.contains(&p) && !avoid.contains(&p) {
            return Ok(Some(p));
        }
        forget_vm(db, uuid)?;
    }
    let taken: HashSet<u16> = ports(db)?.into_iter().map(|p| p.0).collect();
    let Some(p) = range.clone().find(|p| !taken.contains(p) && !avoid.contains(p)) else { return Ok(None) };
    db.execute("INSERT INTO desktop_ports (port, vm_uuid) VALUES (?1, ?2)", params![p, key(uuid)])?;
    Ok(Some(p))
}

// ---- serving the ports ----

type S = Arc<AppState>;

fn serve(st: &S, d: &Desktops, port: u16) -> std::io::Result<()> {
    let listener = std::net::TcpListener::bind(SocketAddr::new(d.main.ip(), port))?;
    listener.set_nonblocking(true)?;
    let app = axum::Router::new().fallback(relay).with_state((st.clone(), port));
    let acceptor = RustlsAcceptor::new(d.tls.clone()).acceptor(NoDelayAcceptor::new());
    tokio::spawn(async move {
        if let Err(e) = axum_server::from_tcp(listener).acceptor(acceptor).serve(app.into_make_service_with_connect_info::<SocketAddr>()).await {
            eprintln!("vmpired: desktops: port {port} stopped: {e}");
        }
    });
    Ok(())
}

/// Serves the ports given out before, so that bookmarks keep working.
pub async fn start(st: &S) {
    let Some(d) = &st.desktops else { return };
    let given = {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        ports(&db).unwrap_or_default()
    };
    let mut open = d.open.lock().await;
    for (port, _) in given.into_iter().filter(|p| d.ports.contains(&p.0)) {
        match serve(st, d, port) {
            Ok(()) => {
                open.insert(port);
            }
            Err(e) => eprintln!("vmpired: desktops: cannot listen on port {port}: {e}"),
        }
    }
}

/// The port the VM's desktop is on, opening it if it is not yet.
pub async fn open(st: &S, uuid: &str) -> Result<u16> {
    let Some(d) = &st.desktops else { bail!("desktops through this host are turned off (desktop_ports in vmpire.conf)") };
    let mut open = d.open.lock().await;
    let mut busy = HashSet::new();
    let mut cleaned = false;
    loop {
        let port = {
            let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
            give_port(&db, uuid, &d.ports, &busy)?
        };
        let Some(port) = port else {
            // VMs deleted with other tools may still hold ports
            if cleaned {
                bail!("all the ports for desktops ({}-{}) are taken; give desktop_ports in vmpire.conf more", d.ports.start(), d.ports.end());
            }
            cleaned = true;
            let hv = st.hv.clone();
            let there: HashSet<String> = blocking(move || hv.list()).await?.iter().map(|v| key(&v.uuid)).collect();
            let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
            for (_, vm) in ports(&db)?.iter().filter(|p| !there.contains(&p.1)) {
                forget_vm(&db, vm)?;
            }
            continue;
        };
        if open.contains(&port) {
            return Ok(port);
        }
        match serve(st, d, port) {
            Ok(()) => {
                open.insert(port);
                return Ok(port);
            }
            Err(e) => {
                eprintln!("vmpired: desktops: cannot listen on port {port}: {e}");
                busy.insert(port);
            }
        }
    }
}

/// `https://HOST:port`, with HOST as the browser named this host.
/// (HTTP/2 names it in the address, HTTP/1.1 in the Host header.)
pub fn address(uri: &Uri, h: &HeaderMap, port: u16) -> Option<String> {
    let host = match uri.authority() {
        Some(a) => a.as_str(),
        None => h.get(header::HOST)?.to_str().ok()?,
    };
    // the port goes; an IPv6 address keeps its brackets
    let name = match host.rfind(':') {
        Some(i) if !host[i..].contains(']') => &host[..i],
        _ => host,
    };
    let plain = |c: char| c.is_ascii_alphanumeric() || "-._:[]".contains(c);
    (!name.is_empty() && name.chars().all(plain)).then(|| format!("https://{name}:{port}"))
}

// ---- passing requests on ----

/// What may come back from the guest: nothing that sets cookies, clears the
/// site's data or speaks for the whole host.
const FROM_GUEST: &[&str] = &[
    "content-type",
    "content-length",
    "content-encoding",
    "cache-control",
    "etag",
    "last-modified",
    "vary",
    "content-security-policy",
    "referrer-policy",
    "x-content-type-options",
    "cross-origin-opener-policy",
    "cross-origin-embedder-policy",
    "cross-origin-resource-policy",
    "permissions-policy",
    "sec-websocket-accept",
    "sec-websocket-protocol",
    "sec-websocket-extensions",
];

/// What goes to the guest: what its page needs, and never the cookies.
const TO_GUEST: &[&str] = &[
    "host",
    "origin",
    "user-agent",
    "accept",
    "accept-encoding",
    "accept-language",
    "cache-control",
    "if-none-match",
    "if-modified-since",
    "sec-websocket-key",
    "sec-websocket-version",
    "sec-websocket-protocol",
    "sec-websocket-extensions",
];

fn only(from: &HeaderMap, names: &[&'static str]) -> HeaderMap {
    let mut out = HeaderMap::new();
    for n in names {
        for v in from.get_all(*n) {
            out.append(HeaderName::from_static(n), v.clone());
        }
    }
    out
}

fn is_websocket(h: &HeaderMap) -> bool {
    h.get(header::UPGRADE).and_then(|v| v.to_str().ok()).is_some_and(|v| v.eq_ignore_ascii_case("websocket"))
}

/// The cookie's login, and whether its user may use the VM now: None, not
/// logged in.
fn may(st: &S, token: &str, uuid: &str) -> Option<(accounts::Session, bool)> {
    let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
    let s = accounts::session(&db, token).ok().flatten()?;
    let may = access::role(&db, &s.user, uuid).is_some();
    Some((s, may))
}

/// Still the VM on that port, and still the user's to use.
fn still(st: &S, token: &str, uuid: &str, port: u16) -> bool {
    let here = {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        vm_on(&db, port).ok().flatten().as_deref() == Some(uuid)
    };
    here && may(st, token, uuid).is_some_and(|m| m.1)
}

/// Waits until the login is over, or no longer allows the VM.
pub(crate) async fn revoked(st: &S, token: &str, uuid: &str) {
    loop {
        tokio::time::sleep(RECHECK).await;
        if !may(st, token, uuid).is_some_and(|m| m.1) {
            break;
        }
    }
}

async fn relay(State((st, port)): State<(S, u16)>, req: Request) -> Response {
    let Some(d) = &st.desktops else { return StatusCode::NOT_FOUND.into_response() };
    let home = address(req.uri(), req.headers(), d.main.port()).unwrap_or_default();
    let page = |status, text: &str| message(status, text, &home);
    let vm = {
        let db = st.db.lock().unwrap_or_else(|p| p.into_inner());
        vm_on(&db, port)
    };
    let Ok(Some(uuid)) = vm else { return page(StatusCode::NOT_FOUND, "There is no VM here any more.") };
    let token = CookieJar::from_headers(req.headers()).get(COOKIE).map(|c| c.value().to_string()).unwrap_or_default();
    let login = match may(&st, &token, &uuid) {
        Some((s, true)) => accounts::Session { address: peer(req.extensions().get::<ConnectInfo<SocketAddr>>()), ..s },
        Some((_, false)) => return page(StatusCode::FORBIDDEN, "This VM is not one of yours."),
        None if req.uri().path() == "/" && !home.is_empty() => return Redirect::to(&format!("{home}/login")).into_response(),
        None => return page(StatusCode::FORBIDDEN, "Log in to VMpire first."),
    };
    if req.method() != Method::GET && req.method() != Method::HEAD {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    // another site's (or another VM's) page may not open this desktop
    if is_websocket(req.headers()) && !same_origin(req.headers()) {
        return (StatusCode::FORBIDDEN, "wrong origin").into_response();
    }
    match pass_on(&st, d, req, uuid, login, token, port).await {
        Ok(r) => r,
        Err(e) => page(StatusCode::BAD_GATEWAY, &format!("{e:#}")),
    }
}

/// Where the VM's Entanglement answers.
async fn find(st: &S, d: &Desktops, uuid: &str) -> Result<IpAddr> {
    let known = d.found.lock().unwrap_or_else(|p| p.into_inner()).get(uuid).copied();
    if let Some((a, at)) = known
        && at.elapsed() < ADDRESS_KEPT
    {
        return Ok(a);
    }
    let hv = st.hv.clone();
    let u = uuid.to_string();
    let g = blocking(move || hv.guest(&u)).await?;
    if !g.running {
        bail!("The VM is not running. Start it, and try again when it is up.");
    }
    if g.reachable.is_empty() {
        bail!("VMpire does not know the VM's address. It may still be starting: try again in a minute.");
    }
    for a in g.reachable {
        if matches!(reach::web(a, ENTANGLEMENT_PORT).await, Some(Web::Entanglement(_))) {
            d.found.lock().unwrap_or_else(|p| p.into_inner()).insert(uuid.to_string(), (a, Instant::now()));
            return Ok(a);
        }
    }
    bail!("Entanglement's web page does not answer in the VM. It may still be starting: try again in a minute.")
}

async fn pass_on(st: &S, d: &Desktops, mut req: Request, uuid: String, login: accounts::Session, token: String, port: u16) -> Result<Response> {
    let addr = find(st, d, &uuid).await?;
    let Some(stream) = reach::tls(addr, ENTANGLEMENT_PORT).await else {
        d.found.lock().unwrap_or_else(|p| p.into_inner()).remove(&uuid);
        bail!("Entanglement's web page stopped answering in the VM. Try again in a moment.");
    };
    let (mut send, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream)).await?;
    tokio::spawn(async move {
        let _ = conn.with_upgrades().await;
    });

    let ws = is_websocket(req.headers());
    let path = req.uri().path_and_query().map(|p| p.as_str()).unwrap_or("/").to_string();
    let mut out = hyper::Request::builder().method(req.method().clone()).uri(path).body(Body::empty())?;
    *out.headers_mut() = only(req.headers(), TO_GUEST);
    if ws {
        out.headers_mut().insert(header::CONNECTION, HeaderValue::from_static("Upgrade"));
        out.headers_mut().insert(header::UPGRADE, HeaderValue::from_static("websocket"));
    }
    let mut answer = tokio::time::timeout(Duration::from_secs(20), send.send_request(out))
        .await
        .map_err(|_| anyhow!("The VM took too long to answer."))?
        .context("The VM did not answer")?;

    let mut headers = only(answer.headers(), FROM_GUEST);
    let status = answer.status();
    if status != StatusCode::SWITCHING_PROTOCOLS {
        let mut r = Response::new(Body::new(answer.into_body()));
        *r.status_mut() = status;
        *r.headers_mut() = headers;
        return Ok(r);
    }
    if !ws {
        bail!("The VM gave an answer that does not fit.");
    }
    let theirs = hyper::upgrade::on(&mut answer);
    let ours = hyper::upgrade::on(&mut req);
    let st = st.clone();
    let act = Act::on_vm(&st, &login, "connection", "Open desktop", &uuid).await;
    tokio::spawn(async move {
        let (Ok(a), Ok(b)) = tokio::join!(ours, theirs) else { return };
        let _open = connected(&st, act, "Close desktop");
        let (mut a, mut b) = (TokioIo::new(a), TokioIo::new(b));
        let revoked = async {
            loop {
                tokio::time::sleep(RECHECK).await;
                if !still(&st, &token, &uuid, port) {
                    break;
                }
            }
        };
        tokio::select! { _ = tokio::io::copy_bidirectional(&mut a, &mut b) => {}, _ = revoked => {} }
    });
    headers.insert(header::CONNECTION, HeaderValue::from_static("Upgrade"));
    headers.insert(header::UPGRADE, HeaderValue::from_static("websocket"));
    let mut r = Response::new(Body::empty());
    *r.status_mut() = status;
    *r.headers_mut() = headers;
    Ok(r)
}

/// A page of VMpire's own on a desktop's port.
fn message(status: StatusCode, text: &str, home: &str) -> Response {
    let back = if home.is_empty() { String::new() } else { format!("<p><a href=\"{home}/vms\">Back to VMpire</a></p>") };
    let html = format!(
        "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>Desktop · VMpire</title>\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <style>body{{font:16px/1.5 system-ui,sans-serif;max-width:34em;margin:12vh auto;padding:0 1em;color:#1d2230}}a{{color:#5b2a86}}</style>\
         </head><body><h1>Desktop</h1><p>{}</p>{back}</body></html>",
        crate::spec::esc(text)
    );
    let mut r = (status, Html(html)).into_response();
    let h = r.headers_mut();
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ports_are_kept_and_reused() {
        let db = crate::db::open_memory().unwrap();
        let none = HashSet::new();
        let r = 9500..=9501;
        assert_eq!(give_port(&db, "AA", &r, &none).unwrap(), Some(9500));
        assert_eq!(give_port(&db, "bb", &r, &none).unwrap(), Some(9501));
        assert_eq!(give_port(&db, "aa", &r, &none).unwrap(), Some(9500), "a VM keeps its port");
        assert_eq!(give_port(&db, "cc", &r, &none).unwrap(), None, "all taken");
        assert_eq!(vm_on(&db, 9501).unwrap().as_deref(), Some("bb"));
        access::forget_vm(&db, "AA").unwrap();
        assert_eq!(vm_on(&db, 9500).unwrap(), None);
        assert_eq!(give_port(&db, "cc", &r, &none).unwrap(), Some(9500));
        // a port another program has, and a changed range
        assert_eq!(give_port(&db, "cc", &(9500..=9502), &HashSet::from([9500])).unwrap(), Some(9502));
        assert_eq!(give_port(&db, "bb", &(9600..=9601), &none).unwrap(), Some(9600));
    }

    #[test]
    fn addresses() {
        let a = |h: &str| {
            let mut m = HeaderMap::new();
            m.insert(header::HOST, h.parse().unwrap());
            address(&Uri::from_static("/"), &m, 9500)
        };
        let h2 = Uri::from_static("https://vmhost:9443/vms/x/desktop");
        assert_eq!(address(&h2, &HeaderMap::new(), 9500).as_deref(), Some("https://vmhost:9500"));
        assert_eq!(a("vmhost:9443").as_deref(), Some("https://vmhost:9500"));
        assert_eq!(a("vmhost.example.org").as_deref(), Some("https://vmhost.example.org:9500"));
        assert_eq!(a("[fd00::1]:9443").as_deref(), Some("https://[fd00::1]:9500"));
        assert_eq!(a("[fd00::1]").as_deref(), Some("https://[fd00::1]:9500"));
        assert_eq!(a("evil/\"x:1"), None);
    }

    #[test]
    fn headers_kept_back() {
        let mut h = HeaderMap::new();
        for (k, v) in [("cookie", "vmpire_session=x"), ("authorization", "x"), ("x-forwarded-for", "1.2.3.4"), ("host", "h"), ("origin", "https://h")] {
            h.insert(k, v.parse().unwrap());
        }
        let g = only(&h, TO_GUEST);
        assert_eq!(g.len(), 2);
        let mut h = HeaderMap::new();
        for (k, v) in [("set-cookie", "vmpire_session=x"), ("clear-site-data", "\"*\""), ("strict-transport-security", "max-age=0"), ("location", "https://e/"), ("content-type", "text/html")] {
            h.insert(k, v.parse().unwrap());
        }
        let b = only(&h, FROM_GUEST);
        assert_eq!(b.keys().map(|k| k.as_str()).collect::<Vec<_>>(), ["content-type"]);
    }
}
