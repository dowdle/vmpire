//! Templates made from disk images (cloud images and other ready-made
//! disks) that are uploaded from the browser or downloaded by VMpire.
//!
//! The image waits, hidden, in the ISO folder (VMpire's own, so the web
//! service can write it there). The helper service then looks at it with
//! `qemu-img` as the tools' account and converts it into a new qcow2 image
//! in a template store; nothing in the file is trusted before that.

use crate::helper::{Helper, Image, Request};
use crate::hv::{Hypervisor, err};
use crate::moves::Stop;
use crate::spec::VmSpec;
use crate::templates::Template;
use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use std::path::Path;
use virt::storage_vol::StorageVol;

/// What staged images' file names start with.
pub const STAGED: &str = ".image-";

/// The formats taken, as qemu-img names them.
pub const FORMATS: [&str; 5] = ["qcow2", "raw", "vmdk", "vpc", "vhdx"];

/// What the formats are called in the pages.
pub const FORMAT_NAMES: &str = "qcow2, raw (.img, .raw), VMDK, VHD and VHDX";

/// The largest disk an image may have.
const MAX_VIRTUAL: u64 = 64 << 40;

/// Room left over when an image is stored.
pub const SPARE: u64 = 1 << 30;

/// A staged image's file name: made by VMpire, never by a user.
pub fn staged_name() -> String {
    format!("{STAGED}{:016x}", rand::random::<u64>())
}

pub fn valid_staged(name: &str) -> bool {
    name.strip_prefix(STAGED).is_some_and(|r| r.len() == 16 && r.chars().all(|c| c.is_ascii_hexdigit()))
}

/// What the helper found an image to be.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Info {
    /// qemu-img's name for its format.
    pub format: String,
    /// The size of its disk.
    pub virtual_size: u64,
    /// What it takes as qcow2.
    pub required: u64,
}

impl Info {
    pub fn label(&self) -> String {
        let f = match self.format.as_str() {
            "vpc" => "VHD",
            "vhdx" => "VHDX",
            "vmdk" => "VMDK",
            f => f,
        };
        format!("{f}, a {} disk", crate::hv::size_label(self.virtual_size))
    }
}

/// Checks what `qemu-img info --output=json` says of the file `file`: one
/// of the formats taken, a disk of a sensible size, and nothing in it that
/// refers to another file (a backing image, a separate data file, VMDK
/// extents elsewhere), which converting would read. Returns the format and
/// the disk's size.
pub fn check_info(json: &str, file: &str) -> Result<(String, u64)> {
    let v: serde_json::Value = serde_json::from_str(json).context("qemu-img did not say what the image is")?;
    let format = v["format"].as_str().unwrap_or_default().to_string();
    if !FORMATS.contains(&format.as_str()) {
        bail!("it is not a disk image VMpire takes ({}; it takes {FORMAT_NAMES}, not compressed)", if format.is_empty() { "unknown" } else { &format });
    }
    if v.get("backing-filename").is_some() || v.get("full-backing-filename").is_some() {
        bail!("the image is based on another image (a backing file); only images that stand alone are taken");
    }
    if v["format-specific"]["data"].get("data-file").is_some() {
        bail!("the image keeps its data in another file; only images that stand alone are taken");
    }
    if v["encrypted"].as_bool() == Some(true) {
        bail!("the image is encrypted");
    }
    // its one child is the file itself, and that has none
    let children = v["children"].as_array().cloned().unwrap_or_default();
    let alone = children.len() == 1
        && children[0]["name"] == "file"
        && children[0]["info"]["format"] == "file"
        && children[0]["info"]["filename"] == file
        && children[0]["info"]["children"].as_array().is_none_or(|c| c.is_empty());
    if !alone {
        bail!("the image refers to other files (such as VMDK extents); only images that stand alone in one file are taken");
    }
    let size = v["virtual-size"].as_u64().unwrap_or(0);
    if size == 0 || size > MAX_VIRTUAL {
        bail!("its disk would be {}: disks may be up to 64 TiB", crate::hv::size_label(size));
    }
    Ok((format, size))
}

