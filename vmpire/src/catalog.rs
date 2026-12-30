// SPDX-License-Identifier: GPL-3.0-or-later
//! Where to get the cloud images of the common distributions: the list on
//! the Import a disk image page (the list of installer ISOs, on the ISO
//! images page, is made the same way, in `isocatalog`). It is built in, and an administrator can
//! have VMpire look on the distributions' download servers for the newest
//! release of each (Check for newer images). What it finds is kept in
//! `cloud-images.json` in the state folder.
//!
//! The servers are read as directory listings and checksum files, which
//! are not made for programs: anything taken from them is checked to be a
//! plain file or folder name before it becomes part of an address, and a
//! distribution that cannot be read keeps what was known before.

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// A distribution's newest cloud image, or its newest ready-made image
/// without cloud-init, where it has one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Image {
    /// Its key in the list, such as "debian".
    pub key: String,
    /// Such as "Debian 13".
    pub release: String,
    /// The build or date of the image, where the server says.
    #[serde(default)]
    pub build: String,
    /// The image's address.
    pub url: String,
    /// The address of the checksum file that names it.
    pub sums: String,
    /// The distribution's page about its cloud images.
    pub page: String,
    /// A name for a template made from it.
    pub template: String,
    /// It has cloud-init. (Lists kept by 0.8.0-0.7.test or before have only
    /// such images, and do not say.)
    #[serde(default = "yes")]
    pub cloud_init: bool,
}

fn yes() -> bool {
    true
}

impl Image {
    /// Which of the list it is: a distribution may have one of each kind.
    pub fn id(&self) -> String {
        if self.cloud_init { self.key.clone() } else { format!("{}-plain", self.key) }
    }
    /// Such as "Debian 13 without cloud-init".
    pub fn label(&self) -> String {
        if self.cloud_init { self.release.clone() } else { format!("{} without cloud-init", self.release) }
    }
    /// What to know about it.
    pub fn note(&self) -> &'static str {
        about(self.file())
    }
    /// The image's file name.
    pub fn file(&self) -> &str {
        self.url.rsplit('/').next().unwrap_or(&self.url)
    }
    pub fn sums_file(&self) -> &str {
        self.sums.rsplit('/').next().unwrap_or(&self.sums)
    }
}

/// What is good to know about an image of the list, by its file's name:
/// who can log in, what is missing, what it does by itself. (As found in
/// the images, December 2026.) Empty for others, such as a VM's name.
pub fn about(file: &str) -> &'static str {
    if !file.ends_with(".qcow2") && !file.ends_with(".img") {
        return "";
    }
    let is = |start: &str, part: &str| file.starts_with(start) && file.contains(part);
    if is("debian-", "-nocloud-") {
        "Only root, and no SSH server or guest agent. Set a password for root when making a VM; without one, it asks its setup questions on the console at the first start."
    } else if is("Fedora-Server-Guest-", "") {
        "Fedora Server, with SSH, a firewall, Cockpit and the guest agent. Asks for a user and password on the console at the first start. Grows its last partition at every start, but not the file system."
    } else if is("debian-", "-generic") {
        "SSH takes only keys unless allowed. No guest agent: add qemu-guest-agent to the packages."
    } else if file.contains("-server-cloudimg-") {
        "SSH takes only keys unless allowed. No guest agent: add qemu-guest-agent to the packages. Has snap."
    } else if is("Fedora-Cloud-Base-Generic-", "") {
        "SSH takes only keys unless allowed. Has the guest agent. No firewall. The file system is Btrfs."
    } else if is("AlmaLinux-", "-GenericCloud-") || is("Rocky-", "-GenericCloud-") || is("CentOS-Stream-GenericCloud-", "") {
        "SSH takes only keys unless allowed. Has the guest agent. No firewall."
    } else {
        ""
    }
}

/// An entry of a list, which belongs to a distribution.
pub trait Entry: Clone + Serialize + serde::de::DeserializeOwned {
    fn distro(&self) -> &str;
}

