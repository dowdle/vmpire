//! `vmpire-admin storage add`: makes a storage location's folders, which
//! needs root (the web service has no rights to).

use crate::config::Config;
use crate::hv::Hypervisor;
use crate::log;
use crate::storage;
use anyhow::{Context, Result, bail};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Component, Path};
use std::process::Command;

/// Folders VMpire's service (or QEMU) is kept out of, or that are no place
/// for disks.
const NOT_IN: &[&str] = &["/home", "/root", "/tmp", "/var/tmp", "/run", "/var/run", "/etc", "/usr", "/boot", "/dev", "/proc", "/sys"];

const SUBS: [&str; 2] = ["images", "templates"];

fn check_folder(folder: &str) -> Result<()> {
    let p = Path::new(folder);
    if !p.is_absolute() || p.components().any(|c| matches!(c, Component::ParentDir | Component::CurDir)) {
        bail!("the folder must be a full path, such as /srv/vms");
    }
    if p.parent().is_none() {
        bail!("the root folder cannot be a storage location");
    }
    if !folder.chars().all(|c| c.is_ascii_alphanumeric() || "/._-".contains(c)) {
        bail!("the folder's path may use letters, digits and / . _ -");
    }
    if let Some(n) = NOT_IN.iter().find(|n| p.starts_with(n)) {
        bail!("VMpire cannot keep disks under {n}: its service has no access there. Mount the disk elsewhere, such as under /srv");
    }
    Ok(())
}

/// Whether the folder holds nothing but what a new file system has, or
/// the empty folders of a location that was removed.
fn is_empty(p: &Path) -> Result<bool> {
    for e in std::fs::read_dir(p).with_context(|| format!("cannot read {}", p.display()))? {
        let e = e?;
        let left = SUBS.iter().any(|s| e.file_name() == *s) && e.file_type()?.is_dir() && std::fs::read_dir(e.path())?.next().is_none();
        if e.file_name() != "lost+found" && !left {
            return Ok(false);
        }
    }
    Ok(true)
}