/// What a file that qemu-img takes for a raw disk is instead, from its
/// first bytes: a compressed file or an archive (which qemu-img cannot
/// open), or an installation ISO. None: it may well be a disk.
pub fn not_a_disk(head: &[u8]) -> Option<&'static str> {
    let at = |off: usize, magic: &[u8]| head.get(off..off + magic.len()) == Some(magic);
    if at(0, b"\xfd7zXZ\0") {
        Some("an xz-compressed file (.xz): unpack it first, with unxz")
    } else if at(0, b"\x1f\x8b") {
        Some("a gzip-compressed file (.gz): unpack it first, with gunzip")
    } else if at(0, b"\x28\xb5\x2f\xfd") {
        Some("a zstd-compressed file (.zst): unpack it first, with unzstd")
    } else if at(0, b"BZh") {
        Some("a bzip2-compressed file (.bz2): unpack it first, with bunzip2")
    } else if at(0, b"PK\x03\x04") {
        Some("a zip archive: unpack the disk image from it first")
    } else if at(257, b"ustar") {
        Some("a tar archive (such as an .ova or .tar file): unpack the disk image from it first")
    } else if at(0x8001, b"CD001") {
        Some("an ISO image: upload it on the ISO images page, and install from it")
    } else {
        None
    }
}

/// "required" from `qemu-img measure --output=json`.
pub fn measured(json: &str) -> Result<u64> {
    let v: serde_json::Value = serde_json::from_str(json).context("qemu-img did not measure the image")?;
    v["required"].as_u64().ok_or_else(|| anyhow!("qemu-img did not measure the image"))
}

/// A checksum to compare a download with: SHA-256 or SHA-512, in hex.
#[derive(Debug, Clone, PartialEq)]
pub enum Checksum {
    Sha256(String),
    Sha512(String),
}

impl Checksum {
    /// From what was typed: the hex digits, maybe after "SHA256:" or as a
    /// line of a SUMS or CHECKSUM file. Empty: None.
    pub fn parse(s: &str) -> Result<Option<Checksum>> {
        let s = s.trim();
        if s.is_empty() {
            return Ok(None);
        }
        let hex = s
            .split(|c: char| c.is_whitespace() || c == '=' || c == ':' || c == '(' || c == ')')
            .find(|w| (w.len() == 64 || w.len() == 128) && w.chars().all(|c| c.is_ascii_hexdigit()))
            .map(str::to_ascii_lowercase)
            .ok_or_else(|| anyhow!("the checksum should be a SHA-256 (64 hex digits) or SHA-512 (128) one"))?;
        Ok(Some(if hex.len() == 64 { Checksum::Sha256(hex) } else { Checksum::Sha512(hex) }))
    }

    pub fn check(&self, file: &Path, stop: &Stop) -> Result<()> {
        use sha2::Digest;
        use std::io::Read;
        fn digest<D: Digest>(file: &Path, stop: &Stop) -> Result<String> {
            let mut f = std::fs::File::open(file)?;
            let mut d = D::new();
            let mut buf = vec![0; 1 << 20];
            loop {
                stop.check()?;
                let n = f.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                d.update(&buf[..n]);
            }
            Ok(d.finalize().iter().map(|b| format!("{b:02x}")).collect())
        }
        let (got, want, kind) = match self {
            Checksum::Sha256(w) => (digest::<sha2::Sha256>(file, stop)?, w, "SHA-256"),
            Checksum::Sha512(w) => (digest::<sha2::Sha512>(file, stop)?, w, "SHA-512"),
        };
        if &got != want {
            bail!("the download's {kind} checksum is not the one given: it is damaged, or not the file meant");
        }
        Ok(())
    }
}

/// An address VMpire downloads from.
pub fn check_url(url: &str) -> Result<()> {
    let ok = (url.starts_with("https://") || url.starts_with("http://"))
        && url.len() <= 2048
        && !url.chars().any(|c| c.is_control() || c.is_whitespace());
    if !ok {
        bail!("give the image's address, starting with https:// (or http://)");
    }
    Ok(())
}

/// Bytes free where `dir` is.
pub fn free_space(dir: &Path) -> Result<u64> {
    let c = std::ffi::CString::new(dir.as_os_str().as_encoded_bytes())?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: c is a path, s as large as statvfs writes.
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return Err(std::io::Error::last_os_error()).with_context(|| format!("cannot tell how much room {} has", dir.display()));
    }
    Ok(s.f_bavail as u64 * s.f_frsize as u64)
}