impl Entry for Image {
    fn distro(&self) -> &str {
        &self.key
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(bound = "T: Entry")]
pub struct Catalog<T = Image> {
    /// When the servers were last looked at (Unix time); None: the list
    /// built into this version.
    pub checked: Option<i64>,
    pub images: Vec<T>,
    /// What could not be checked the last time, one line each.
    #[serde(default)]
    pub problems: Vec<String>,
}

const FILE: &str = "cloud-images.json";

/// The distributions, in the order shown, with their pages.
const DISTROS: [(&str, &str, &str); 6] = [
    ("fedora", "Fedora", "https://fedoraproject.org/cloud/download"),
    ("debian", "Debian", "https://cloud.debian.org/images/cloud/"),
    ("ubuntu", "Ubuntu", "https://cloud-images.ubuntu.com/"),
    ("almalinux", "AlmaLinux", "https://almalinux.org/get-almalinux/"),
    ("rocky", "Rocky Linux", "https://rockylinux.org/download"),
    ("centos", "CentOS Stream", "https://www.centos.org/download/"),
];

const FEDORA_SERVER_PAGE: &str = "https://docs.fedoraproject.org/en-US/fedora-server/virtualization/vm-install-diskimg-fedoraserver/";

fn page(key: &str) -> String {
    DISTROS.iter().find(|d| d.0 == key).map(|d| d.2).unwrap_or_default().to_string()
}

/// The list as it was when this version was made (checked December 2026).
pub fn built_in() -> Catalog {
    let i = |key: &str, release: &str, build: &str, url: &str, sums: &str, template: &str| Image {
        key: key.into(),
        release: release.into(),
        build: build.into(),
        url: url.into(),
        sums: sums.into(),
        page: page(key),
        template: template.into(),
        cloud_init: true,
    };
    let plain = |i: Image, page: &str| Image { cloud_init: false, page: page.into(), ..i };
    Catalog {
        checked: None,
        problems: vec![],
        images: vec![
            i(
                "fedora",
                "Fedora 45",
                "1.4",
                "https://download.fedoraproject.org/pub/fedora/linux/releases/45/Cloud/x86_64/images/Fedora-Cloud-Base-Generic-45-1.4.x86_64.qcow2",
                "https://dl.fedoraproject.org/pub/fedora/linux/releases/45/Cloud/x86_64/images/Fedora-Cloud-45-1.4-x86_64-CHECKSUM",
                "fedora-45-cloud",
            ),
            plain(
                i(
                    "fedora",
                    "Fedora 45",
                    "1.4",
                    "https://download.fedoraproject.org/pub/fedora/linux/releases/45/Server/x86_64/images/Fedora-Server-Guest-Generic-45-1.4.x86_64.qcow2",
                    "https://dl.fedoraproject.org/pub/fedora/linux/releases/45/Server/x86_64/images/Fedora-Server-45-1.4-x86_64-CHECKSUM",
                    "fedora-45-server",
                ),
                FEDORA_SERVER_PAGE,
            ),
            i(
                "debian",
                "Debian 13",
                "",
                "https://cloud.debian.org/images/cloud/trixie/latest/debian-13-generic-amd64.qcow2",
                "https://cloud.debian.org/images/cloud/trixie/latest/SHA512SUMS",
                "debian-13-cloud",
            ),
            plain(
                i(
                    "debian",
                    "Debian 13",
                    "",
                    "https://cloud.debian.org/images/cloud/trixie/latest/debian-13-nocloud-amd64.qcow2",
                    "https://cloud.debian.org/images/cloud/trixie/latest/SHA512SUMS",
                    "debian-13-plain",
                ),
                &page("debian"),
            ),
            i(
                "ubuntu",
                "Ubuntu 26.04 LTS",
                "20261212",
                "https://cloud-images.ubuntu.com/resolute/current/resolute-server-cloudimg-amd64.img",
                "https://cloud-images.ubuntu.com/resolute/current/SHA256SUMS",
                "ubuntu-26.04-cloud",
            ),
            i(
                "almalinux",
                "AlmaLinux 10",
                "10.3-20261207.0",
                "https://repo.almalinux.org/almalinux/10/cloud/x86_64/images/AlmaLinux-10-GenericCloud-latest.x86_64.qcow2",
                "https://repo.almalinux.org/almalinux/10/cloud/x86_64/images/CHECKSUM",
                "almalinux-10-cloud",
            ),
            i(
                "rocky",
                "Rocky Linux 10",
                "10.3-20261112.0",
                "https://dl.rockylinux.org/pub/rocky/10/images/x86_64/Rocky-10-GenericCloud-Base.latest.x86_64.qcow2",
                "https://dl.rockylinux.org/pub/rocky/10/images/x86_64/Rocky-10-GenericCloud-Base.latest.x86_64.qcow2.CHECKSUM",
                "rocky-10-cloud",
            ),
            i(
                "centos",
                "CentOS Stream 10",
                "20261215.0",
                "https://cloud.centos.org/centos/10-stream/x86_64/images/CentOS-Stream-GenericCloud-10-latest.x86_64.qcow2",
                "https://cloud.centos.org/centos/10-stream/x86_64/images/CentOS-Stream-GenericCloud-10-latest.x86_64.qcow2.SHA256SUM",
                "centos-stream-10-cloud",
            ),
        ],
    }
}

fn path(state_dir: &Path) -> PathBuf {
    state_dir.join(FILE)
}

/// A list: the last one found, or the built-in one. A distribution the
/// file does not have (one added in a later version) comes from the
/// built-in list; one this version does not list is left out. `order`
/// is the distributions' keys, in the order shown.
pub(crate) fn load_list<T: Entry>(file: &Path, built: Catalog<T>, order: &[&str]) -> Catalog<T> {
    let mut c = std::fs::read(file)
        .ok()
        .and_then(|b| serde_json::from_slice::<Catalog<T>>(&b).ok())
        .unwrap_or_else(|| built.clone());
    c.images.retain(|i| order.contains(&i.distro()));
    for d in order {
        if !c.images.iter().any(|i| i.distro() == *d) {
            c.images.extend(built.images.iter().filter(|b| b.distro() == *d).cloned());
        }
    }
    c.images.sort_by_key(|i| order.iter().position(|d| *d == i.distro()));
    c
}

/// Looks on the servers for each distribution's newest entries, with
/// `find`, and keeps what it found. One that cannot be read keeps what was
/// known, and is named in the list's problems. `distros`: keys and names.
pub(crate) fn refresh_list<T: Entry>(
    file: &Path,
    built: Catalog<T>,
    distros: &[(&str, &str)],
    find: impl Fn(&str) -> Result<Vec<T>>,
    now: i64,
) -> Result<Catalog<T>> {
    let order: Vec<&str> = distros.iter().map(|d| d.0).collect();
    let mut c = load_list(file, built, &order);
    let mut problems = vec![];
    for (key, name) in distros {
        match find(key) {
            Ok(new) if !new.is_empty() => {
                let at = c.images.iter().position(|i| i.distro() == *key).unwrap_or(c.images.len());
                c.images.retain(|i| i.distro() != *key);
                let at = at.min(c.images.len());
                c.images.splice(at..at, new);
            }
            Ok(_) => problems.push(format!("{name}: found nothing")),
            Err(e) => problems.push(format!("{name}: {e:#}")),
        }
    }
    c.checked = Some(now);
    c.problems = problems;
    let tmp = file.with_extension("json.new");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&c)?).with_context(|| format!("cannot write {}", tmp.display()))?;
    std::fs::rename(&tmp, file).with_context(|| format!("cannot write {}", file.display()))?;
    Ok(c)
}

