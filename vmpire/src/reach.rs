//! Ways into a guest: VMpire looks, from the host, for Entanglement's web
//! page (8443), SSH (22) and RDP (3389) on the guest's addresses.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;

pub const ENTANGLEMENT_PORT: u16 = 8443;
pub const SSH_PORT: u16 = 22;
pub const RDP_PORT: u16 = 3389;

const CONNECT: Duration = Duration::from_millis(1500);
const ANSWER: Duration = Duration::from_secs(3);

/// What answers on one address.
#[derive(Debug, Clone)]
pub struct Found {
    pub addr: IpAddr,
    /// The SSH server's greeting, e.g. "SSH-2.0-OpenSSH_9.9".
    pub ssh: Option<String>,
    pub rdp: bool,
    pub web: Option<Web>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Web {
    /// Entanglement, with its version when it says.
    Entanglement(Option<String>),
    /// Some other HTTPS server.
    Other,
}

impl Found {
    pub fn any(&self) -> bool {
        self.ssh.is_some() || self.rdp || self.web.is_some()
    }
    /// The address as it goes in a URL or after `ssh`.
    pub fn host(&self) -> String {
        match self.addr {
            IpAddr::V6(a) => format!("[{a}]"),
            a => a.to_string(),
        }
    }
    pub fn entanglement_url(&self) -> String {
        format!("https://{}:{ENTANGLEMENT_PORT}/", self.host())
    }
    pub fn is_entanglement(&self) -> bool {
        matches!(self.web, Some(Web::Entanglement(_)))
    }
    pub fn entanglement_version(&self) -> Option<String> {
        match &self.web {
            Some(Web::Entanglement(v)) => v.clone(),
            _ => None,
        }
    }
    pub fn other_web(&self) -> bool {
        self.web == Some(Web::Other)
    }
}

async fn connect(addr: IpAddr, port: u16) -> Option<TcpStream> {
    timeout(CONNECT, TcpStream::connect(SocketAddr::new(addr, port))).await.ok()?.ok()
}

/// The SSH greeting, if an SSH server answers.
pub async fn ssh(addr: IpAddr, port: u16) -> Option<String> {
    let mut s = connect(addr, port).await?;
    let mut buf = vec![0u8; 256];
    let mut got = 0;
    let _ = timeout(ANSWER, async {
        while got < buf.len() {
            match s.read(&mut buf[got..]).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    got += n;
                    if buf[..got].contains(&b'\n') {
                        break;
                    }
                }
            }
        }
    })
    .await;
    let line = String::from_utf8_lossy(&buf[..got]);
    let line = line.lines().next()?.trim();
    line.starts_with("SSH-").then(|| line.chars().filter(|c| !c.is_control()).collect())
}

/// Whether an RDP server answers an X.224 connection request.
pub async fn rdp(addr: IpAddr, port: u16) -> bool {
    let Some(mut s) = connect(addr, port).await else { return false };
    // TPKT + X.224 Connection Request + RDP negotiation (TLS and CredSSP)
    const REQ: [u8; 19] = [3, 0, 0, 19, 14, 0xe0, 0, 0, 0, 0, 0, 1, 0, 8, 0, 3, 0, 0, 0];
    let r = timeout(ANSWER, async {
        s.write_all(&REQ).await.ok()?;
        let mut buf = [0u8; 6];
        s.read_exact(&mut buf).await.ok()?;
        // TPKT version 3, then an X.224 Connection Confirm
        Some(buf[0] == 3 && buf[1] == 0 && buf[5] & 0xf0 == 0xd0)
    })
    .await;
    matches!(r, Ok(Some(true)))
}

/// Accepts any certificate: VMpire only asks who is there, and sends
/// nothing secret.
#[derive(Debug)]
struct AnyCert(Arc<rustls::crypto::CryptoProvider>);