/// Waits for a program, or ends it when the job is cancelled. `tick` is
/// called every two seconds.
fn wait(child: &mut std::process::Child, stop: &Stop, tick: &dyn Fn()) -> Result<std::process::ExitStatus> {
    for n in 0u64.. {
        if let Some(s) = child.try_wait()? {
            return Ok(s);
        }
        if let Err(e) = stop.check() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(e);
        }
        if n.is_multiple_of(10) {
            tick();
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    unreachable!()
}

/// The size of what is at `url`, if the server says.
fn remote_size(url: &str, stop: &Stop) -> Option<u64> {
    let mut child = std::process::Command::new("curl")
        .args(["--silent", "--fail", "--location", "--max-redirs", "10", "--proto", "=https,http", "--proto-redir", "=https,http", "--head", "--max-time", "60", "--", url])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    // (headers are far smaller than a pipe holds)
    wait(&mut child, stop, &|| {}).ok()?;
    let o = child.wait_with_output().ok()?;
    // (the last answer's, after redirects)
    String::from_utf8_lossy(&o.stdout)
        .lines()
        .filter_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case("content-length")).and_then(|(_, v)| v.trim().parse().ok()))
        .last()
}

/// Downloads `url` to `to`, at most `max` bytes, following redirects.
/// `progress` is told every few seconds how much is there, and of what
/// size if the server said.
pub fn download(url: &str, to: &Path, max: u64, stop: &Stop, progress: &dyn Fn(u64, Option<u64>)) -> Result<()> {
    check_url(url)?;
    let size = remote_size(url, stop);
    stop.check()?;
    if let Some(s) = size
        && s > max
    {
        bail!("the image is {}, and there is room for {}", crate::hv::size_label(s), crate::hv::size_label(max));
    }
    progress(0, size);
    let mut child = std::process::Command::new("curl")
        .args(["--silent", "--show-error", "--fail", "--location", "--max-redirs", "10", "--proto", "=https,http", "--proto-redir", "=https,http", "--connect-timeout", "60"])
        .args(["--speed-limit", "1024", "--speed-time", "300", "--max-filesize", &max.to_string(), "--output"])
        .arg(to)
        .args(["--", url])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .context("cannot run curl (install it on the host)")?;
    let errors = child.stderr.take().map(|mut e| {
        std::thread::spawn(move || {
            let mut t = String::new();
            let _ = std::io::Read::read_to_string(&mut e, &mut t);
            t
        })
    });
    let status = wait(&mut child, stop, &|| progress(std::fs::metadata(to).map(|m| m.len()).unwrap_or(0), size))?;
    struct Done {
        status: std::process::ExitStatus,
        stderr: Vec<u8>,
    }
    let o = Done { status, stderr: errors.and_then(|t| t.join().ok()).unwrap_or_default().into_bytes() };
    if !o.status.success() {
        let why = String::from_utf8_lossy(&o.stderr).trim().trim_start_matches("curl: ").to_string();
        let why = match o.status.code() {
            Some(63) => format!("the image is larger than the {} there is room for", crate::hv::size_label(max)),
            _ if why.is_empty() => format!("curl ended with the error {}", o.status.code().unwrap_or(-1)),
            _ => why,
        };
        bail!("the download failed: {why}");
    }
    Ok(())
}

/// A template to make from an image.
pub struct NewTemplate {
    pub name: String,
    /// Its hardware; disk_gib is the least its disk is grown to.
    pub spec: VmSpec,
    /// Its VMs are set up by cloud-init.
    pub cloud_init: bool,
    /// The template store it goes to.
    pub templates_pool: String,
    /// Where it came from, for the Templates page.
    pub source: String,
}