fn keys() -> Vec<&'static str> {
    DISTROS.iter().map(|d| d.0).collect()
}

/// The list of cloud images: the last one found, or the built-in one.
pub fn load(state_dir: &Path) -> Catalog {
    let mut c = load_list(&path(state_dir), built_in(), &keys());
    // A list kept by 0.7.1 or before has Debian's genericcloud image; the
    // generic one is beside it, in the same checksum file.
    for i in c.images.iter_mut().filter(|i| i.key == "debian") {
        i.url = i.url.replace("-genericcloud-", "-generic-");
    }
    // A list kept by 0.8.0-0.7.test or before has none without cloud-init.
    for b in built_in().images.into_iter().filter(|b| !b.cloud_init) {
        if !c.images.iter().any(|i| i.id() == b.id()) {
            let at = c.images.iter().rposition(|i| i.key == b.key).map_or(c.images.len(), |n| n + 1);
            c.images.insert(at, b);
        }
    }
    c
}

/// Looks on the servers for the newest image of each distribution, and
/// keeps what it found. Ones that cannot be read keep what was known.
pub fn refresh(state_dir: &Path, now: i64) -> Result<Catalog> {
    let distros: Vec<(&str, &str)> = DISTROS.iter().map(|d| (d.0, d.1)).collect();
    refresh_list(&path(state_dir), built_in(), &distros, find, now)
}

