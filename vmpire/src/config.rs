//! The configuration file: `key = value` lines, `#` comments.

use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct Config {
    /// Address the web service listens on.
    pub listen: String,
    /// HTTPS port.
    pub port: u16,
    /// libvirt connection URI.
    pub libvirt_uri: String,
    /// Where VMpire keeps its database and generated certificate.
    pub state_dir: PathBuf,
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
    /// A certificate and key to use instead of the self-signed one (PEM).
    pub certificate: Option<PathBuf>,
    pub key: Option<PathBuf>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            listen: "::".into(),
            port: 9443,
            libvirt_uri: "qemu:///system".into(),
            state_dir: "/var/lib/vmpire".into(),
            images_dir: "/var/lib/libvirt/images/vmpire".into(),
            iso_dir: "/var/lib/libvirt/images/vmpire-iso".into(),
            templates_dir: "/var/lib/libvirt/images/vmpire-templates".into(),
            novnc_dir: "/usr/share/novnc".into(),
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
                "libvirt_uri" => c.libvirt_uri = v.into(),
                "state_dir" => c.state_dir = v.into(),
                "images_dir" => c.images_dir = v.into(),
                "iso_dir" => c.iso_dir = v.into(),
                "templates_dir" => c.templates_dir = v.into(),
                "novnc_dir" => c.novnc_dir = v.into(),
                "certificate" => c.certificate = Some(v.into()),
                "key" => c.key = Some(v.into()),
                _ => bail!("line {}: unknown setting {k}", n + 1),
            }
        }
        if c.certificate.is_some() != c.key.is_some() {
            bail!("certificate and key go together");
        }
        Ok(c)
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
        assert!(Config::parse("certificate = /a").is_err());
    }
}