impl rustls::client::danger::ServerCertVerifier for AnyCert {
    fn verify_server_cert(
        &self,
        _: &rustls::pki_types::CertificateDer<'_>,
        _: &[rustls::pki_types::CertificateDer<'_>],
        _: &rustls::pki_types::ServerName<'_>,
        _: &[u8],
        _: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        m: &[u8],
        c: &rustls::pki_types::CertificateDer<'_>,
        d: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(m, c, d, &self.0.signature_verification_algorithms)
    }
    fn verify_tls13_signature(
        &self,
        m: &[u8],
        c: &rustls::pki_types::CertificateDer<'_>,
        d: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(m, c, d, &self.0.signature_verification_algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

/// A TLS connection, whatever the certificate.
pub async fn tls(addr: IpAddr, port: u16) -> Option<tokio_rustls::client::TlsStream<TcpStream>> {
    let s = connect(addr, port).await?;
    let _ = s.set_nodelay(true);
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .ok()?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AnyCert(provider)))
        .with_no_client_auth();
    let name = rustls::pki_types::ServerName::IpAddress(addr.into());
    timeout(ANSWER, tokio_rustls::TlsConnector::from(Arc::new(config)).connect(name, s)).await.ok()?.ok()
}

/// GET `path` over HTTPS: (status, body), or None if nothing speaks TLS.
async fn https_get(addr: IpAddr, port: u16, path: &str) -> Option<(u16, String)> {
    let mut tls = tls(addr, port).await?;
    let r = timeout(ANSWER, async {
        let host = match addr {
            IpAddr::V6(a) => format!("[{a}]:{port}"),
            a => format!("{a}:{port}"),
        };
        let req = format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: VMpire\r\nConnection: close\r\n\r\n");
        tls.write_all(req.as_bytes()).await.ok()?;
        let mut body = Vec::new();
        let _ = (&mut tls).take(64 * 1024).read_to_end(&mut body).await;
        let text = String::from_utf8_lossy(&body).into_owned();
        let status = text.split_whitespace().nth(1)?.parse().ok()?;
        let body = text.split_once("\r\n\r\n").map(|b| b.1.to_string()).unwrap_or_default();
        Some((status, body))
    })
    .await;
    r.ok().flatten()
}

/// Entanglement's name and version from its /about.json.
pub fn about(body: &str) -> Option<Option<String>> {
    let v: serde_json::Value = serde_json::from_str(body.trim()).ok()?;
    (v.get("name")?.as_str()? == "entanglement").then(|| v.get("version").and_then(|v| v.as_str()).map(String::from))
}

/// What serves HTTPS on the port, if anything.
pub async fn web(addr: IpAddr, port: u16) -> Option<Web> {
    let (status, body) = https_get(addr, port, "/about.json").await?;
    if status == 200
        && let Some(v) = about(&body)
    {
        return Some(Web::Entanglement(v));
    }
    // Entanglement before /about.json: its desktop list
    match https_get(addr, port, "/supported.json").await {
        Some((200, b)) if b.contains("\"desktops\"") || b.contains("\"gnome\"") => Some(Web::Entanglement(None)),
        _ => Some(Web::Other),
    }
}

/// Looks at every address at once.
pub async fn look(addrs: Vec<IpAddr>) -> Vec<Found> {
    let all = addrs.into_iter().map(|addr| async move {
        let (ssh, rdp, web) = tokio::join!(ssh(addr, SSH_PORT), rdp(addr, RDP_PORT), web(addr, ENTANGLEMENT_PORT));
        Found { addr, ssh, rdp, web }
    });
    futures_util::future::join_all(all).await
}

/// A Remote Desktop connection file for the address.
pub fn rdp_file(addr: IpAddr) -> String {
    let host = match addr {
        IpAddr::V6(a) => format!("[{a}]"),
        a => a.to_string(),
    };
    format!(
        "full address:s:{host}:{RDP_PORT}\r\nprompt for credentials:i:1\r\nscreen mode id:i:2\r\n\
         use multimon:i:0\r\ndynamic resolution:i:1\r\nauthentication level:i:2\r\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    async fn listener() -> (TcpListener, u16) {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let p = l.local_addr().unwrap().port();
        (l, p)
    }

    #[tokio::test]
    async fn probes() {
        let lo: IpAddr = "127.0.0.1".parse().unwrap();
        // an SSH server's greeting
        let (l, p) = listener().await;
        tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            s.write_all(b"SSH-2.0-OpenSSH_9.9\r\n").await.unwrap();
            tokio::time::sleep(Duration::from_secs(1)).await;
        });
        assert_eq!(ssh(lo, p).await.as_deref(), Some("SSH-2.0-OpenSSH_9.9"));
        // something else on the port
        let (l, p) = listener().await;
        tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            s.write_all(b"HTTP/1.0 400 Bad\r\n\r\n").await.unwrap();
        });
        assert_eq!(ssh(lo, p).await, None);
        assert!(!rdp(lo, p).await);
        // an RDP server's connection confirm
        let (l, p) = listener().await;
        tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            let mut req = [0u8; 19];
            s.read_exact(&mut req).await.unwrap();
            s.write_all(&[3, 0, 0, 19, 14, 0xd0, 0, 0, 0x12, 0x34, 0, 2, 0, 8, 0, 2, 0, 0, 0]).await.unwrap();
        });
        assert!(rdp(lo, p).await);
        // nothing listening
        let (l, p) = listener().await;
        drop(l);
        assert!(ssh(lo, p).await.is_none() && !rdp(lo, p).await && web(lo, p).await.is_none());
        // about.json
        assert_eq!(about(r#"{"name":"entanglement","version":"0.2.1"}"#), Some(Some("0.2.1".into())));
        assert_eq!(about(r#"{"name":"other"}"#), None);
        assert!(rdp_file("fd00::5".parse().unwrap()).starts_with("full address:s:[fd00::5]:3389\r\n"));
    }
}

#[cfg(test)]
mod live {
    /// Against this host's own services: `cargo test -- --ignored live`.
    #[tokio::test]
    #[ignore]
    async fn live_host() {
        for f in super::look(vec!["127.0.0.1".parse().unwrap()]).await {
            eprintln!("{} ssh={:?} rdp={} web={:?}", f.addr, f.ssh, f.rdp, f.web);
        }
    }
}