impl Hypervisor {
    /// Makes a template from a staged image (in the ISO folder), which is
    /// not removed. `tell` is told how far it is. The template is not
    /// recorded yet: if that fails, `delete_template_images` it. Cancelled,
    /// it ends after what the helper is doing.
    pub fn import_image(&self, helper: &Helper, staged: &str, t: &NewTemplate, stop: &Stop, tell: &dyn Fn(&str, u64)) -> Result<Template> {
        if let Some(why) = helper.missing() {
            bail!("{why}");
        }
        tell("looking at the image", 5);
        let info: Info = serde_json::from_str(&helper.ask(&Request::Inspect { staged: staged.into() }, |_| {})?)?;
        stop.check()?;
        let capacity = info.virtual_size.max(t.spec.disk_gib << 30);
        let target = if t.spec.os == crate::spec::OsKind::Linux { "vda" } else { "sda" };
        let volume = format!("{}-{target}.qcow2", t.name);
        let path = self.with(|c| {
            let pool = Self::pool(c, &t.templates_pool)?;
            let _ = pool.refresh(0);
            if pool.lookup_storage_vol_by_name(&volume).is_ok() {
                bail!("a template image named {volume} already exists");
            }
            let free = pool.info().map_err(err)?.available;
            if info.required + SPARE > free {
                bail!("the image takes {} as qcow2, and its template store has {} free", crate::hv::size_label(info.required), crate::hv::size_label(free));
            }
            // read-only for everyone, as other templates' images (the helper
            // owns it while it converts; a session connection makes 0644)
            let mode = if self.uri().contains("session") { "0644" } else { "0444" };
            let xml = format!(
                "<volume><name>{}</name><capacity unit='bytes'>{capacity}</capacity><allocation>0</allocation>\
                 <target><format type='qcow2'/><permissions><mode>{mode}</mode></permissions></target></volume>",
                crate::spec::esc(&volume)
            );
            let v = StorageVol::create_xml(&pool, &xml, 0).map_err(err).with_context(|| format!("cannot create the template image {volume}"))?;
            v.path().map_err(err)
        })?;
        let r = (|| {
            tell(&format!("converting it ({})", info.label()), 20);
            let into = Image { pool: t.templates_pool.clone(), volume: volume.clone() };
            helper.ask(&Request::Import { staged: staged.into(), into, cloud_init: t.cloud_init }, |s| tell(s, 50))?;
            stop.check()?;
            tell("making the template", 95);
            let xml = with_setup(&t.spec.domain_xml(&path), t.cloud_init);
            let xml = crate::templates::template_xml(&xml, &t.name, &[(target.to_string(), path.clone())])?;
            Ok(Template {
                id: 0,
                name: t.name.clone(),
                os: t.spec.os.slug().into(),
                domain_xml: xml,
                disks: vec![path.clone()],
                source_vm: t.source.clone(),
                created_by: None,
                created_by_id: None,
                created_at: 0,
                note: None,
            })
        })();
        if r.is_err() {
            let _ = self.with(|c| c.lookup_storage_vol_by_path(&path).and_then(|v| v.delete(0)).map_err(err));
        }
        r
    }

    /// Removes a staged image.
    pub fn remove_staged(&self, dir: &Path, name: &str) {
        if valid_staged(name) {
            let _ = std::fs::remove_file(dir.join(name));
        }
    }
}

/// VMpire's metadata of a template whose VMs cloud-init sets up.
pub fn with_setup(domain_xml: &str, cloud_init: bool) -> String {
    if !cloud_init {
        return domain_xml.to_string();
    }
    domain_xml.replacen("</vmpire:os>", "</vmpire:os><vmpire:setup>cloud-init</vmpire:setup>", 1)
}

