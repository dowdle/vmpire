// SPDX-License-Identifier: GPL-3.0-or-later
//! Which distribution (or Windows) a VM or template runs, for its icon.
//!
//! What the guest agent reports comes first, and is kept, so the icon
//! stays while the VM is shut off. Before that, the name of the ISO a VM
//! was installed from, or of the image a template was imported from, and
//! the template a VM was made from, which passes its distribution on.
//! Without any of these, the operating system type (Linux or Windows).
//!
//! The icons are VMpire's own badges, except Debian's open-use logo, which
//! may be shipped. An administrator can put the distributions' own logos
//! in /etc/vmpire/logos (KEY.svg, .png, .webp or .jpg), which are shown
//! instead.

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};
use std::path::{Path, PathBuf};

/// The distributions VMpire knows: key, name, badge color, badge mark.
pub const KNOWN: &[(&str, &str, &str, &str)] = &[
    ("fedora", "Fedora", "#3c6eb4", "F"),
    ("debian", "Debian", "#a80030", "D"),
    ("ubuntu", "Ubuntu", "#e95420", "U"),
    ("almalinux", "AlmaLinux", "#0b5cad", "A"),
    ("rocky", "Rocky Linux", "#10a37f", "R"),
    ("centos", "CentOS", "#932279", "C"),
    ("rhel", "Red Hat Enterprise Linux", "#c00", "RH"),
    ("opensuse", "openSUSE", "#5a9e2f", "S"),
    ("arch", "Arch Linux", "#1793d1", "Ar"),
    ("mint", "Linux Mint", "#69a42c", "M"),
    ("windows", "Windows", "#0067b8", ""),
    ("linux", "Linux", "", ""),
];

pub fn name(key: &str) -> &'static str {
    KNOWN.iter().find(|k| k.0 == key).map(|k| k.1).unwrap_or("Linux")
}

pub fn known(key: &str) -> bool {
    KNOWN.iter().any(|k| k.0 == key)
}

/// From the guest agent's os.id (the os-release ID, or "mswindows").
pub fn from_os_id(id: &str) -> Option<&'static str> {
    let id = id.trim().to_ascii_lowercase();
    Some(match id.as_str() {
        "fedora" => "fedora",
        "debian" => "debian",
        "ubuntu" => "ubuntu",
        "almalinux" => "almalinux",
        "rocky" => "rocky",
        "centos" => "centos",
        "rhel" => "rhel",
        "arch" | "archlinux" => "arch",
        "linuxmint" => "mint",
        "mswindows" | "windows" => "windows",
        i if i.starts_with("opensuse") || i == "sles" || i == "sled" => "opensuse",
        "" => return None,
        _ => "linux",
    })
}

/// From the file name of an installer ISO or a disk image.
pub fn from_name(file: &str) -> Option<&'static str> {
    let f = file.to_ascii_lowercase();
    let has = |w: &str| f.contains(w);
    Some(if has("virtio") {
        return None;
    } else if has("fedora") {
        "fedora"
    } else if has("debian") {
        "debian"
    } else if has("ubuntu") || has("cloudimg") {
        "ubuntu"
    } else if has("almalinux") {
        "almalinux"
    } else if has("rocky") {
        "rocky"
    } else if has("centos") {
        "centos"
    } else if has("rhel") {
        "rhel"
    } else if has("opensuse") || has("suse") {
        "opensuse"
    } else if has("archlinux") {
        "arch"
    } else if has("linuxmint") {
        "mint"
    } else if f.starts_with("win") || has("windows") {
        "windows"
    } else {
        return None;
    })
}

/// How a distribution was learned: the guest's own word wins.
pub const GUEST: &str = "guest";
pub const ORIGIN: &str = "origin";
/// Only the VM's OS type (Linux or Windows) said it.
pub const OS_TYPE: &str = "type";

fn vm(uuid: &str) -> String {
    format!("vm:{}", uuid.trim().to_ascii_lowercase())
}

fn template(name: &str) -> String {
    format!("template:{}", name.to_ascii_lowercase())
}

