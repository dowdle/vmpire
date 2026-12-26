//! A shut-off VM's disk as a file to download. The helper service converts
//! it, whole (with what a linked clone shares with its template), into a
//! folder made for it in the ISO folder, where the web service can write.
//! The file is only for those who manage the VM, and goes after a day.

use crate::helper::{Helper, Request};
use crate::hv::{Hypervisor, size_label};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// What the folders' names start with. (Hidden: libvirt does not list them.)
const FOLDER: &str = ".export-";

/// How long a file is kept, in seconds.
const KEPT: i64 = 24 * 3600;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Format {
    Qcow2,
    Vmdk,
    Vhdx,
}

impl Format {
    pub fn parse(s: &str) -> Result<Format> {
        Ok(match s {
            "qcow2" => Format::Qcow2,
            "vmdk" => Format::Vmdk,
            "vhdx" => Format::Vhdx,
            _ => bail!("choose qcow2, VMDK or VHDX"),
        })
    }

    /// qemu-img's name for it, and the file name's ending.
    pub fn slug(self) -> &'static str {
        match self {
            Format::Qcow2 => "qcow2",
            Format::Vmdk => "vmdk",
            Format::Vhdx => "vhdx",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Format::Qcow2 => "qcow2",
            Format::Vmdk => "VMDK",
            Format::Vhdx => "VHDX",
        }
    }

    /// Options for making one.
    pub fn options(self) -> Option<&'static str> {
        // (its usual blocks, of up to 32 MiB, make files of scattered data large)
        (self == Format::Vhdx).then_some("subformat=dynamic,block_size=1M")
    }

    /// Options for measuring, as qcow2, how much one takes at most.
    pub fn measured_as(self) -> &'static str {
        if self == Format::Vhdx { "cluster_size=1M" } else { "cluster_size=64k" }
    }
}

fn new_folder() -> String {
    format!("{FOLDER}{:032x}", rand::random::<u128>())
}

pub fn valid_folder(name: &str) -> bool {
    name.strip_prefix(FOLDER).is_some_and(|r| r.len() == 32 && r.chars().all(|c| c.is_ascii_hexdigit()))
}

/// The file's name: the one it is downloaded as. (A VMDK has it inside.)
pub fn file_name(vm: &str, disk: &str, format: Format) -> String {
    let plain = |s: &str| -> String { s.chars().take(64).map(|c| if c.is_ascii_alphanumeric() || "_-.".contains(c) { c } else { '_' }).collect() };
    format!("{}-{}.{}", plain(vm).trim_start_matches('.'), plain(disk), format.slug())
}

/// A file that can be downloaded.
#[derive(Debug, Clone, PartialEq)]
pub struct Export {
    folder: PathBuf,
    pub name: String,
    pub size: u64,
    made: i64,
}

impl Export {
    pub fn path(&self) -> PathBuf {
        self.folder.join(&self.name)
    }
    pub fn size_label(&self) -> String {
        size_label(self.size)
    }
    pub fn until(&self) -> String {
        crate::log::local(self.made + KEPT, c"%Y-%m-%d %H:%M")
    }
    /// Names this very file, for a download that is resumed.
    pub fn tag(&self) -> String {
        format!("\"{}\"", self.folder.file_name().unwrap_or_default().to_string_lossy().trim_start_matches(FOLDER))
    }
}

/// The files there are, by the VM's UUID: one for each VM. (A download
/// that runs when its file is removed still gets all of it.)
#[derive(Default)]
pub struct Exports(Mutex<HashMap<String, Export>>);

impl Exports {
    fn map(&self) -> std::sync::MutexGuard<'_, HashMap<String, Export>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }
    pub fn get(&self, uuid: &str) -> Option<Export> {
        self.map().get(&uuid.to_ascii_lowercase()).cloned()
    }
    fn put(&self, uuid: &str, e: Export) {
        if let Some(old) = self.map().insert(uuid.to_ascii_lowercase(), e) {
            discard(&old.folder);
        }
    }
    pub fn remove(&self, uuid: &str) -> bool {
        let e = self.map().remove(&uuid.to_ascii_lowercase());
        if let Some(e) = &e {
            discard(&e.folder);
        }
        e.is_some()
    }
    /// Removes those that are a day old.
    pub fn prune(&self, now: i64) {
        self.map().retain(|_, e| {
            let keep = now < e.made + KEPT;
            if !keep {
                discard(&e.folder);
            }
            keep
        });
    }
}

fn discard(folder: &Path) {
    if let Err(e) = std::fs::remove_dir_all(folder)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        eprintln!("vmpired: cannot remove {}: {e}", folder.display());
    }
}

/// Removes what a vmpired that stopped left in the ISO folder.
pub fn tidy(isos: &Path) {
    for e in std::fs::read_dir(isos).into_iter().flatten().flatten() {
        if valid_folder(&e.file_name().to_string_lossy()) && e.file_type().is_ok_and(|t| t.is_dir()) {
            discard(&e.path());
        }
    }
}

