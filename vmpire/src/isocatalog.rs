// SPDX-License-Identifier: GPL-3.0-or-later
//! Where to get installer ISOs: the list on the ISO images page, made as
//! the list of cloud images is (see `catalog`). It is built in, and an
//! administrator can have VMpire look for newer releases (Check for newer
//! ISOs); what it finds is kept in `iso-images.json` in the state folder.
//!
//! ISOs are listed by their versioned names, not "latest" ones, so that a
//! newer one downloaded later does not take the name of one already there.

use crate::catalog::{Catalog, Entry, fetch, listing, load_list, names, numbered, refresh_list};
use anyhow::{Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// One installer ISO.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Iso {
    /// The distribution, such as "debian".
    pub key: String,
    /// Such as "Debian 13".
    pub release: String,
    /// Such as "Netinstall": which of the distribution's ISOs.
    pub edition: String,
    /// The point release or build, where the server says.
    #[serde(default)]
    pub build: String,
    /// The ISO's address; empty where it can only be had from the page.
    pub url: String,
    /// The checksum file that names it; empty where there is none.
    pub sums: String,
    /// The distribution's download page.
    pub page: String,
    /// The name to keep it as, where not the address's (a "latest" one).
    #[serde(default)]
    pub save_as: String,
}

impl Iso {
    pub fn file(&self) -> &str {
        self.url.rsplit('/').next().unwrap_or(&self.url)
    }
    /// The name it is kept as in the ISO folder.
    pub fn name(&self) -> &str {
        if self.save_as.is_empty() { self.file() } else { &self.save_as }
    }
    pub fn sums_file(&self) -> &str {
        self.sums.rsplit('/').next().unwrap_or(&self.sums)
    }
    /// A key for this ISO in the list, for the Download button.
    pub fn id(&self) -> String {
        format!("{}:{}", self.key, self.edition.to_ascii_lowercase().replace(' ', "-"))
    }
}

impl Entry for Iso {
    fn distro(&self) -> &str {
        &self.key
    }
}

const FILE: &str = "iso-images.json";

/// The distributions, in the order shown: key, name, download page.
const DISTROS: [(&str, &str, &str); 8] = [
    ("fedora", "Fedora", "https://fedoraproject.org/"),
    ("debian", "Debian", "https://www.debian.org/distrib/"),
    ("ubuntu", "Ubuntu", "https://ubuntu.com/download"),
    ("almalinux", "AlmaLinux", "https://almalinux.org/get-almalinux/"),
    ("rocky", "Rocky Linux", "https://rockylinux.org/download"),
    ("centos", "CentOS Stream", "https://www.centos.org/download/"),
    ("windows", "Windows", "https://www.microsoft.com/software-download/windows11"),
    ("virtio", "VirtIO drivers for Windows", "https://github.com/virtio-win/virtio-win-pkg-scripts/blob/master/README.md"),
];

fn page(key: &str) -> String {
    DISTROS.iter().find(|d| d.0 == key).map(|d| d.2).unwrap_or_default().to_string()
}

fn iso(key: &str, release: &str, edition: &str, build: &str, url: &str, sums: &str) -> Iso {
    Iso {
        key: key.into(),
        release: release.into(),
        edition: edition.into(),
        build: build.into(),
        url: url.into(),
        sums: sums.into(),
        page: page(key),
        save_as: String::new(),
    }
}

const FEDORA: &str = "https://download.fedoraproject.org/pub/fedora/linux/releases/";
const FEDORA_DL: &str = "https://dl.fedoraproject.org/pub/fedora/linux/releases/";

