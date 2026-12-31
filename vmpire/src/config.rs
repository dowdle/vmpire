//! The configuration file: `key = value` lines, `#` comments.

use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct Config {
    /// Address the web service listens on.
    pub listen: String,
    /// HTTPS port.
    pub port: u16,
    /// Ports for VMs' desktops through this host, one for each VM whose
    /// desktop is opened; None: turned off.
    pub desktop_ports: Option<std::ops::RangeInclusive<u16>>,
    /// libvirt connection URI.
    pub libvirt_uri: String,
    /// Where VMpire keeps its database and generated certificate.
    pub state_dir: PathBuf,
    /// How long the activity log keeps its entries.
    pub log_days: u32,
    /// Who monthly reports are mailed to; None: to nobody.
    pub report_to: Option<String>,
    /// The sender; None: vmpire at this host.
    pub report_from: Option<String>,
    /// Attach the month's log to its report.
    pub report_log: bool,
    /// The mail server, HOST:PORT.
    pub mail_server: String,
    /// qcow2 disk images (a libvirt storage pool VMpire manages). Under
    /// /var/lib/libvirt/images by default, where QEMU can reach them and
    /// SELinux already labels files for VMs.
    pub images_dir: PathBuf,
    /// Installation ISO files (a second storage pool).
    pub iso_dir: PathBuf,
    /// Templates' read-only base images (a third storage pool).
    pub templates_dir: PathBuf,
    /// The system's noVNC, for the console.
    pub novnc_dir: PathBuf,
    /// Where the helper service listens (systemd's socket unit says the same).
    pub helper_socket: PathBuf,
    /// People may log in with their account on the host, by the rules of
    /// this PAM service; None: only with VMpire's own passwords.
    pub host_logins: Option<String>,
    /// Where vmpire-login listens.
    pub login_socket: PathBuf,
    /// Whether people logged in to the host can list their VMs (my-vms).
    pub my_vms: bool,
    /// Where my-vms asks.
    pub my_vms_socket: PathBuf,
    /// A line my-vms shows after the list.
    pub my_vms_text: Option<String>,
    /// Whom its ssh commands log in as; None: as in the VM's guest settings.
    pub my_vms_user: Option<crate::myvms::LoginAs>,
    /// A certificate and key to use instead of the self-signed one (PEM).
    pub certificate: Option<PathBuf>,
    pub key: Option<PathBuf>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            listen: "::".into(),
            port: 9443,
            desktop_ports: Some(9500..=9599),
            libvirt_uri: "qemu:///system".into(),
            state_dir: "/var/lib/vmpire".into(),
            log_days: 90,
            report_to: None,
            report_from: None,
            report_log: false,
            mail_server: "localhost:25".into(),
            images_dir: "/var/lib/libvirt/images/vmpire".into(),
            iso_dir: "/var/lib/libvirt/images/vmpire-iso".into(),
            templates_dir: "/var/lib/libvirt/images/vmpire-templates".into(),
            novnc_dir: "/usr/share/novnc".into(),
            helper_socket: crate::helper::SOCKET.into(),
            host_logins: None,
            login_socket: crate::host::SOCKET.into(),
            my_vms: true,
            my_vms_socket: crate::myvms::SOCKET.into(),
            my_vms_text: None,
            my_vms_user: None,
            certificate: None,
            key: None,
        }
    }
}

