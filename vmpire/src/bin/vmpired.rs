//! vmpired: the VMpire web service.

use anyhow::{Context, Result, bail};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use vmpire::config::Config;
use vmpire::hv::Hypervisor;
use vmpire::web::{AppState, router};

fn usage() -> ! {
    eprintln!("usage: vmpired [--config FILE]   (default {})", vmpire::DEFAULT_CONFIG);
    std::process::exit(2);
}

fn main() {
    if let Err(e) = run() {
        eprintln!("vmpired: {e:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let mut config_path = PathBuf::from(vmpire::DEFAULT_CONFIG);
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--config" => config_path = args.next().map(PathBuf::from).unwrap_or_else(|| usage()),
            "--version" => {
                println!("vmpired {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            _ => usage(),
        }
    }
    let config = Config::load(&config_path)?;
    if vmpire::service_user::become_service_user()? {
        eprintln!("vmpired: running as the {} user", vmpire::service_user::SERVICE_USER);
    }

    let db = vmpire::db::open(&config.database())?;
    let users = vmpire::accounts::list_users(&db)?;
    if users.is_empty() {
        eprintln!("vmpired: no VMpire accounts yet; create one with: sudo vmpire-admin add NAME");
    }
    let hv = Arc::new(Hypervisor::new(&config.libvirt_uri));
    hv.keep_gone(config.state_dir.join("deleted-macs"));
    match hv.list() {
        Ok(v) => eprintln!("vmpired: connected to {} ({} VMs)", config.libvirt_uri, v.len()),
        Err(e) => eprintln!("vmpired: warning: {e:#} (will keep trying)"),
    }
    if let Err(e) = hv.ensure_pools(&config.images(), &config.isos(), &config.templates_dir) {
        eprintln!("vmpired: warning: storage pools: {e:#}");
    }
    // (its downloads ended with it, and it no longer knows whose they were)
    vmpire::export::tidy(&config.isos());
    // (images that were being imported when it stopped: their imports ended)
    for e in std::fs::read_dir(config.isos()).into_iter().flatten().flatten() {
        if vmpire::images::valid_staged(&e.file_name().to_string_lossy()) {
            eprintln!("vmpired: removing {}, left by an import that did not finish", e.path().display());
            let _ = std::fs::remove_file(e.path());
        }
    }
    match hv.main_folder() {
        Ok(f) => vmpire::storage::set_main_folder(&db, &f)?,
        Err(e) => eprintln!("vmpired: warning: {e:#}"),
    }
    let tls = tls_config(&config)?;
    if !config.novnc_dir.join("core/rfb.js").is_file() {
        eprintln!("vmpired: warning: noVNC is not in {} (install the novnc package); the console will not work", config.novnc_dir.display());
    }
    let addr: SocketAddr = format!("[{}]:{}", config.listen.trim_matches(['[', ']']), config.port)
        .parse()
        .or_else(|_| format!("{}:{}", config.listen, config.port).parse())
        .with_context(|| format!("bad listen address {}", config.listen))?;

    let desktops = config.desktop_ports.clone().map(|r| vmpire::desktop::Desktops::new(r, addr, tls.clone()));
    let state = Arc::new(AppState { db: Arc::new(Mutex::new(db)), hv, isos_dir: config.isos(), novnc_dir: config.novnc_dir.clone(), desktops, live: Default::default(), metrics: Default::default(), people: Default::default(), guard: Default::default(), lists: Default::default(), host: vmpire::host::HostLogins { on: config.host_logins.is_some(), socket: config.login_socket.clone() }, log_days: config.log_days, post: config.post(&host()), helper: vmpire::helper::Helper { socket: config.helper_socket.clone() }, exports: Default::default(), state_dir: config.state_dir.clone(), logos_dir: "/etc/vmpire/logos".into() });
    let app = router(state.clone());

    vmpire::metrics::start(state.metrics.clone(), state.db.clone(), config.libvirt_uri.clone());
    vmpire::people::start(state.people.clone(), config.libvirt_uri.clone());
    note(&state, "VMpire started", concat!("version ", env!("CARGO_PKG_VERSION")));
    let stopped = state.clone();
    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(async move {
        let handle = axum_server::Handle::new();
        let h = handle.clone();
        tokio::spawn(async move {
            let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).unwrap();
            tokio::select! { _ = tokio::signal::ctrl_c() => {}, _ = term.recv() => {} }
            h.graceful_shutdown(Some(std::time::Duration::from_secs(5)));
        });
        vmpire::desktop::start(&state).await;
        if config.my_vms {
            let desk = vmpire::myvms::Desk { db: state.db.clone(), hv: state.hv.clone(), text: config.my_vms_text.clone(), login_as: config.my_vms_user.clone() };
            if let Err(e) = desk.listen(&config.my_vms_socket) {
                eprintln!("vmpired: warning: my-vms: {e:#}");
            }
        }
        // locations whose disk was mounted late, or again: their pools start
        let st = state.clone();
        std::thread::spawn(move || {
            let mut pruned: Option<std::time::Instant> = None;
            loop {
                if pruned.is_none_or(|t| t.elapsed().as_secs() >= 3600) {
                    pruned = Some(std::time::Instant::now());
                    if let Err(e) = vmpire::log::prune(&st.db.lock().unwrap_or_else(|p| p.into_inner()), st.log_days) {
                        eprintln!("vmpired: warning: the activity log: {e:#}");
                    }
                }
                st.exports.prune(vmpire::db::now());
                let all = vmpire::storage::list(&st.db.lock().unwrap_or_else(|p| p.into_inner())).unwrap_or_default();
                for l in all {
                    let _ = st.hv.usable(&l);
                }
                if let Err(e) = st.hv.settle_moves(&st.db) {
                    eprintln!("vmpired: warning: unfinished moves: {e:#}");
                }
                if let Err(e) = st.hv.settle_template_moves(&st.helper, &st.db) {
                    eprintln!("vmpired: warning: unfinished moves of templates: {e:#}");
                }
                std::thread::sleep(std::time::Duration::from_secs(30));
            }
        });
        let st = state.clone();
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(std::time::Duration::from_secs(60));
                if let Err(e) = vmpire::report::tend(&st) {
                    eprintln!("vmpired: warning: the monthly report: {e:#}");
                }
                std::thread::sleep(std::time::Duration::from_secs(240));
            }
        });
        eprintln!("vmpired: listening on https://{addr}/");
        let tls = axum_server::tls_rustls::RustlsConfig::from_config(Arc::new(tls));
        axum_server::bind_rustls(addr, tls).handle(handle).serve(app.into_make_service_with_connect_info::<SocketAddr>()).await
    })
    .context("web service stopped")?;
    // (ends what is open, which the log then has)
    drop(rt);
    note(&stopped, "VMpire stopped", "");
    Ok(())
}