/// Whether cloud-init sets up the VMs of this template (or this VM).
pub fn uses_cloud_init(domain_xml: &str) -> bool {
    roxmltree::Document::parse(domain_xml).is_ok_and(|d| {
        d.descendants().any(|n| n.tag_name().name() == "setup" && n.tag_name().namespace() == Some("https://github.com/dowdle/vmpire") && n.text() == Some("cloud-init"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(format: &str, extra: &str, child: &str) -> String {
        format!(
            r#"{{"children": [{child}], "virtual-size": 5368709120, "filename": "/i/.image-x", "format": "{format}", "actual-size": 6000 {extra}}}"#
        )
    }
    const FILE: &str = r#"{"name": "file", "info": {"children": [], "virtual-size": 6000, "filename": "/i/.image-x", "format": "file"}}"#;

    #[test]
    fn what_is_taken() {
        assert_eq!(check_info(&info("qcow2", "", FILE), "/i/.image-x").unwrap(), ("qcow2".into(), 5 << 30));
        for f in ["raw", "vmdk", "vpc", "vhdx"] {
            assert!(check_info(&info(f, "", FILE), "/i/.image-x").is_ok(), "{f}");
        }
        assert!(check_info(&info("qed", "", FILE), "/i/.image-x").is_err(), "other formats");
        assert!(check_info(&info("qcow2", r#", "backing-filename": "/etc/shadow""#, FILE), "/i/.image-x").is_err(), "a backing file");
        let data = r#", "format-specific": {"type": "qcow2", "data": {"data-file": "/dev/sda"}}"#;
        assert!(check_info(&info("qcow2", data, FILE), "/i/.image-x").is_err(), "a data file");
        let extent = r#"{"name": "extents.0", "info": {"children": [], "filename": "/root/x", "format": "file"}}"#;
        assert!(check_info(&info("vmdk", "", &format!("{extent}, {FILE}")), "/i/.image-x").is_err(), "VMDK extents");
        assert!(check_info(&info("qcow2", "", FILE), "/i/.image-y").is_err(), "another file");
        assert!(check_info(&info("qcow2", r#", "encrypted": true"#, FILE), "/i/.image-x").is_err());
        assert!(check_info("{", "/i/.image-x").is_err());
        assert_eq!(measured(r#"{"bitmaps": 0, "required": 808189952, "fully-allocated": 5369757696}"#).unwrap(), 808189952);
    }

    #[test]
    fn not_disks() {
        let mut tar = vec![0u8; 512];
        tar[257..262].copy_from_slice(b"ustar");
        let mut iso = vec![0u8; 0x8010];
        iso[0x8001..0x8006].copy_from_slice(b"CD001");
        for (h, what) in [(&b"\xfd7zXZ\0rest"[..], "xz"), (b"\x1f\x8b\x08", "gzip"), (b"PK\x03\x04", "zip"), (&tar, "tar"), (&iso, "ISO")] {
            assert!(not_a_disk(h).is_some_and(|w| w.contains(what)), "{what}");
        }
        assert_eq!(not_a_disk(&[0u8; 1024]), None);
        assert_eq!(not_a_disk(b""), None);
    }

    #[test]
    fn cancelled_programs() {
        let stop = Stop::new("x", "x");
        let run = |secs: &str| std::process::Command::new("sleep").arg(secs).spawn().unwrap();
        assert!(wait(&mut run("0"), &stop, &|| {}).unwrap().success());
        assert!(wait(&mut run("60"), &stop, &|| {
            // (as if someone had clicked Cancel)
            stop.cancel_now()
        }).is_err());
    }

    #[test]
    fn staged_names() {
        let n = staged_name();
        assert!(valid_staged(&n), "{n}");
        assert!(!valid_staged(".image-../../etc"));
        assert!(!valid_staged("x.iso"));
    }

    #[test]
    fn checksums() {
        let h = "a".repeat(64);
        assert_eq!(Checksum::parse(&h).unwrap(), Some(Checksum::Sha256(h.clone())));
        assert_eq!(Checksum::parse(&format!("SHA256 (Fedora.qcow2) = {}", h.to_uppercase())).unwrap(), Some(Checksum::Sha256(h.clone())));
        assert_eq!(Checksum::parse(&format!("{}  debian.qcow2", "b".repeat(128))).unwrap(), Some(Checksum::Sha512("b".repeat(128))));
        assert_eq!(Checksum::parse("  ").unwrap(), None);
        assert!(Checksum::parse("abc").is_err());
        let dir = std::env::temp_dir().join(format!("vmpire-sum-{}", std::process::id()));
        std::fs::write(&dir, b"hello\n").unwrap();
        let good = Checksum::Sha256("5891b5b522d5df086d0ff0b110fbd9d21bb4fc7163af34d08286a2e846f6be03".into());
        good.check(&dir, &Stop::new("x", "x")).unwrap();
        assert!(Checksum::Sha256(h).check(&dir, &Stop::new("x", "x")).is_err());
        std::fs::remove_file(dir).unwrap();
    }

    #[test]
    fn cloud_init_mark() {
        let x = "<domain><metadata><vmpire:vm xmlns:vmpire='https://github.com/dowdle/vmpire'><vmpire:os>linux</vmpire:os></vmpire:vm></metadata></domain>";
        assert!(!uses_cloud_init(x));
        assert!(uses_cloud_init(&with_setup(x, true)));
        assert_eq!(with_setup(x, false), x);
        assert!(check_url("https://example.org/a.qcow2").is_ok());
        assert!(check_url("file:///etc/shadow").is_err());
        assert!(check_url("https://a b").is_err());
    }
}