impl Config {
    /// Reads the file; a missing file gives the defaults.
    pub fn load(path: &Path) -> Result<Config> {
        match std::fs::read_to_string(path) {
            Ok(text) => Config::parse(&text).with_context(|| format!("in {}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
            Err(e) => Err(e).with_context(|| format!("cannot read {}", path.display())),
        }
    }

    pub fn parse(text: &str) -> Result<Config> {
        let mut c = Config::default();
        for (n, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                bail!("line {}: expected key = value", n + 1);
            };
            let (k, v) = (k.trim(), v.trim());
            match k {
                "listen" => c.listen = v.into(),
                "port" => c.port = v.parse().with_context(|| format!("line {}: bad port", n + 1))?,
                "desktop_ports" => {
                    c.desktop_ports = match v {
                        "off" => None,
                        v => {
                            let r = v.split_once('-').and_then(|(a, b)| Some(a.trim().parse().ok()?..=b.trim().parse::<u16>().ok()?));
                            let ok = r.filter(|r| *r.start() >= 1024 && !r.is_empty());
                            Some(ok.with_context(|| format!("line {}: desktop_ports is a range such as 9500-9599, from 1024, or off", n + 1))?)
                        }
                    }
                }
                "libvirt_uri" => c.libvirt_uri = v.into(),
                "state_dir" => c.state_dir = v.into(),
                "log_days" => {
                    let days = v.parse().ok().filter(|d| (1..=3650).contains(d));
                    c.log_days = days.with_context(|| format!("line {}: log_days is a number of days, 1 to 3650", n + 1))?
                }
                "report_to" | "report_from" => {
                    let off = v == "off" && k == "report_to";
                    if !off && (!crate::mail::valid_address(v) || (k == "report_from" && !v.contains('@'))) {
                        bail!("line {}: {k} is one mail address{}", n + 1, if k == "report_to" { ", a user's name on this host such as root, or off" } else { "" });
                    }
                    *(if k == "report_to" { &mut c.report_to } else { &mut c.report_from }) = (!off).then(|| v.to_string());
                }
                "report_log" => {
                    c.report_log = match v {
                        "yes" => true,
                        "no" => false,
                        _ => bail!("line {}: report_log is yes or no", n + 1),
                    }
                }
                "mail_server" => {
                    let port = v.rsplit_once(':').filter(|(h, _)| !h.contains(':') || h.ends_with(']')).map(|(_, p)| p);
                    if v.is_empty() || v.contains(char::is_whitespace) || port.is_some_and(|p| p.parse::<u16>().is_err()) {
                        bail!("line {}: mail_server is a host, or HOST:PORT", n + 1);
                    }
                    // (an IPv6 address alone needs brackets before a port)
                    c.mail_server = match port {
                        Some(_) => v.into(),
                        None if v.contains(':') && !v.starts_with('[') => format!("[{v}]:25"),
                        None => format!("{v}:25"),
                    }
                }
                "images_dir" => c.images_dir = v.into(),
                "iso_dir" => c.iso_dir = v.into(),
                "templates_dir" => c.templates_dir = v.into(),
                "novnc_dir" => c.novnc_dir = v.into(),
                "helper_socket" => c.helper_socket = v.into(),
                "login_socket" => c.login_socket = v.into(),
                "host_logins" => {
                    c.host_logins = match v {
                        "no" | "off" => None,
                        "yes" | "on" => Some(crate::host::SERVICE.into()),
                        v if crate::host::valid_service(v) => Some(v.into()),
                        _ => bail!("line {}: host_logins is yes, no, or the name of a PAM service such as sshd", n + 1),
                    }
                }
                "my_vms" => {
                    c.my_vms = match v {
                        "yes" => true,
                        "no" => false,
                        _ => bail!("line {}: my_vms is yes or no", n + 1),
                    }
                }
                "my_vms_socket" => c.my_vms_socket = v.into(),
                "my_vms_text" => c.my_vms_text = Some(v.to_string()).filter(|v| !v.is_empty()),
                "my_vms_user" => {
                    let u = crate::myvms::LoginAs::parse(v);
                    c.my_vms_user = Some(u.with_context(|| format!("line {}: my_vms_user is a user's name in the VMs, such as root, or own", n + 1))?)
                }
                "certificate" => c.certificate = Some(v.into()),
                "key" => c.key = Some(v.into()),
                _ => bail!("line {}: unknown setting {k}", n + 1),
            }
        }
        if c.certificate.is_some() != c.key.is_some() {
            bail!("certificate and key go together");
        }
        if c.desktop_ports.as_ref().is_some_and(|r| r.contains(&c.port)) {
            // (a port chosen before desktop_ports existed must keep working)
            if text.lines().any(|l| l.trim_start().starts_with("desktop_ports")) {
                bail!("desktop_ports must not include VMpire's own port, {}", c.port);
            }
            eprintln!("vmpired: VMpire's port {} is among the default ports for desktops: they are off; set desktop_ports to turn them on", c.port);
            c.desktop_ports = None;
        }
        Ok(c)
    }

    /// Where and how monthly reports are mailed from `host`.
    pub fn post(&self, host: &str) -> Option<crate::report::Post> {
        Some(crate::report::Post {
            to: self.report_to.clone()?,
            from: self.report_from.clone().unwrap_or_else(|| format!("vmpire@{host}")),
            server: self.mail_server.clone(),
            log: self.report_log,
        })
    }

    pub fn images(&self) -> PathBuf {
        self.images_dir.clone()
    }

    pub fn isos(&self) -> PathBuf {
        self.iso_dir.clone()
    }

    pub fn database(&self) -> PathBuf {
        self.state_dir.join("vmpire.db")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses() {
        let c = Config::parse("# hi\nport = 8000\nlibvirt_uri = test:///default\n").unwrap();
        assert_eq!(c.port, 8000);
        assert_eq!(c.libvirt_uri, "test:///default");
        assert!(Config::parse("bogus = 1").is_err());
        assert_eq!(c.host_logins, None);
        assert_eq!(Config::parse("host_logins = yes").unwrap().host_logins.as_deref(), Some("vmpire"));
        assert_eq!(Config::parse("host_logins = sshd").unwrap().host_logins.as_deref(), Some("sshd"));
        assert!(Config::parse("host_logins = ../x").is_err());
        assert!(c.my_vms && c.my_vms_text.is_none() && c.my_vms_user.is_none());
        let m = Config::parse("my_vms = no\nmy_vms_text = Help: x = y\nmy_vms_user = root").unwrap();
        assert!(!m.my_vms && m.my_vms_text.as_deref() == Some("Help: x = y"));
        assert_eq!(m.my_vms_user, Some(crate::myvms::LoginAs::User("root".into())));
        assert_eq!(Config::parse("my_vms_user = own").unwrap().my_vms_user, Some(crate::myvms::LoginAs::Own));
        assert!(Config::parse("my_vms_user = -x").is_err() && Config::parse("my_vms = 1").is_err());
        assert!(Config::parse("certificate = /a").is_err());
        assert_eq!(c.desktop_ports, Some(9500..=9599));
        assert_eq!(Config::parse("desktop_ports = 9700 - 9710").unwrap().desktop_ports, Some(9700..=9710));
        assert_eq!(Config::parse("desktop_ports = off").unwrap().desktop_ports, None);
        assert_eq!(Config::parse("port = 9550").unwrap().desktop_ports, None);
        assert!(c.post("h").is_none());
        let c = Config::parse("report_to = root\nmail_server = mail.example.org\nreport_log = yes").unwrap();
        let p = c.post("h.example").unwrap();
        assert_eq!((p.to.as_str(), p.from.as_str(), p.server.as_str(), p.log), ("root", "vmpire@h.example", "mail.example.org:25", true));
        assert_eq!(Config::parse("mail_server = ::1").unwrap().mail_server, "[::1]:25");
        assert_eq!(Config::parse("mail_server = [::1]:2525").unwrap().mail_server, "[::1]:2525");
        assert!(Config::parse("report_to = off").unwrap().report_to.is_none());
        for bad in ["report_to = a, b", "report_to = ", "report_from = root", "report_log = maybe", "mail_server = x:y"] {
            assert!(Config::parse(bad).is_err(), "{bad}");
        }
        assert!(Config::parse("port = 9550\ndesktop_ports = 9500-9599").is_err());
        for bad in ["9500", "80-90", "9600-9500", "9400-9500", "a-b"] {
            assert!(Config::parse(&format!("desktop_ports = {bad}")).is_err(), "{bad}");
        }
    }
}