fn find(key: &str) -> Result<Vec<Image>> {
    match key {
        "fedora" => Ok(vec![fedora()?, fedora_server()?]),
        "debian" => debian(),
        "ubuntu" => Ok(vec![ubuntu()?]),
        "almalinux" => Ok(vec![almalinux()?]),
        "rocky" => Ok(vec![rocky()?]),
        "centos" => Ok(vec![centos()?]),
        _ => bail!("unknown"),
    }
}

/// The most read from one address: listings and checksum files are small.
const MAX_TEXT: u64 = 4 << 20;

/// A page or file as text, with curl, as downloads are made.
pub fn fetch(url: &str) -> Result<String> {
    crate::images::check_url(url)?;
    let o = std::process::Command::new("curl")
        .args(["--silent", "--show-error", "--fail", "--location", "--max-redirs", "10", "--proto", "=https", "--proto-redir", "=https"])
        .args(["--connect-timeout", "20", "--max-time", "60", "--max-filesize", &MAX_TEXT.to_string()])
        .args(["--", url])
        .stdin(std::process::Stdio::null())
        .output()
        .context("cannot run curl (install it on the host)")?;
    if !o.status.success() {
        let why = String::from_utf8_lossy(&o.stderr).trim().trim_start_matches("curl: ").to_string();
        bail!("cannot read {url}: {}", if why.is_empty() { format!("curl ended with the error {}", o.status.code().unwrap_or(-1)) } else { why });
    }
    if o.stdout.len() as u64 > MAX_TEXT {
        bail!("{url} is larger than expected");
    }
    Ok(String::from_utf8_lossy(&o.stdout).into_owned())
}

/// A plain file or folder name, safe to put in an address.
pub(crate) fn plain(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 200
        && !s.starts_with('.')
        && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+'))
}

/// The names a directory listing links to, in the folder itself: files,
/// and folders with their trailing '/'.
pub fn listing(html: &str) -> Vec<String> {
    let mut out = vec![];
    for part in html.split("href=\"").skip(1) {
        let Some(end) = part.find('"') else { continue };
        let link = &part[..end];
        let name = link.strip_suffix('/').unwrap_or(link);
        if plain(name) && !out.iter().any(|o: &String| o == link) {
            out.push(link.to_string());
        }
    }
    out
}

/// Folders of a listing whose names are whole numbers, highest first.
pub(crate) fn numbered(html: &str, suffix: &str) -> Vec<u32> {
    let mut v: Vec<u32> = listing(html)
        .iter()
        .filter_map(|l| l.strip_suffix('/')?.strip_suffix(suffix)?.parse().ok())
        .collect();
    v.sort_unstable_by(|a, b| b.cmp(a));
    v.dedup();
    v
}