/// The list as it was when this version was made (checked December 2026).
pub fn built_in() -> Catalog<Iso> {
    let f = |edition: &str, dir: &str, file: &str, sums: &str| {
        iso(
            "fedora",
            "Fedora 45",
            edition,
            "1.4",
            &format!("{FEDORA}45/{dir}/x86_64/iso/{file}"),
            &format!("{FEDORA_DL}45/{dir}/x86_64/iso/{sums}"),
        )
    };
    let ub = "https://releases.ubuntu.com/26.04/";
    let alma = "https://repo.almalinux.org/almalinux/10/isos/x86_64/";
    let rocky = "https://dl.rockylinux.org/pub/rocky/10/isos/x86_64/";
    let centos = "https://mirror.stream.centos.org/10-stream/BaseOS/x86_64/iso/";
    let deb = "https://cdimage.debian.org/debian-cd/13.8.0/amd64/iso-cd/";
    Catalog {
        checked: None,
        problems: vec![],
        images: vec![
            f("Workstation", "Workstation", "Fedora-Workstation-Live-45-1.4.x86_64.iso", "Fedora-Workstation-45-1.4-x86_64-CHECKSUM"),
            f("KDE Plasma Desktop", "KDE", "Fedora-KDE-Desktop-Live-45-1.4.x86_64.iso", "Fedora-KDE-45-1.4-x86_64-CHECKSUM"),
            f("Server", "Server", "Fedora-Server-dvd-x86_64-45-1.4.iso", "Fedora-Server-45-1.4-x86_64-CHECKSUM"),
            iso("debian", "Debian 13", "Netinstall", "13.8.0", &format!("{deb}debian-13.8.0-amd64-netinst.iso"), &format!("{deb}SHA512SUMS")),
            iso("ubuntu", "Ubuntu 26.04 LTS", "Desktop", "26.04.1", &format!("{ub}ubuntu-26.04.1-desktop-amd64.iso"), &format!("{ub}SHA256SUMS")),
            iso("ubuntu", "Ubuntu 26.04 LTS", "Server", "26.04.1", &format!("{ub}ubuntu-26.04.1-live-server-amd64.iso"), &format!("{ub}SHA256SUMS")),
            iso("almalinux", "AlmaLinux 10", "DVD", "10.3", &format!("{alma}AlmaLinux-10.3-x86_64-dvd.iso"), &format!("{alma}CHECKSUM")),
            iso("almalinux", "AlmaLinux 10", "Minimal", "10.3", &format!("{alma}AlmaLinux-10.3-x86_64-minimal.iso"), &format!("{alma}CHECKSUM")),
            iso("rocky", "Rocky Linux 10", "DVD", "10.3", &format!("{rocky}Rocky-10.3-x86_64-dvd1.iso"), &format!("{rocky}Rocky-10.3-x86_64-dvd1.iso.CHECKSUM")),
            iso(
                "rocky",
                "Rocky Linux 10",
                "Minimal",
                "10.3",
                &format!("{rocky}Rocky-10.3-x86_64-minimal.iso"),
                &format!("{rocky}Rocky-10.3-x86_64-minimal.iso.CHECKSUM"),
            ),
            centos_iso(centos, 10, "DVD", "dvd1", "20261207.0"),
            centos_iso(centos, 10, "Boot", "boot", "20261207.0"),
            iso("windows", "Windows 11", "From Microsoft's page", "", "", ""),
            iso(
                "virtio",
                "VirtIO drivers for Windows",
                "Drivers and guest tools",
                "0.1.302",
                "https://fedorapeople.org/groups/virt/virtio-win/direct-downloads/stable-virtio/virtio-win-0.1.302.iso",
                "",
            ),
        ],
    }
}

fn path(state_dir: &Path) -> PathBuf {
    state_dir.join(FILE)
}

fn keys() -> Vec<&'static str> {
    DISTROS.iter().map(|d| d.0).collect()
}

pub fn load(state_dir: &Path) -> Catalog<Iso> {
    load_list(&path(state_dir), built_in(), &keys())
}

pub fn refresh(state_dir: &Path, now: i64) -> Result<Catalog<Iso>> {
    let distros: Vec<(&str, &str)> = DISTROS.iter().map(|d| (d.0, d.1)).collect();
    refresh_list(&path(state_dir), built_in(), &distros, find, now)
}

/// The ISO of the list with this id.
pub fn by_id(state_dir: &Path, id: &str) -> Result<Iso> {
    load(state_dir)
        .images
        .into_iter()
        .find(|i| i.id() == id && !i.url.is_empty())
        .ok_or_else(|| anyhow!("that ISO is not in the list"))
}