fn run(program: &str, args: &[&str]) -> Result<()> {
    let out = Command::new(program).args(args).output().with_context(|| format!("cannot run {program}"))?;
    if !out.status.success() {
        bail!("{program} failed: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

/// The SELinux rule for a folder and what is in it.
fn pattern(folder: &str) -> String {
    format!("{}(/.*)?", folder.replace('.', "\\."))
}

/// Labels the folder for VM images, for good. Says whether the rule is new.
fn label(folder: &str) -> Result<bool> {
    if !Path::new("/sys/fs/selinux/enforce").exists() {
        return Ok(false);
    }
    if !Path::new("/usr/sbin/semanage").exists() && !Path::new("/usr/bin/semanage").exists() {
        bail!("SELinux is on, and semanage is needed to label the folder: sudo dnf install policycoreutils-python-utils");
    }
    let pattern = pattern(folder);
    let new = run("semanage", &["fcontext", "-a", "-t", "virt_image_t", &pattern]).is_ok();
    if !new {
        run("semanage", &["fcontext", "-m", "-t", "virt_image_t", &pattern])?;
    }
    run("restorecon", &["-RF", folder])?;
    Ok(new)
}

/// Records a location whose folders are made, and tells libvirt: the part
/// of adding one done as the service's user, in a process of its own.
pub fn register(config: &Config, name: &str, folder: &str, mount: &str) -> Result<()> {
    crate::service_user::become_service_user()?;
    let db = crate::db::open(&config.database())?;
    let r = storage::insert(&db, name, folder, mount).and_then(|l| match Hypervisor::new(&config.libvirt_uri).define_location(&l) {
        Ok(()) => Ok(l),
        Err(e) => {
            storage::forget(&db, &l)?;
            Err(e)
        }
    });
    let e = log::Entry {
        user: log::shell_user(),
        address: "vmpire-admin".into(),
        kind: "storage".into(),
        what: "Add location".into(),
        object: name.into(),
        ok: r.is_ok(),
        detail: r.as_ref().map_or_else(|e| format!("{e:#}"), |_| folder.into()),
        ..Default::default()
    };
    log::write(&db, &e, log::to_syslog);
    let l = r?;
    println!("added the storage location {} in {folder}", l.name);
    if let Some(s) = l.space() {
        println!("{} free of {}", s.free_label(), s.total_label());
    }
    Ok(())
}

pub fn add(config: &Config, config_path: &Path, name: &str, folder: &str) -> Result<()> {
    let root = unsafe { libc::geteuid() } == 0;
    // (a development copy on a session connection works as its user)
    let session = config.libvirt_uri.contains("session");
    if !root && !session {
        bail!("adding a storage location needs root: sudo vmpire-admin storage add {name} {folder}");
    }
    let folder = if folder.len() > 1 { folder.trim_end_matches('/') } else { folder };
    if !session {
        check_folder(folder)?;
    }
    let path = Path::new(folder);
    let existed = path.exists();
    if existed {
        if path.canonicalize()? != path {
            bail!("{folder} goes through a symbolic link; give the folder itself, {}", path.canonicalize()?.display());
        }
        if !is_empty(path)? {
            bail!("{folder} is not empty; give an empty or new folder, which may be beside other files: sudo vmpire-admin storage add {name} {folder}/vmpire");
        }
    }
    // everyone above must let QEMU and VMpire's service through
    for up in path.ancestors().skip(1).filter(|p| p.exists()) {
        if up.metadata()?.permissions().mode() & 0o001 == 0 && !session {
            bail!("{} cannot be entered by other users, so VMs could not reach their disks; chmod o+x it, or choose another folder", up.display());
        }
    }
    let mode = path.metadata().ok().map(|m| m.permissions());
    std::fs::DirBuilder::new().recursive(true).mode(0o755).create(path).with_context(|| format!("cannot make {folder}"))?;
    let mut new_rule = false;
    let r = (|| -> Result<String> {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o711))?;
        for sub in SUBS {
            let sub = path.join(sub);
            if !sub.exists() {
                std::fs::DirBuilder::new().create(&sub)?;
            }
            std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o711))?;
        }
        if root {
            new_rule = label(folder)?;
        }
        let mount = storage::mount_of(path);
        let done = Command::new(std::env::current_exe()?)
            .arg("--config")
            .arg(config_path)
            .args(["storage", "register", name, folder, &mount])
            .status()?;
        if !done.success() {
            bail!("the location was not added");
        }
        Ok(mount)
    })();
    let mount = match r {
        Ok(m) => m,
        Err(e) => {
            // as it was (only empty folders go)
            for sub in SUBS {
                let _ = std::fs::remove_dir(path.join(sub));
            }
            if let Some(m) = mode {
                let _ = std::fs::set_permissions(path, m);
            } else {
                let _ = std::fs::remove_dir(path);
            }
            if new_rule {
                let _ = run("semanage", &["fcontext", "-d", &pattern(folder)]);
                let _ = run("restorecon", &["-RF", folder]);
            }
            return Err(e);
        }
    };
    if mount == "/" || mount == "/var" {
        println!("note: {folder} is on the disk mounted at {mount}, not on one of its own");
    } else {
        println!("its disk is mounted at {mount}; VMpire will not use the location while it is not");
    }
    println!("only administrators can use it until it is opened to users on the Storage page");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders() {
        for ok in ["/srv/vms", "/data", "/mnt/big-disk/vm.images"] {
            check_folder(ok).unwrap();
        }
        for bad in ["srv", "/", "/home/me/vms", "/srv/../etc/x", "/srv/a b", "/tmp/x", "/srv/x;y"] {
            assert!(check_folder(bad).is_err(), "{bad}");
        }
    }
}