/// Whether a checksum file has a line for `file`.
pub(crate) fn names(sums: &str, file: &str) -> bool {
    checksum_line(sums, file).is_some()
}

/// The line of a checksum file for `file`, in any of the usual forms:
/// `HASH  file`, `HASH *file` or `SHA256 (file) = HASH`.
pub fn checksum_line<'a>(sums: &'a str, file: &str) -> Option<&'a str> {
    sums.lines().filter(|l| !l.trim_start().starts_with('#')).find(|l| {
        l.split(|c: char| c.is_whitespace() || c == '(' || c == ')')
            .map(|w| w.trim_start_matches('*'))
            .any(|w| w == file)
    })
}

/// The checksum of `file` in a checksum file.
pub fn checksum_for(sums: &str, file: &str) -> Result<crate::images::Checksum> {
    let line = checksum_line(sums, file).ok_or_else(|| anyhow!("the checksum file has no line for {file}"))?;
    crate::images::Checksum::parse(line)?.ok_or_else(|| anyhow!("the checksum file's line for {file} has no checksum"))
}

fn image(key: &str, release: String, build: String, url: String, sums: String, template: String) -> Image {
    Image { key: key.into(), release, build, url, sums, page: page(key), template, cloud_init: true }
}

/// Fedora: the highest release with Cloud Base Generic images.
fn fedora() -> Result<Image> {
    let (n, build, url, sums) = fedora_image("Cloud", "Fedora-Cloud-Base-Generic", "Fedora-Cloud")?;
    Ok(image("fedora", format!("Fedora {n}"), build, url, sums, format!("fedora-{n}-cloud")))
}

/// Fedora Server's image for VMs, which has no cloud-init.
fn fedora_server() -> Result<Image> {
    let (n, build, url, sums) = fedora_image("Server", "Fedora-Server-Guest-Generic", "Fedora-Server")?;
    let i = image("fedora", format!("Fedora {n}"), build, url, sums, format!("fedora-{n}-server"));
    Ok(Image { cloud_init: false, page: FEDORA_SERVER_PAGE.into(), ..i })
}

/// The release, build, address and checksum file of an edition's image.
fn fedora_image(edition: &str, name: &str, sums_name: &str) -> Result<(u32, String, String, String)> {
    let base = "https://dl.fedoraproject.org/pub/fedora/linux/releases/";
    for n in numbered(&fetch(base)?, "").into_iter().take(3) {
        let dir = format!("{base}{n}/{edition}/x86_64/images/");
        let Ok(list) = fetch(&dir) else { continue };
        let files = listing(&list);
        let prefix = format!("{name}-{n}-");
        let Some(file) = files.iter().filter(|f| f.starts_with(&prefix) && f.ends_with(".x86_64.qcow2")).max() else { continue };
        let build = file[prefix.len()..].trim_end_matches(".x86_64.qcow2").to_string();
        let Some(sums) = files.iter().find(|f| f.starts_with(&format!("{sums_name}-{n}-")) && f.ends_with("-x86_64-CHECKSUM")) else {
            continue;
        };
        return Ok((n, build, format!("https://download.fedoraproject.org/pub/fedora/linux/releases/{n}/{edition}/x86_64/images/{file}"), format!("{dir}{sums}")));
    }
    bail!("found no {name} image")
}