fn set(db: &Connection, key: &str, distro: &str, source: &str, now: i64) -> Result<()> {
    if source != GUEST {
        let had: Option<String> = db.query_row("SELECT source FROM distros WHERE key = ?1", params![key], |r| r.get(0)).optional()?;
        if had.as_deref() == Some(GUEST) {
            return Ok(());
        }
    }
    db.execute(
        "INSERT INTO distros (key, distro, source, at) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(key) DO UPDATE SET distro = ?2, source = ?3, at = ?4",
        params![key, distro, source, now],
    )?;
    Ok(())
}

fn get(db: &Connection, key: &str) -> Option<String> {
    let k: Option<String> = db.query_row("SELECT distro FROM distros WHERE key = ?1", params![key], |r| r.get(0)).optional().ok().flatten();
    // (empty: looked for, and not found)
    k.filter(|k| !k.is_empty())
}

/// What a VM's own guest said it is, if that is one of those with a name.
pub fn said_by(db: &Connection, uuid: &str) -> Option<String> {
    vm_entry(db, uuid).filter(|(k, how)| how == GUEST && k != "linux").map(|e| e.0)
}

/// Forgets what only the VMs' OS types said, so that it is looked for again.
pub fn forget_guesses(db: &Connection) -> Result<()> {
    db.execute("DELETE FROM distros WHERE key LIKE 'vm:%' AND source = ?1", params![OS_TYPE])?;
    Ok(())
}

pub fn set_vm(db: &Connection, uuid: &str, distro: &str, source: &str, now: i64) -> Result<()> {
    set(db, &vm(uuid), distro, source, now)
}

pub fn of_vm(db: &Connection, uuid: &str) -> Option<String> {
    get(db, &vm(uuid))
}

/// A VM's distribution and how it was learned.
pub fn vm_entry(db: &Connection, uuid: &str) -> Option<(String, String)> {
    db.query_row("SELECT distro, source FROM distros WHERE key = ?1", params![vm(uuid)], |r| Ok((r.get(0)?, r.get(1)?))).optional().ok().flatten()
}

pub fn of_template(db: &Connection, name: &str) -> Option<String> {
    get(db, &template(name))
}

pub fn set_template(db: &Connection, name: &str, distro: &str, now: i64) -> Result<()> {
    set(db, &template(name), distro, ORIGIN, now)
}

/// A VM made from a template gets its distribution.
pub fn vm_from_template(db: &Connection, uuid: &str, template_name: &str, now: i64) -> Result<()> {
    match of_template(db, template_name) {
        Some(d) => set_vm(db, uuid, &d, ORIGIN, now),
        None => Ok(()),
    }
}

/// A template made from a VM gets its distribution.
pub fn template_from_vm(db: &Connection, name: &str, uuid: &str, now: i64) -> Result<()> {
    match of_vm(db, uuid) {
        Some(d) => set_template(db, name, &d, now),
        None => Ok(()),
    }
}