/// This host's name, for the sender of its mail.
fn host() -> String {
    let h = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default();
    Some(h.trim().to_string()).filter(|h| !h.is_empty()).unwrap_or_else(|| "localhost".into())
}

/// The service's own entry in the activity log.
fn note(st: &AppState, what: &str, detail: &str) {
    use vmpire::log;
    let e = log::Entry { user: log::SELF.into(), kind: "service".into(), what: what.into(), detail: detail.into(), ok: true, ..Default::default() };
    log::write(&st.db.lock().unwrap_or_else(|p| p.into_inner()), &e, log::to_stderr);
}

/// The configured certificate, or a self-signed one made once in the state directory.
fn tls_config(config: &Config) -> Result<rustls::ServerConfig> {
    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    let (cert, key) = match (&config.certificate, &config.key) {
        (Some(c), Some(k)) => (c.clone(), k.clone()),
        (None, None) => {
            let c = config.state_dir.join("vmpire.crt");
            let k = config.state_dir.join("vmpire.key");
            if !c.exists() || !k.exists() {
                make_certificate(&c, &k)?;
            }
            (c, k)
        }
        _ => bail!("certificate and key go together"),
    };
    let certs: Vec<CertificateDer> = CertificateDer::pem_file_iter(&cert)
        .with_context(|| format!("cannot read {}", cert.display()))?
        .collect::<Result<_, _>>()
        .with_context(|| format!("cannot read {}", cert.display()))?;
    let key = PrivateKeyDer::from_pem_file(&key).with_context(|| format!("cannot read {}", key.display()))?;
    let mut c = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()?
        .with_no_client_auth().with_single_cert(certs, key)?;
    c.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Ok(c)
}

fn make_certificate(cert: &Path, key: &Path) -> Result<()> {
    let mut names = vec!["localhost".to_string()];
    if let Ok(h) = std::fs::read_to_string("/proc/sys/kernel/hostname") {
        let h = h.trim().to_string();
        if !h.is_empty() && h != "localhost" {
            names.insert(0, h);
        }
    }
    let c = rcgen::generate_simple_self_signed(names.clone())?;
    if let Some(d) = cert.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(cert, c.cert.pem())?;
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(key)?;
        f.write_all(c.key_pair.serialize_pem().as_bytes())?;
    }
    eprintln!("vmpired: made a self-signed certificate for {} ({})", names.join(", "), cert.display());
    Ok(())
}