/// Debian: of the releases' `latest` folders, the one with the highest
/// number in its generic image's name. (Not genericcloud: its kernel has no
/// graphics, USB or mouse drivers, which a desktop needs.) And beside it the
/// nocloud image, which is the one without cloud-init.
fn debian() -> Result<Vec<Image>> {
    let base = "https://cloud.debian.org/images/cloud/";
    let mut best: Option<(u32, String)> = None;
    for dir in listing(&fetch(base)?) {
        let Some(name) = dir.strip_suffix('/') else { continue };
        if name.contains('-') || name == "sid" || name == "OpenStack" {
            continue;
        }
        let Ok(sums) = fetch(&format!("{base}{name}/latest/SHA512SUMS")) else { continue };
        for line in sums.lines() {
            let Some(file) = line.split_whitespace().last() else { continue };
            if let Some(n) = file.strip_prefix("debian-").and_then(|f| f.strip_suffix("-generic-amd64.qcow2")).and_then(|n| n.parse::<u32>().ok())
                && best.as_ref().is_none_or(|b| n > b.0)
            {
                best = Some((n, name.to_string()));
            }
        }
    }
    let (n, name) = best.ok_or_else(|| anyhow!("found no generic image"))?;
    let dir = format!("{base}{name}/latest/");
    let plain = format!("debian-{n}-nocloud-amd64.qcow2");
    if !names(&fetch(&format!("{dir}SHA512SUMS"))?, &plain) {
        bail!("found no nocloud image");
    }
    let one = |file: String, template: String| image("debian", format!("Debian {n}"), String::new(), format!("{dir}{file}"), format!("{dir}SHA512SUMS"), template);
    Ok(vec![
        one(format!("debian-{n}-generic-amd64.qcow2"), format!("debian-{n}-cloud")),
        Image { cloud_init: false, ..one(plain, format!("debian-{n}-plain")) },
    ])
}

/// Ubuntu: the newest LTS release that is still supported, as the main
/// listing describes its folders.
fn ubuntu() -> Result<Image> {
    let base = "https://cloud-images.ubuntu.com/";
    let html = fetch(base)?;
    let mut best: Option<((u32, u32), String)> = None;
    for line in html.lines() {
        if line.contains("END OF") || !line.contains(" LTS ") {
            continue;
        }
        let Some(dir) = listing(line).into_iter().find(|l| l.ends_with('/')) else { continue };
        let Some(at) = line.find("Ubuntu Server ") else { continue };
        let Some(version) = line[at + 14..].split_whitespace().next() else { continue };
        let Some((y, m)) = version.split_once('.') else { continue };
        let (Ok(y), Ok(m)) = (y.parse::<u32>(), m.parse::<u32>()) else { continue };
        if best.as_ref().is_none_or(|b| (y, m) > b.0) {
            best = Some(((y, m), dir.trim_end_matches('/').to_string()));
        }
    }
    let ((y, m), name) = best.ok_or_else(|| anyhow!("found no supported LTS release"))?;
    let dir = format!("{base}{name}/current/");
    let file = format!("{name}-server-cloudimg-amd64.img");
    let sums = fetch(&format!("{dir}SHA256SUMS"))?;
    if !names(&sums, &file) {
        bail!("{dir} has no {file}");
    }
    let build = fetch(&dir)
        .ok()
        .and_then(|h| h.split('[').nth(1).map(|s| s.chars().take_while(|c| c.is_ascii_digit()).collect::<String>()))
        .filter(|b| b.len() == 8)
        .unwrap_or_default();
    Ok(image("ubuntu", format!("Ubuntu {y}.{m:02} LTS"), build, format!("{dir}{file}"), format!("{dir}SHA256SUMS"), format!("ubuntu-{y}.{m:02}-cloud")))
}

/// The dated image a "latest" one is, from a checksum file that lists
/// both: the one with the same checksum.
fn same_as(sums: &str, latest: &str, prefix: &str, suffix: &str) -> String {
    let Some(hash) = checksum_line(sums, latest).and_then(|l| crate::images::Checksum::parse(l).ok().flatten()) else {
        return String::new();
    };
    sums.lines()
        .filter(|l| crate::images::Checksum::parse(l).ok().flatten().as_ref() == Some(&hash))
        .filter_map(|l| l.split(|c: char| c.is_whitespace() || c == '(' || c == ')').map(|w| w.trim_start_matches('*')).find(|w| w.starts_with(prefix) && w.ends_with(suffix) && *w != latest))
        .map(|w| w[prefix.len()..w.len() - suffix.len()].to_string())
        .next()
        .unwrap_or_default()
}