/// Every VM's distribution, by lower-case UUID.
pub fn vms(db: &Connection) -> Result<std::collections::HashMap<String, String>> {
    let mut q = db.prepare("SELECT key, distro FROM distros WHERE key LIKE 'vm:%'")?;
    let r = q
        .query_map([], |r| Ok((r.get::<_, String>(0)?.trim_start_matches("vm:").to_string(), r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(r)
}

pub fn forget_vm(db: &Connection, uuid: &str) -> Result<()> {
    db.execute("DELETE FROM distros WHERE key = ?1", params![vm(uuid)])?;
    Ok(())
}

pub fn rename_template(db: &Connection, name: &str, new: &str) -> Result<()> {
    db.execute("UPDATE OR REPLACE distros SET key = ?2 WHERE key = ?1", params![template(name), template(new)])?;
    Ok(())
}

pub fn forget_template(db: &Connection, name: &str) -> Result<()> {
    db.execute("DELETE FROM distros WHERE key = ?1", params![template(name)])?;
    Ok(())
}

/// VMpire's own badge for a distribution, as SVG.
pub fn badge(key: &str) -> Option<String> {
    let (_, name, color, mark) = KNOWN.iter().find(|k| k.0 == key)?;
    Some(match key {
        "debian" => include_str!("../assets/logos/debian.svg").to_string(),
        "linux" => include_str!("../../data/logo/vmpire-mark.svg").to_string(),
        "windows" => format!(
            "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 32 32'><title>{name}</title>\
             <rect width='32' height='32' rx='7' fill='{color}'/>\
             <rect x='6.5' y='8' width='19' height='16' rx='2' fill='none' stroke='#fff' stroke-width='2.2'/>\
             <path d='M6.5 13h19' stroke='#fff' stroke-width='2.2'/></svg>"
        ),
        _ => {
            let size = if mark.len() > 1 { 14 } else { 18 };
            format!(
                "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 32 32'><title>{name}</title>\
                 <rect width='32' height='32' rx='7' fill='{color}'/>\
                 <text x='16' y='{y}' font-family='DejaVu Sans, Arial, sans-serif' font-size='{size}' font-weight='700' \
                 text-anchor='middle' fill='#fff'>{mark}</text></svg>",
                y = if size == 18 { 22.5 } else { 21.0 }
            )
        }
    })
}

/// An administrator's own logo for a distribution, with its content type.
pub fn own_logo(dir: &Path, key: &str) -> Option<(PathBuf, &'static str)> {
    if !known(key) {
        return None;
    }
    [("svg", "image/svg+xml"), ("png", "image/png"), ("webp", "image/webp"), ("jpg", "image/jpeg"), ("jpeg", "image/jpeg")]
        .iter()
        .map(|(ext, kind)| (dir.join(format!("{key}.{ext}")), *kind))
        .find(|(p, _)| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_ids() {
        for (file, d) in [
            ("Fedora-Workstation-Live-45-1.4.x86_64.iso", Some("fedora")),
            ("debian-13.8.0-amd64-netinst.iso", Some("debian")),
            ("resolute-server-cloudimg-amd64.img", Some("ubuntu")),
            ("AlmaLinux-10.3-x86_64-dvd.iso", Some("almalinux")),
            ("Rocky-10-GenericCloud-Base.latest.x86_64.qcow2", Some("rocky")),
            ("CentOS-Stream-10-20261207.0-x86_64-boot.iso", Some("centos")),
            ("Win11_25H2_English_x64.iso", Some("windows")),
            ("virtio-win-0.1.302.iso", None),
            ("ML-A103-KDE-1121.iso", None),
        ] {
            assert_eq!(from_name(file), d, "{file}");
        }
        assert_eq!(from_os_id("mswindows"), Some("windows"));
        assert_eq!(from_os_id("opensuse-leap"), Some("opensuse"));
        assert_eq!(from_os_id("gentoo"), Some("linux"));
        for k in KNOWN {
            assert!(badge(k.0).unwrap().contains("<svg"), "{}", k.0);
        }
    }

    #[test]
    fn guest_wins_and_passes_on() {
        let db = crate::db::open_memory().unwrap();
        set_vm(&db, "AA", "fedora", ORIGIN, 1).unwrap();
        set_vm(&db, "aa", "almalinux", GUEST, 2).unwrap();
        set_vm(&db, "aa", "centos", ORIGIN, 3).unwrap();
        assert_eq!(of_vm(&db, "aa").as_deref(), Some("almalinux"));
        template_from_vm(&db, "Lab", "aa", 4).unwrap();
        vm_from_template(&db, "bb", "lab", 5).unwrap();
        assert_eq!(of_vm(&db, "BB").as_deref(), Some("almalinux"));
        assert_eq!(vms(&db).unwrap().len(), 2);
        assert_eq!((said_by(&db, "AA").as_deref(), said_by(&db, "bb")), (Some("almalinux"), None));
        set_vm(&db, "cc", "", OS_TYPE, 6).unwrap();
        assert!(of_vm(&db, "cc").is_none() && vms(&db).unwrap().contains_key("cc"));
        forget_guesses(&db).unwrap();
        assert_eq!(vms(&db).unwrap().len(), 2);
        forget_vm(&db, "aa").unwrap();
        forget_template(&db, "lab").unwrap();
        assert_eq!(of_vm(&db, "aa"), None);
        assert_eq!(of_template(&db, "lab"), None);
    }
}