fn find(key: &str) -> Result<Vec<Iso>> {
    match key {
        "fedora" => fedora(),
        "debian" => debian(),
        "ubuntu" => ubuntu(),
        "almalinux" => almalinux(),
        "rocky" => rocky(),
        "centos" => centos(),
        "windows" => Ok(built_in().images.into_iter().filter(|i| i.key == "windows").collect()),
        "virtio" => virtio(),
        _ => bail!("unknown"),
    }
}

/// A version such as "10.3" or "13.8.0", for comparing.
fn version(s: &str) -> Option<Vec<u32>> {
    s.split('.').map(|p| p.parse().ok()).collect()
}

/// Fedora: Workstation, KDE Plasma Desktop and Server, of the highest
/// release that has them.
fn fedora() -> Result<Vec<Iso>> {
    let editions = [
        ("Workstation", "Workstation", "Fedora-Workstation-Live-{n}-", ".x86_64.iso", "Fedora-Workstation-{n}-"),
        ("KDE Plasma Desktop", "KDE", "Fedora-KDE-Desktop-Live-{n}-", ".x86_64.iso", "Fedora-KDE-{n}-"),
        ("Server", "Server", "Fedora-Server-dvd-x86_64-{n}-", ".iso", "Fedora-Server-{n}-"),
    ];
    for n in numbered(&fetch(FEDORA_DL)?, "").into_iter().take(3) {
        let mut out = vec![];
        for (edition, dir, prefix, suffix, sums) in editions {
            let (prefix, sums) = (prefix.replace("{n}", &n.to_string()), sums.replace("{n}", &n.to_string()));
            let d = format!("{n}/{dir}/x86_64/iso/");
            let Ok(list) = fetch(&format!("{FEDORA_DL}{d}")) else { continue };
            let files = listing(&list);
            let Some(file) = files.iter().filter(|f| f.starts_with(&prefix) && f.ends_with(suffix)).max() else { continue };
            let Some(sumfile) = files.iter().find(|f| f.starts_with(&sums) && f.ends_with("-x86_64-CHECKSUM")) else { continue };
            let build = file[prefix.len()..file.len() - suffix.len()].to_string();
            out.push(iso("fedora", &format!("Fedora {n}"), edition, &build, &format!("{FEDORA}{d}{file}"), &format!("{FEDORA_DL}{d}{sumfile}")));
        }
        if !out.is_empty() {
            return Ok(out);
        }
    }
    bail!("found no ISOs")
}

/// Debian: the netinst ISO of the current release, by its numbered folder.
fn debian() -> Result<Vec<Iso>> {
    let current = "https://cdimage.debian.org/debian-cd/current/amd64/iso-cd/";
    let files = listing(&fetch(current)?);
    let (v, file) = files
        .iter()
        .filter_map(|f| {
            let v = f.strip_prefix("debian-")?.strip_suffix("-amd64-netinst.iso")?;
            Some((version(v)?, f.clone()))
        })
        .max()
        .ok_or_else(|| anyhow!("found no netinst ISO"))?;
    let build = v.iter().map(|p| p.to_string()).collect::<Vec<_>>().join(".");
    let dir = format!("https://cdimage.debian.org/debian-cd/{build}/amd64/iso-cd/");
    let sums = fetch(&format!("{dir}SHA512SUMS"))?;
    if !names(&sums, &file) {
        bail!("{dir} has no {file}");
    }
    Ok(vec![iso("debian", &format!("Debian {}", v[0]), "Netinstall", &build, &format!("{dir}{file}"), &format!("{dir}SHA512SUMS"))])
}