/// AlmaLinux: the highest major release with a GenericCloud "latest".
fn almalinux() -> Result<Image> {
    let base = "https://repo.almalinux.org/almalinux/";
    for n in numbered(&fetch(base)?, "").into_iter().take(3) {
        let dir = format!("{base}{n}/cloud/x86_64/images/");
        let Ok(sums) = fetch(&format!("{dir}CHECKSUM")) else { continue };
        let file = format!("AlmaLinux-{n}-GenericCloud-latest.x86_64.qcow2");
        if !names(&sums, &file) {
            continue;
        }
        let build = same_as(&sums, &file, &format!("AlmaLinux-{n}-GenericCloud-"), ".x86_64.qcow2");
        return Ok(image("almalinux", format!("AlmaLinux {n}"), build, format!("{dir}{file}"), format!("{dir}CHECKSUM"), format!("almalinux-{n}-cloud")));
    }
    bail!("found no GenericCloud image")
}

/// The newest dated file of a listing, by the name between `prefix` and
/// `suffix`.
fn newest(files: &[String], prefix: &str, suffix: &str) -> String {
    files
        .iter()
        .filter(|f| f.starts_with(prefix) && f.ends_with(suffix) && !f.contains("latest"))
        .map(|f| f[prefix.len()..f.len() - suffix.len()].to_string())
        .max()
        .unwrap_or_default()
}

/// Rocky Linux: the highest major release with GenericCloud-Base "latest".
fn rocky() -> Result<Image> {
    let base = "https://dl.rockylinux.org/pub/rocky/";
    for n in numbered(&fetch(base)?, "").into_iter().take(3) {
        let dir = format!("{base}{n}/images/x86_64/");
        let Ok(list) = fetch(&dir) else { continue };
        let files = listing(&list);
        let file = format!("Rocky-{n}-GenericCloud-Base.latest.x86_64.qcow2");
        let sums = format!("{file}.CHECKSUM");
        if !files.contains(&file) || !files.contains(&sums) {
            continue;
        }
        let build = newest(&files, &format!("Rocky-{n}-GenericCloud-Base-"), ".x86_64.qcow2");
        return Ok(image("rocky", format!("Rocky Linux {n}"), build, format!("{dir}{file}"), format!("{dir}{sums}"), format!("rocky-{n}-cloud")));
    }
    bail!("found no GenericCloud-Base image")
}