/// The part of a file of `size` bytes that a Range header asks for: the
/// first byte and how many. None: the whole file. Err: there is no such part.
pub fn range(header: Option<&str>, size: u64) -> std::result::Result<Option<(u64, u64)>, ()> {
    let Some((from, to)) = header.and_then(|h| h.strip_prefix("bytes=")).and_then(|r| r.split_once('-')) else { return Ok(None) };
    // (several parts, or the last so many bytes: the whole file will do)
    let Ok(from) = from.parse::<u64>() else { return Ok(None) };
    let to = if to.is_empty() { u64::MAX } else if let Ok(t) = to.parse::<u64>() { t } else { return Ok(None) };
    if from >= size {
        return Err(());
    }
    if to < from {
        return Ok(None);
    }
    Ok(Some((from, to.min(size - 1) - from + 1)))
}

impl Hypervisor {
    /// Starts converting a shut-off VM's disk into a file to download.
    /// `done` is told how it ended.
    pub fn export_disk(self: &Arc<Self>, helper: &Helper, exports: Arc<Exports>, isos: &Path, uuid: &str, target: &str, format: Format, done: impl FnOnce(&std::result::Result<String, String>) + Send + 'static) -> Result<String> {
        self.ready(helper, uuid, target)?;
        let name = file_name(&self.get(uuid)?.name, target, format);
        let folder = new_folder();
        let dir = isos.join(&folder);
        let (hv, helper, vm, disk) = (self.clone(), helper.clone(), uuid.to_string(), target.to_string());
        let what = format!("exporting {} as {}", target, format.label());
        let doing = what.clone();
        let work = move |tell: &dyn Fn(&str, u64)| {
            let r = (|| {
                // (the last one goes first: it takes room)
                exports.remove(&vm);
                // (the tools' account passes through the folder; the file can
                // be read by nobody else)
                std::fs::DirBuilder::new().mode(0o711).create(&dir).with_context(|| format!("cannot make a folder in {}", dir.parent().unwrap_or(&dir).display()))?;
                std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(dir.join(&name))?;
                let r = Request::Export { vm: vm.clone(), disk: disk.clone(), into: folder, format };
                helper.ask(&r, |s| {
                    if let Some(p) = s.strip_suffix('%').and_then(|p| p.parse().ok()) {
                        tell(&doing, p);
                    } else {
                        tell(&format!("{doing} ({s})"), 0);
                    }
                })?;
                let size = std::fs::metadata(dir.join(&name))?.len();
                // (the VM may have been deleted from outside meanwhile)
                hv.get(&vm)?;
                Ok(Export { folder: dir.clone(), name, size, made: crate::db::now() })
            })();
            match r {
                Ok(e) => {
                    let m = format!("Exported {disk} as {} ({}). Download it under Disks and CD.", e.name, e.size_label());
                    exports.put(&vm, e);
                    Ok(m)
                }
                Err(e) => {
                    discard(&dir);
                    Err(anyhow::Error::context(e, format!("cannot export {disk}")))
                }
            }
        };
        self.in_background(uuid, &what, work, done)?;
        Ok(format!("Started {what}."))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        let f = new_folder();
        assert!(valid_folder(&f) && !valid_folder(".export-../x") && !valid_folder(".image-0123456789abcdef") && !valid_folder(".export-"));
        assert_eq!(file_name("web 1", "vda", Format::Vmdk), "web_1-vda.vmdk");
        assert_eq!(file_name("../../etc/x\"y", "vda", Format::Qcow2), "_.._etc_x_y-vda.qcow2");
        assert!(Format::parse("raw").is_err());
        for f in [Format::Qcow2, Format::Vmdk, Format::Vhdx] {
            assert_eq!(Format::parse(f.slug()).unwrap(), f);
        }
    }

    #[test]
    fn parts_of_a_file() {
        assert_eq!(range(None, 100), Ok(None));
        assert_eq!(range(Some("bytes=0-"), 100), Ok(Some((0, 100))));
        assert_eq!(range(Some("bytes=40-"), 100), Ok(Some((40, 60))));
        assert_eq!(range(Some("bytes=40-49"), 100), Ok(Some((40, 10))));
        assert_eq!(range(Some("bytes=40-4000"), 100), Ok(Some((40, 60))));
        assert_eq!(range(Some("bytes=100-"), 100), Err(()));
        for whole in ["bytes=-5", "bytes=0-1,4-5", "lines=1-2", "bytes=9-3", "x"] {
            assert_eq!(range(Some(whole), 100), Ok(None), "{whole}");
        }
    }

    #[test]
    fn kept_for_a_day() {
        let isos = std::env::temp_dir().join(format!("vmpire-export-{}", std::process::id()));
        let make = |made: i64| {
            let folder = isos.join(new_folder());
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("a-vda.qcow2"), "x").unwrap();
            Export { folder, name: "a-vda.qcow2".into(), size: 1, made }
        };
        let x = Exports::default();
        let (a, b, c) = (make(1000), make(2000), make(3000));
        x.put("AB", a.clone());
        x.put("ab", b.clone());
        assert!(!a.path().exists() && b.path().exists(), "a new one replaces the old");
        x.prune(2000 + KEPT - 1);
        assert_eq!(x.get("ab"), Some(b.clone()));
        x.prune(2000 + KEPT);
        assert!(x.get("ab").is_none() && !b.path().exists() && !x.remove("ab"));
        std::fs::write(isos.join("x.iso"), "x").unwrap();
        tidy(&isos);
        assert!(!c.path().exists() && isos.join("x.iso").exists());
        std::fs::remove_dir_all(&isos).unwrap();
    }
}