/// Ubuntu: Desktop and Server of the newest LTS release (an even year's
/// .04), at its newest point release.
fn ubuntu() -> Result<Vec<Iso>> {
    let base = "https://releases.ubuntu.com/";
    let mut lts: Vec<(u32, String)> = listing(&fetch(base)?)
        .iter()
        .filter_map(|l| {
            let d = l.strip_suffix('/')?;
            let (y, m) = d.split_once('.')?;
            let y: u32 = y.parse().ok()?;
            (m == "04" && y % 2 == 0).then(|| (y, d.to_string()))
        })
        .collect();
    lts.sort();
    for (_, rel) in lts.into_iter().rev().take(2) {
        let dir = format!("{base}{rel}/");
        let Ok(sums) = fetch(&format!("{dir}SHA256SUMS")) else { continue };
        let mut out = vec![];
        for (edition, kind) in [("Desktop", "desktop"), ("Server", "live-server")] {
            let best = sums
                .lines()
                .filter_map(|l| l.split_whitespace().last())
                .map(|f| f.trim_start_matches('*'))
                .filter_map(|f| {
                    let v = f.strip_prefix("ubuntu-")?.strip_suffix(&format!("-{kind}-amd64.iso"))?;
                    Some((version(v)?, f.to_string()))
                })
                .max();
            if let Some((_, file)) = best {
                let build = file.trim_start_matches("ubuntu-").split('-').next().unwrap_or_default().to_string();
                out.push(iso("ubuntu", &format!("Ubuntu {rel} LTS"), edition, &build, &format!("{dir}{file}"), &format!("{dir}SHA256SUMS")));
            }
        }
        if !out.is_empty() {
            return Ok(out);
        }
    }
    bail!("found no LTS release")
}

/// The highest "N.M", of major release N, of files named prefix + "N.M"
/// + suffix.
fn newest_point(files: &[String], prefix: &str, suffix: &str, major: u32) -> Option<String> {
    files
        .iter()
        .filter_map(|f| {
            let v = f.strip_prefix(prefix)?.strip_suffix(suffix)?;
            let parsed = version(v).filter(|p| p.len() == 2 && p[0] == major)?;
            Some((parsed, v.to_string()))
        })
        .max()
        .map(|b| b.1)
}

/// AlmaLinux: DVD and Minimal of the highest major release, at its newest
/// point release.
fn almalinux() -> Result<Vec<Iso>> {
    let base = "https://repo.almalinux.org/almalinux/";
    for n in numbered(&fetch(base)?, "").into_iter().take(3) {
        let dir = format!("{base}{n}/isos/x86_64/");
        let Ok(list) = fetch(&dir) else { continue };
        let files = listing(&list);
        let Ok(sums) = fetch(&format!("{dir}CHECKSUM")) else { continue };
        let mut out = vec![];
        for (edition, kind) in [("DVD", "dvd"), ("Minimal", "minimal")] {
            let suffix = format!("-x86_64-{kind}.iso");
            if let Some(v) = newest_point(&files, "AlmaLinux-", &suffix, n) {
                let file = format!("AlmaLinux-{v}{suffix}");
                if files.contains(&file) && names(&sums, &file) {
                    out.push(iso("almalinux", &format!("AlmaLinux {n}"), edition, &v, &format!("{dir}{file}"), &format!("{dir}CHECKSUM")));
                }
            }
        }
        if !out.is_empty() {
            return Ok(out);
        }
    }
    bail!("found no ISOs")
}

/// Rocky Linux: DVD and Minimal of the highest major release, at its
/// newest point release, each with its own checksum file.
fn rocky() -> Result<Vec<Iso>> {
    let base = "https://dl.rockylinux.org/pub/rocky/";
    for n in numbered(&fetch(base)?, "").into_iter().take(3) {
        let dir = format!("{base}{n}/isos/x86_64/");
        let Ok(list) = fetch(&dir) else { continue };
        let files = listing(&list);
        let mut out = vec![];
        for (edition, kind) in [("DVD", "dvd1"), ("Minimal", "minimal")] {
            let suffix = format!("-x86_64-{kind}.iso");
            let Some(v) = newest_point(&files, "Rocky-", &suffix, n) else { continue };
            let file = format!("Rocky-{v}{suffix}");
            let sums = format!("{file}.CHECKSUM");
            if files.contains(&file) && files.contains(&sums) {
                out.push(iso("rocky", &format!("Rocky Linux {n}"), edition, &v, &format!("{dir}{file}"), &format!("{dir}{sums}")));
            }
        }
        if !out.is_empty() {
            return Ok(out);
        }
    }
    bail!("found no ISOs")
}