/// CentOS Stream: the highest N-stream with a GenericCloud "latest".
fn centos() -> Result<Image> {
    let base = "https://cloud.centos.org/centos/";
    for n in numbered(&fetch(base)?, "-stream").into_iter().take(3) {
        let dir = format!("{base}{n}-stream/x86_64/images/");
        let Ok(list) = fetch(&dir) else { continue };
        let files = listing(&list);
        let file = format!("CentOS-Stream-GenericCloud-{n}-latest.x86_64.qcow2");
        let sums = format!("{file}.SHA256SUM");
        if !files.contains(&file) || !files.contains(&sums) {
            continue;
        }
        let build = newest(&files, &format!("CentOS-Stream-GenericCloud-{n}-"), ".x86_64.qcow2");
        return Ok(image(
            "centos",
            format!("CentOS Stream {n}"),
            build,
            format!("{dir}{file}"),
            format!("{dir}{sums}"),
            format!("centos-stream-{n}-cloud"),
        ));
    }
    bail!("found no GenericCloud image")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listings() {
        let html = r#"<a href="?C=N;O=D">Name</a> <a href="/pub/">up</a> <a href="../">..</a>
            <a href="10/">10/</a> <a href="10.3/">10.3/</a> <a href="9/">9/</a> <a href="https://x.org/">x</a>
            <a href="a b">bad</a> <a href="Rocky-10-GenericCloud-Base.latest.x86_64.qcow2">f</a> <a href="9-stream/">s</a>"#;
        let l = listing(html);
        assert_eq!(l, ["10/", "10.3/", "9/", "Rocky-10-GenericCloud-Base.latest.x86_64.qcow2", "9-stream/"]);
        assert_eq!(numbered(html, ""), [10, 9]);
        assert_eq!(numbered(html, "-stream"), [9]);
    }

    #[test]
    fn checksum_files() {
        let h = "a".repeat(64);
        let bsd = format!("# Fedora-x.qcow2: 1 bytes\nSHA256 (Fedora-x.qcow2) = {h}\nSHA256 (Fedora-x.qcow2.other) = {}\n", "b".repeat(64));
        assert_eq!(checksum_for(&bsd, "Fedora-x.qcow2").unwrap(), crate::images::Checksum::Sha256(h.clone()));
        let gnu = format!("{}  debian-13-generic-amd64.qcow2\n", "c".repeat(128));
        assert!(matches!(checksum_for(&gnu, "debian-13-generic-amd64.qcow2").unwrap(), crate::images::Checksum::Sha512(_)));
        let star = format!("{h} *resolute-server-cloudimg-amd64.img\n{} *resolute-server-cloudimg-amd64v3.img\n", "d".repeat(64));
        assert_eq!(checksum_for(&star, "resolute-server-cloudimg-amd64.img").unwrap(), crate::images::Checksum::Sha256(h.clone()));
        assert!(checksum_for(&star, "amd64.img").is_err());
        let alma = format!("{h}  AlmaLinux-10-GenericCloud-10.3-20261207.0.x86_64.qcow2\n{h}  AlmaLinux-10-GenericCloud-latest.x86_64.qcow2\n");
        assert_eq!(same_as(&alma, "AlmaLinux-10-GenericCloud-latest.x86_64.qcow2", "AlmaLinux-10-GenericCloud-", ".x86_64.qcow2"), "10.3-20261207.0");
    }

    /// Asks the real servers: cargo test live_servers -- --ignored --nocapture
    #[test]
    #[ignore]
    fn live_servers() {
        let dir = std::env::temp_dir().join(format!("vmpire-catalog-live-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let c = refresh(&dir, 0).unwrap();
        for i in &c.images {
            println!("{:32} {:18} {}\n{:52}{}", i.label(), i.build, i.url, "", i.sums);
            let sums = fetch(&i.sums).unwrap();
            checksum_for(&sums, i.file()).unwrap();
        }
        println!("problems: {:?}", c.problems);
        assert!(c.problems.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn kept_and_completed() {
        let dir = std::env::temp_dir().join(format!("vmpire-catalog-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ids = |c: &Catalog| c.images.iter().map(Image::id).collect::<Vec<_>>();
        let all = ["fedora", "fedora-plain", "debian", "debian-plain", "ubuntu", "almalinux", "rocky", "centos"];
        assert_eq!(ids(&load(&dir)), all);
        assert!(load(&dir).images.iter().all(|i| !i.note().is_empty() && i.note().len() <= crate::templates::MAX_NOTE));
        assert!(about("debian-13-generic").is_empty() && about("web-01").is_empty() && about("other.qcow2").is_empty());
        let mut c = built_in();
        c.images.retain(|i| i.id() == "debian");
        c.images[0].release = "Debian 14".into();
        c.images[0].url = c.images[0].url.replace("-generic-", "-genericcloud-");
        // (as an earlier version kept it: without saying cloud_init)
        let old = serde_json::to_string(&c).unwrap().replace(",\"cloud_init\":true", "");
        assert!(!old.contains("cloud_init"));
        std::fs::write(path(&dir), old).unwrap();
        let l = load(&dir);
        assert_eq!(ids(&l), all);
        assert_eq!((l.images[2].release.as_str(), l.images[2].cloud_init), ("Debian 14", true));
        assert_eq!(l.images[2].file(), "debian-13-generic-amd64.qcow2");
        assert_eq!(l.images[3].file(), "debian-13-nocloud-amd64.qcow2");
        assert_eq!(l.images[3].label(), "Debian 13 without cloud-init");
        assert_eq!(l.images[0].key, "fedora");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