/// A CentOS Stream ISO: its "latest" file, whose checksum file the mirror
/// serves (the dated ones' are listed but missing), kept under its dated
/// name.
fn centos_iso(dir: &str, n: u32, edition: &str, kind: &str, build: &str) -> Iso {
    let latest = format!("CentOS-Stream-{n}-latest-x86_64-{kind}.iso");
    let mut i = iso("centos", &format!("CentOS Stream {n}"), edition, build, &format!("{dir}{latest}"), &format!("{dir}{latest}.SHA256SUM"));
    i.save_as = format!("CentOS-Stream-{n}-{build}-x86_64-{kind}.iso");
    i
}

/// CentOS Stream: DVD and Boot of the highest N-stream, newest build.
fn centos() -> Result<Vec<Iso>> {
    let base = "https://mirror.stream.centos.org/";
    for n in numbered(&fetch(base)?, "-stream").into_iter().take(3) {
        let dir = format!("{base}{n}-stream/BaseOS/x86_64/iso/");
        let Ok(list) = fetch(&dir) else { continue };
        let files = listing(&list);
        let mut out = vec![];
        for (edition, kind) in [("DVD", "dvd1"), ("Boot", "boot")] {
            let prefix = format!("CentOS-Stream-{n}-");
            let suffix = format!("-x86_64-{kind}.iso");
            let Some(build) = files
                .iter()
                .filter_map(|f| f.strip_prefix(&prefix)?.strip_suffix(&suffix))
                .filter(|b| !b.contains("latest") && b.chars().all(|c| c.is_ascii_digit() || c == '.'))
                .max()
                .map(str::to_string)
            else {
                continue;
            };
            let latest = format!("{prefix}latest{suffix}");
            if files.contains(&latest) && files.contains(&format!("{latest}.SHA256SUM")) {
                out.push(centos_iso(&dir, n, edition, kind, &build));
            }
        }
        if !out.is_empty() {
            return Ok(out);
        }
    }
    bail!("found no ISOs")
}

/// The VirtIO drivers: the newest stable ISO. No checksum file is
/// published for it.
fn virtio() -> Result<Vec<Iso>> {
    let dir = "https://fedorapeople.org/groups/virt/virtio-win/direct-downloads/stable-virtio/";
    let (v, file) = listing(&fetch(dir)?)
        .iter()
        .filter_map(|f| Some((version(f.strip_prefix("virtio-win-")?.strip_suffix(".iso")?)?, f.clone())))
        .max()
        .ok_or_else(|| anyhow!("found no ISO"))?;
    let build = v.iter().map(|p| p.to_string()).collect::<Vec<_>>().join(".");
    Ok(vec![iso("virtio", "VirtIO drivers for Windows", "Drivers and guest tools", &build, &format!("{dir}{file}"), "")])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_and_points() {
        let b = built_in();
        let ids: Vec<String> = b.images.iter().map(Iso::id).collect();
        let mut unique = ids.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(ids.len(), unique.len());
        assert!(ids.contains(&"fedora:kde-plasma-desktop".to_string()));
        let files: Vec<String> = ["AlmaLinux-10.2-x86_64-dvd.iso", "AlmaLinux-10.10-x86_64-dvd.iso", "AlmaLinux-10-latest-x86_64-dvd.iso", "AlmaLinux-10.3-x86_64-boot.iso"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(newest_point(&files, "AlmaLinux-", "-x86_64-dvd.iso", 10).as_deref(), Some("10.10"));
        assert_eq!(newest_point(&files, "AlmaLinux-", "-x86_64-dvd.iso", 9), None);
        assert!(version("13.10.0") > version("13.8.0"));
    }

    /// Asks the real servers: cargo test iso_live -- --ignored --nocapture
    #[test]
    #[ignore]
    fn iso_live() {
        for (key, _, _) in DISTROS {
            let found = find(key).unwrap();
            for i in &found {
                println!("{:28} {:24} {:12} {}\n{:66}{}", i.release, i.edition, i.build, i.url, "", i.sums);
                assert!(i.url.is_empty() || crate::web::valid_iso_name(i.name()), "{}", i.name());
                if !i.sums.is_empty() {
                    crate::catalog::checksum_for(&fetch(&i.sums).unwrap(), i.file()).unwrap();
                }
            }
        }
    }
}
