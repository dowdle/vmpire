//! The hypervisor side: one libvirt connection, used from blocking threads.

use crate::spec::{VmSpec, esc};
use anyhow::{Context, Result, anyhow, bail};
use std::path::Path;
use std::sync::Mutex;
use virt::connect::Connect;
use virt::domain::{Domain, DomainState, DomainStateEnum};
use virt::enumutil::Enum;
use virt::storage_pool::StoragePool;
use virt::storage_vol::StorageVol;
use virt::sys;

pub const IMAGES_POOL: &str = "vmpire-images";
pub const ISO_POOL: &str = "vmpire-iso";
pub const TEMPLATES_POOL: &str = "vmpire-templates";

pub struct Hypervisor {
    uri: String,
    conn: Mutex<Option<Connect>>,
    jobs: Mutex<crate::moves::Jobs>,
    /// MAC addresses of deleted VMs, whose addresses may still be leased.
    pub(crate) gone: Mutex<std::collections::HashSet<String>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VmState {
    Running,
    Paused,
    ShutOff,
    ShuttingDown,
    Crashed,
    Suspended,
    Other,
}

impl VmState {
    fn from_libvirt(s: DomainStateEnum) -> VmState {
        match s {
            Enum::Known(DomainState::Running | DomainState::Blocked) => VmState::Running,
            Enum::Known(DomainState::Paused) => VmState::Paused,
            Enum::Known(DomainState::Shutdown) => VmState::ShuttingDown,
            Enum::Known(DomainState::Shutoff) => VmState::ShutOff,
            Enum::Known(DomainState::Crashed) => VmState::Crashed,
            Enum::Known(DomainState::PMSuspended) => VmState::Suspended,
            _ => VmState::Other,
        }
    }

    /// From libvirt's number (virDomainState).
    pub(crate) fn from_number(n: u32) -> VmState {
        match n {
            1 | 2 => VmState::Running,
            3 => VmState::Paused,
            4 => VmState::ShuttingDown,
            5 => VmState::ShutOff,
            6 => VmState::Crashed,
            7 => VmState::Suspended,
            _ => VmState::Other,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            VmState::Running => "running",
            VmState::Paused => "paused",
            VmState::ShutOff => "shut off",
            VmState::ShuttingDown => "shutting down",
            VmState::Crashed => "crashed",
            VmState::Suspended => "suspended",
            VmState::Other => "unknown",
        }
    }

    /// A short name without spaces (for URLs).
    pub fn slug(self) -> &'static str {
        match self {
            VmState::Running => "running",
            VmState::Paused => "paused",
            VmState::ShutOff => "off",
            VmState::ShuttingDown => "stopping",
            VmState::Crashed => "crashed",
            VmState::Suspended => "suspended",
            VmState::Other => "unknown",
        }
    }

    /// CSS class for the state badge.
    pub fn class(self) -> &'static str {
        match self {
            VmState::Running => "running",
            VmState::Paused | VmState::Suspended => "paused",
            VmState::ShuttingDown => "busy",
            VmState::Crashed => "crashed",
            _ => "off",
        }
    }

    pub fn is_active(self) -> bool {
        !matches!(self, VmState::ShutOff | VmState::Crashed | VmState::Other)
    }
}

#[derive(Debug, Clone)]
pub struct VmSummary {
    pub name: String,
    pub uuid: String,
    pub state: VmState,
    pub vcpus: u32,
    pub memory_mib: u64,
    pub autostart: bool,
}

impl VmSummary {
    pub fn memory(&self) -> String {
        if self.memory_mib >= 1024 && self.memory_mib % 1024 == 0 {
            format!("{} GiB", self.memory_mib / 1024)
        } else {
            format!("{} MiB", self.memory_mib)
        }
    }

    /// Which buttons make sense in this state.
    pub fn can(&self, a: &Action) -> bool {
        use VmState::*;
        match (a, self.state) {
            (Action::Start, ShutOff | Crashed) => true,
            (Action::Shutdown | Action::Reboot | Action::Pause, Running) => true,
            (Action::ForceOff, s) => s.is_active(),
            (Action::Resume, Paused) => true,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Start,
    Shutdown,
    ForceOff,
    Reboot,
    Pause,
    Resume,
}

impl Action {
    pub const ALL: [Action; 6] =
        [Action::Start, Action::Shutdown, Action::Reboot, Action::Pause, Action::Resume, Action::ForceOff];

    pub fn parse(s: &str) -> Option<Action> {
        Some(match s {
            "start" => Action::Start,
            "shutdown" => Action::Shutdown,
            "force-off" => Action::ForceOff,
            "reboot" => Action::Reboot,
            "pause" => Action::Pause,
            "resume" => Action::Resume,
            _ => return None,
        })
    }

    pub fn slug(self) -> &'static str {
        match self {
            Action::Start => "start",
            Action::Shutdown => "shutdown",
            Action::ForceOff => "force-off",
            Action::Reboot => "reboot",
            Action::Pause => "pause",
            Action::Resume => "resume",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Action::Start => "Start",
            Action::Shutdown => "Shut down",
            Action::ForceOff => "Force off",
            Action::Reboot => "Reboot",
            Action::Pause => "Pause",
            Action::Resume => "Resume",
        }
    }

    /// Actions that lose work in the guest ask first.
    pub fn confirm(self) -> Option<&'static str> {
        match self {
            Action::ForceOff => Some("Force off this VM? This is like pulling the power cord."),
            _ => None,
        }
    }
}

pub(crate) fn err(e: virt::error::Error) -> anyhow::Error {
    anyhow!("{}", e.message())
}

impl Hypervisor {
    pub fn new(uri: &str) -> Hypervisor {
        // libvirt would print every error to stderr, including expected ones
        // (such as looking up something not there yet); VMpire reports its own.
        virt::error::clear_error_callback();
        Hypervisor { uri: uri.into(), conn: Mutex::new(None), jobs: Default::default(), gone: Default::default() }
    }

    pub(crate) fn jobs(&self) -> std::sync::MutexGuard<'_, crate::moves::Jobs> {
        self.jobs.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn uri(&self) -> &str {
        &self.uri
    }

    /// Runs `f` with a live connection, (re)connecting when needed. Blocking.
    pub fn with<T>(&self, f: impl FnOnce(&Connect) -> Result<T>) -> Result<T> {
        let mut g = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let alive = g.as_ref().map(|c| c.is_alive().unwrap_or(false)).unwrap_or(false);
        if !alive {
            g.take();
            let c = Connect::open(Some(&self.uri))
                .map_err(err)
                .with_context(|| format!("cannot connect to libvirt at {}", self.uri))?;
            *g = Some(c);
        }
        f(g.as_ref().unwrap())
    }

    pub fn host_name(&self) -> Result<String> {
        self.with(|c| c.hostname().map_err(err))
    }

    pub fn list(&self) -> Result<Vec<VmSummary>> {
        self.with(|c| {
            let doms = c.list_all_domains(0).map_err(err)?;
            let mut out: Vec<VmSummary> = doms.iter().filter_map(|d| summary(d).ok()).collect();
            out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
            Ok(out)
        })
    }

    pub fn get(&self, uuid: &str) -> Result<VmSummary> {
        self.with(|c| {
            let d = c.lookup_domain_by_uuid_string(uuid).map_err(|_| anyhow!("no such VM"))?;
            summary(&d)
        })
    }

    /// VMpire's OS kind of a VM.
    pub fn os_kind(&self, uuid: &str) -> Result<String> {
        self.with(|c| {
            let d = c.lookup_domain_by_uuid_string(uuid).map_err(|_| anyhow!("no such VM"))?;
            Ok(crate::templates::os_kind(&d.xml_desc(sys::VIR_DOMAIN_XML_INACTIVE).map_err(err)?))
        })
    }

    /// Whether cloud-init sets up a VM's guest (it was made from a cloud
    /// image).
    pub fn uses_cloud_init(&self, uuid: &str) -> Result<bool> {
        self.with(|c| {
            let d = c.lookup_domain_by_uuid_string(uuid).map_err(|_| anyhow!("no such VM"))?;
            Ok(crate::images::uses_cloud_init(&d.xml_desc(sys::VIR_DOMAIN_XML_INACTIVE).map_err(err)?))
        })
    }

    pub fn act(&self, uuid: &str, action: Action) -> Result<()> {
        if action == Action::Start {
            self.not_busy(uuid)?;
        }
        self.with(|c| {
            let d = c.lookup_domain_by_uuid_string(uuid).map_err(|_| anyhow!("no such VM"))?;
            let now = summary(&d)?;
            if !now.can(&action) {
                return Err(anyhow!("{} is {}", now.name, now.state.label()));
            }
            if action == Action::Start {
                crate::storage::check_disks(c, &d.xml_desc(sys::VIR_DOMAIN_XML_INACTIVE).map_err(err)?)?;
            }
            let r = match action {
                Action::Start => d.create().map(|_| ()),
                Action::Shutdown => d.shutdown().map(|_| ()),
                Action::ForceOff => d.destroy().map(|_| ()),
                Action::Reboot => d.reboot(0).map(|_| ()),
                Action::Pause => d.suspend().map(|_| ()),
                Action::Resume => d.resume().map(|_| ()),
            };
            r.map_err(err)
        })
    }
}

#[derive(Debug, Clone)]
pub struct IsoFile {
    pub name: String,
    pub size: u64,
}

#[derive(Debug, Clone)]
pub struct DiskInfo {
    pub target: String,
    pub bus: String,
    pub cdrom: bool,
    pub source: Option<String>,
    /// Size in bytes, when the file is in a storage pool libvirt knows.
    pub capacity: Option<u64>,
    pub allocation: Option<u64>,
    pub boot_order: Option<u32>,
}

impl DiskInfo {
    /// The file name of the source (for the CD's ISO).
    pub fn file_name(&self) -> String {
        self.source.as_deref().and_then(|s| s.rsplit('/').next()).unwrap_or("").to_string()
    }
    pub fn grow_min(&self) -> u64 {
        self.capacity.map(|c| c / (1024 * 1024 * 1024) + 1).unwrap_or(1)
    }
}

#[derive(Debug, Clone)]
pub struct NicInfo {
    pub kind: String,
    pub source: String,
    pub model: String,
    pub mac: String,
    /// On a libvirt network with DHCP: the address it always gets (empty:
    /// any). None: it cannot have one.
    pub address: Option<String>,
}

#[derive(Debug, Clone)]
pub struct VmDetails {
    pub summary: VmSummary,
    pub os: String,
    pub firmware: String,
    pub machine: String,
    pub tpm: bool,
    pub disks: Vec<DiskInfo>,
    pub nics: Vec<NicInfo>,
    /// CPUs and memory in the stored definition (a running VM keeps the
    /// values it started with until it is started again).
    pub config_vcpus: u32,
    pub config_memory_mib: u64,
    /// The CPU type in the stored definition: its form value (empty if it
    /// is none of the choices) and how it is shown.
    pub cpu: String,
    pub cpu_label: String,
    /// Its memory is never merged with other VMs'.
    pub never_share: bool,
    /// It gives memory it has freed back to the host.
    pub give_back: bool,
    /// The CD boots before the disk.
    pub cd_first: bool,
    /// The template the VM was made from.
    pub template: Option<String>,
}

impl VmDetails {
    pub fn pending(&self) -> bool {
        self.summary.state.is_active()
            && (self.config_vcpus != self.summary.vcpus || self.config_memory_mib != self.summary.memory_mib)
    }
    pub fn config_memory_gib(&self) -> String {
        let g = self.config_memory_mib as f64 / 1024.0;
        if (g - g.round()).abs() < 1e-9 { format!("{}", g as u64) } else { format!("{g}") }
    }
    pub fn config_memory(&self) -> String {
        size_label(self.config_memory_mib * 1024 * 1024)
    }
    pub fn has_cd(&self) -> bool {
        self.disks.iter().any(|d| d.cdrom)
    }
}

/// What deleting a VM did with its disks.
#[derive(Debug, Default)]
pub struct DeleteReport {
    pub removed: Vec<String>,
    pub kept: Vec<String>,
}

impl IsoFile {
    pub fn size_label(&self) -> String {
        size_label(self.size)
    }
}

impl DiskInfo {
    pub fn capacity_label(&self) -> String {
        self.capacity.map(size_label).unwrap_or_default()
    }
    pub fn used_label(&self) -> String {
        self.allocation.map(size_label).unwrap_or_default()
    }
}

pub fn size_label(bytes: u64) -> String {
    const G: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= G {
        let g = b / G;
        if g >= 100.0 || (g - g.round()).abs() < 0.05 { format!("{:.0} GiB", g) } else { format!("{:.1} GiB", g) }
    } else if b >= 1024.0 * 1024.0 {
        format!("{:.0} MiB", b / (1024.0 * 1024.0))
    } else {
        format!("{:.0} KiB", b / 1024.0)
    }
}

impl Hypervisor {
    /// Makes sure VMpire's directory storage pools exist and are running.
    pub fn ensure_pools(&self, images: &Path, isos: &Path, templates: &Path) -> Result<()> {
        self.with(|c| {
            for (name, dir) in [(IMAGES_POOL, images), (ISO_POOL, isos), (TEMPLATES_POOL, templates)] {
                let pool = match c.lookup_storage_pool_by_name(name) {
                    Ok(p) => p,
                    Err(_) => {
                        // The ISO folder belongs to VMpire's own user: uploads are
                        // written there by vmpired itself.
                        let perms = if name == ISO_POOL {
                            let (uid, gid) = unsafe { (libc::geteuid(), libc::getegid()) };
                            format!("<permissions><mode>0755</mode><owner>{uid}</owner><group>{gid}</group></permissions>")
                        } else {
                            String::new()
                        };
                        let xml = format!(
                            "<pool type='dir'><name>{name}</name><target><path>{}</path>{perms}</target></pool>",
                            esc(&dir.to_string_lossy())
                        );
                        let p = c.define_storage_pool_xml(&xml, 0).map_err(err).with_context(|| format!("cannot define storage pool {name}"))?;
                        p.build(0).map_err(err).with_context(|| format!("cannot create {}", dir.display()))?;
                        let _ = p.set_autostart(true);
                        p
                    }
                };
                if !pool.is_active().map_err(err)? {
                    pool.create(0).map_err(err).with_context(|| format!("cannot start storage pool {name}"))?;
                }
            }
            Ok(())
        })
    }

    pub(crate) fn pool(c: &Connect, name: &str) -> Result<StoragePool> {
        c.lookup_storage_pool_by_name(name).map_err(|_| anyhow!("storage pool {name} is missing"))
    }

    pub fn isos(&self) -> Result<Vec<IsoFile>> {
        self.with(|c| {
            let p = Self::pool(c, ISO_POOL)?;
            let _ = p.refresh(0);
            let mut out: Vec<IsoFile> = p
                .list_all_volumes(0)
                .map_err(err)?
                .iter()
                .filter_map(|v| {
                    let name = v.name().ok()?;
                    if name.starts_with('.') {
                        return None;
                    }
                    Some(IsoFile { name, size: v.info().map(|i| i.capacity).unwrap_or(0) })
                })
                .collect();
            out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
            Ok(out)
        })
    }

    pub fn iso_path(&self, name: &str) -> Result<String> {
        self.with(|c| {
            let p = Self::pool(c, ISO_POOL)?;
            let _ = p.refresh(0);
            let v = p.lookup_storage_vol_by_name(name).map_err(|_| anyhow!("no ISO named {name}"))?;
            v.path().map_err(err)
        })
    }

    pub fn delete_iso(&self, name: &str) -> Result<()> {
        self.with(|c| {
            let p = Self::pool(c, ISO_POOL)?;
            let v = p.lookup_storage_vol_by_name(name).map_err(|_| anyhow!("no ISO named {name}"))?;
            v.delete(0).map_err(err)
        })
    }

    pub fn refresh_isos(&self) -> Result<()> {
        self.with(|c| Self::pool(c, ISO_POOL)?.refresh(0).map_err(err))
    }

    /// Names of the running libvirt virtual networks.
    pub fn networks(&self) -> Result<Vec<String>> {
        self.with(|c| {
            let mut v: Vec<String> = c
                .list_all_networks(sys::VIR_CONNECT_LIST_NETWORKS_ACTIVE)
                .map_err(err)?
                .iter()
                .filter_map(|n| n.name().ok())
                .collect();
            v.sort();
            Ok(v)
        })
    }

    /// The host's bridges that VMs can be put on: those connected to a
    /// network card of the host, without those a running virtual network
    /// uses (that network is offered instead).
    pub fn bridges(&self) -> Result<Vec<String>> {
        let used: Vec<String> = self.with(|c| {
            Ok(c.list_all_networks(sys::VIR_CONNECT_LIST_NETWORKS_ACTIVE)
                .map_err(err)?
                .iter()
                .filter_map(|n| n.bridge_name().ok())
                .collect())
        })?;
        let mut v = uplinked_bridges(std::path::Path::new("/sys/class/net"));
        v.retain(|b| !used.contains(b));
        Ok(v)
    }

    /// Creates the VM's disk (in a location's pool) and defines it; returns
    /// its UUID.
    pub fn create_vm(&self, spec: &VmSpec, start: bool, images: &str) -> Result<String> {
        spec.check()?;
        self.with(|c| {
            if c.lookup_domain_by_name(&spec.name).is_ok() {
                bail!("there is already a VM named {}", spec.name);
            }
            let pool = Self::pool(c, images)?;
            let vol_name = format!("{}.qcow2", spec.name);
            if pool.lookup_storage_vol_by_name(&vol_name).is_ok() {
                bail!("a disk image named {vol_name} already exists");
            }
            let vol_xml = format!(
                "<volume><name>{}</name><capacity unit='GiB'>{}</capacity><allocation>0</allocation>                 <target><format type='qcow2'/></target></volume>",
                esc(&vol_name),
                spec.disk_gib
            );
            let vol = StorageVol::create_xml(&pool, &vol_xml, 0).map_err(err).context("cannot create the disk image")?;
            let path = vol.path().map_err(err)?;
            let dom = match c.define_domain_xml(&spec.domain_xml(&path)) {
                Ok(d) => d,
                Err(e) => {
                    let _ = vol.delete(0);
                    return Err(err(e)).context("libvirt refused the VM definition");
                }
            };
            let uuid = dom.uuid_string().map_err(err)?;
            if start {
                dom.create().map_err(err).context("the VM was created but did not start")?;
            }
            Ok(uuid)
        })
    }

    pub fn details(&self, uuid: &str) -> Result<VmDetails> {
        self.with(|c| {
            let d = c.lookup_domain_by_uuid_string(uuid).map_err(|_| anyhow!("no such VM"))?;
            let sum = summary(&d)?;
            let xml = d.xml_desc(sys::VIR_DOMAIN_XML_INACTIVE).map_err(err)?;
            let doc = roxmltree::Document::parse(&xml)?;
            let root = doc.root_element();
            // libvirt's own elements have no namespace (VMpire's metadata does)
            let os = root.children().find(|n| n.tag_name().name() == "os" && n.tag_name().namespace().is_none());
            let os_type = os.and_then(|o| o.children().find(|n| n.has_tag_name("type")));
            let machine = os_type.and_then(|t| t.attribute("machine")).unwrap_or("").to_string();
            let efi = os.and_then(|o| o.attribute("firmware")) == Some("efi")
                || os.map(|o| o.children().any(|n| n.has_tag_name("loader"))).unwrap_or(false);
            let secure = os
                .map(|o| o.descendants().any(|n| n.has_tag_name("feature") && n.attribute("name") == Some("secure-boot") && n.attribute("enabled") == Some("yes")))
                .unwrap_or(false);
            let firmware = match (efi, secure) {
                (true, true) => "UEFI with Secure Boot",
                (true, false) => "UEFI",
                _ => "BIOS",
            }
            .to_string();
            let vmos = root
                .descendants()
                .find(|n| n.tag_name().name() == "os" && n.tag_name().namespace() == Some("https://github.com/dowdle/vmpire"))
                .and_then(|n| n.text())
                .and_then(crate::spec::OsKind::parse)
                .map(|o| o.label().to_string())
                .unwrap_or_else(|| "not set".into());
            let devices = root.children().find(|n| n.has_tag_name("devices"));
            let mut disks = Vec::new();
            let mut nics = Vec::new();
            let mut tpm = false;
            if let Some(devs) = devices {
                for n in devs.children().filter(|n| n.is_element()) {
                    match n.tag_name().name() {
                        "disk" => {
                            let target = n.children().find(|x| x.has_tag_name("target"));
                            let source = n
                                .children()
                                .find(|x| x.has_tag_name("source"))
                                .and_then(|s| s.attribute("file").or(s.attribute("dev")))
                                .map(String::from);
                            let (capacity, allocation) = source
                                .as_deref()
                                .and_then(|p| c.lookup_storage_vol_by_path(p).ok())
                                .and_then(|v| v.info().ok())
                                .map(|i| (Some(i.capacity), Some(i.allocation)))
                                .unwrap_or((None, None));
                            disks.push(DiskInfo {
                                target: target.and_then(|t| t.attribute("dev")).unwrap_or("").into(),
                                bus: target.and_then(|t| t.attribute("bus")).unwrap_or("").into(),
                                cdrom: n.attribute("device") == Some("cdrom"),
                                source,
                                capacity,
                                allocation,
                                boot_order: n
                                    .children()
                                    .find(|x| x.has_tag_name("boot"))
                                    .and_then(|b| b.attribute("order"))
                                    .and_then(|o| o.parse().ok()),
                            });
                        }
                        "interface" => {
                            let kind = n.attribute("type").unwrap_or("").to_string();
                            let source = n
                                .children()
                                .find(|x| x.has_tag_name("source"))
                                .and_then(|s| s.attribute("network").or(s.attribute("bridge")).or(s.attribute("dev")))
                                .unwrap_or(if kind == "user" { "user-mode (passt)" } else { "" })
                                .to_string();
                            let mac = n.children().find(|x| x.has_tag_name("mac")).and_then(|m| m.attribute("address")).unwrap_or("").to_string();
                            let address = (kind == "network").then(|| crate::addresses::fixed(c, &source, &mac)).flatten();
                            nics.push(NicInfo {
                                address,
                                kind,
                                source,
                                model: n.children().find(|x| x.has_tag_name("model")).and_then(|m| m.attribute("type")).unwrap_or("").into(),
                                mac,
                            });
                        }
                        "tpm" => tpm = true,
                        _ => {}
                    }
                }
            }
            let el = |name: &str| root.children().find(|n| n.tag_name().name() == name && n.tag_name().namespace().is_none());
            let config_vcpus = el("vcpu").and_then(|n| n.text()).and_then(|t| t.trim().parse().ok()).unwrap_or(sum.vcpus);
            let config_memory_mib = el("memory")
                .and_then(|n| n.text())
                .and_then(|t| t.trim().parse::<u64>().ok())
                .map(|kib| kib / 1024)
                .unwrap_or(sum.memory_mib);
            let first_cd = disks.iter().filter(|d| d.cdrom).filter_map(|d| d.boot_order).min();
            let first_disk = disks.iter().filter(|d| !d.cdrom).filter_map(|d| d.boot_order).min();
            let cd_first = matches!((first_cd, first_disk), (Some(a), Some(b)) if a < b) || (first_cd.is_some() && first_disk.is_none());
            let template = crate::templates::made_from(&xml);
            let cpu = crate::cpu::CpuType::of(root);
            let cpu_label = cpu.as_ref().map(|t| t.label()).unwrap_or_else(|| crate::cpu::describe(root));
            let cpu = cpu.map(|t| t.slug()).unwrap_or_default();
            Ok(VmDetails { summary: sum, os: vmos, firmware, machine, tpm, disks, nics, config_vcpus, config_memory_mib, cpu, cpu_label, never_share: crate::memory::never_shared(root), give_back: crate::memory::gives_back(root), cd_first, template })
        })
    }

    /// A connection to the running VM's display (VNC protocol), straight
    /// from libvirt: no VNC port is involved. VMpire has already checked
    /// the user, so the VNC password (if any) is skipped.
    pub fn open_console(&self, uuid: &str) -> Result<std::os::unix::net::UnixStream> {
        use std::os::fd::FromRawFd;
        self.with(|c| {
            let d = c.lookup_domain_by_uuid_string(uuid).map_err(|_| anyhow!("no such VM"))?;
            let sum = summary(&d)?;
            if !sum.state.is_active() {
                bail!("{} is {}", sum.name, sum.state.label());
            }
            let fd = d
                .open_graphics_fd(0, sys::VIR_DOMAIN_OPEN_GRAPHICS_SKIPAUTH)
                .map_err(err)
                .context("cannot open the VM's display")?;
            // SAFETY: libvirt hands us a new socket that nothing else owns.
            Ok(unsafe { std::os::unix::net::UnixStream::from_raw_fd(fd as i32) })
        })
    }

    /// Deletes a shut-off VM. With `delete_disks`, also deletes its disk
    /// images, but only those in VMpire's storage locations; ISOs and disks
    /// kept elsewhere are never deleted.
    pub fn delete_vm(&self, uuid: &str, delete_disks: bool) -> Result<DeleteReport> {
        self.not_busy(uuid)?;
        self.with(|c| {
            let d = c.lookup_domain_by_uuid_string(uuid).map_err(|_| anyhow!("no such VM"))?;
            let sum = summary(&d)?;
            if sum.state.is_active() {
                bail!("{} is {}; shut it down first", sum.name, sum.state.label());
            }
            let xml = d.xml_desc(sys::VIR_DOMAIN_XML_INACTIVE).map_err(err)?;
            let doc = roxmltree::Document::parse(&xml)?;
            let files: Vec<String> = doc
                .descendants()
                .filter(|n| n.has_tag_name("disk") && n.attribute("device") == Some("disk"))
                .filter_map(|n| n.children().find(|x| x.has_tag_name("source")).and_then(|s| s.attribute("file")).map(String::from))
                .collect();
            let pools = crate::storage::known_pools(c)?;
            let ours = |f: &str| crate::storage::pool_of(&pools, f).filter(|p| crate::storage::is_images_pool(&p.name));
            if delete_disks {
                // an image that cannot be reached now would be left behind
                for f in &files {
                    if let Some(p) = ours(f)
                        && (!p.active || p.pool.refresh(0).is_err())
                    {
                        bail!("its disk image {f} cannot be reached (is the disk of its storage location mounted?); to delete the VM anyway, leave its disk images");
                    }
                }
            }
            let flags = sys::VIR_DOMAIN_UNDEFINE_MANAGED_SAVE
                | sys::VIR_DOMAIN_UNDEFINE_SNAPSHOTS_METADATA
                | sys::VIR_DOMAIN_UNDEFINE_NVRAM
                | sys::VIR_DOMAIN_UNDEFINE_CHECKPOINTS_METADATA
                | sys::VIR_DOMAIN_UNDEFINE_TPM;
            let cards = crate::addresses::cards(&xml).unwrap_or_default();
            d.undefine_flags(flags).map_err(err)?;
            crate::addresses::forget(c, &cards);
            self.gone.lock().unwrap_or_else(|p| p.into_inner()).extend(cards.into_iter().map(|x| x.0));
            let mut report = DeleteReport::default();
            for f in files {
                if delete_disks && ours(&f).is_some() {
                    match c.lookup_storage_vol_by_path(&f).and_then(|v| v.delete(0)) {
                        Ok(()) => report.removed.push(f),
                        Err(e) => report.kept.push(format!("{f} (could not delete: {})", e.message())),
                    }
                } else {
                    report.kept.push(f);
                }
            }
            Ok(report)
        })
    }
}

pub(crate) fn summary(d: &Domain) -> Result<VmSummary> {
    let info = d.info().map_err(err)?;
    let (state, _) = d.state().map_err(err)?;
    Ok(VmSummary {
        name: d.name().map_err(err)?,
        uuid: d.uuid_string().map_err(err)?,
        state: VmState::from_libvirt(state),
        vcpus: info.nr_virt_cpu,
        memory_mib: info.max_mem / 1024,
        autostart: d.autostart().unwrap_or(false),
    })
}

/// The bridges under `net` (/sys/class/net) with a port that is a network
/// card, or a bond, team or VLAN on one. VMs' and containers' own ports do not
/// count, so the private bridges of container engines are left out.
fn uplinked_bridges(net: &std::path::Path) -> Vec<String> {
    let names = |p: &std::path::Path| -> Vec<String> {
        std::fs::read_dir(p).into_iter().flatten().flatten().filter_map(|e| e.file_name().into_string().ok()).collect()
    };
    let mut v: Vec<String> = names(net)
        .into_iter()
        .filter(|b| net.join(b).join("bridge").is_dir())
        .filter(|b| {
            names(&net.join(b).join("brif")).iter().any(|port| {
                let port = net.join(port);
                port.join("device").exists() || names(&port).iter().any(|f| f.starts_with("lower_"))
            })
        })
        .collect();
    v.sort();
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bridges_with_an_uplink() {
        let t = std::env::temp_dir().join(format!("vmpire-bridges-{}", std::process::id()));
        let dir = |p: &str| std::fs::create_dir_all(t.join(p)).unwrap();
        // br0: a network card; br1: a VLAN; docker0: a container; br2: nothing
        for d in [
            "enp1s0/device", "vlan5/lower_enp1s0", "veth1", "br0/bridge", "br0/brif/enp1s0", "br0/brif/veth1",
            "br1/bridge", "br1/brif/vlan5", "docker0/bridge", "docker0/brif/veth1", "br2/bridge", "br2/brif",
        ] {
            dir(d);
        }
        let found = uplinked_bridges(&t);
        std::fs::remove_dir_all(&t).unwrap();
        assert_eq!(found, ["br0", "br1"]);
    }

    /// libvirt's built-in test driver has one running VM named "test".
    #[test]
    fn test_driver() {
        let hv = Hypervisor::new("test:///default");
        let vms = hv.list().unwrap();
        let t = vms.iter().find(|v| v.name == "test").unwrap();
        assert_eq!(t.state, VmState::Running);
        hv.act(&t.uuid, Action::Pause).unwrap();
        assert_eq!(hv.get(&t.uuid).unwrap().state, VmState::Paused);
        hv.act(&t.uuid, Action::Resume).unwrap();
        hv.act(&t.uuid, Action::ForceOff).unwrap();
        assert_eq!(hv.get(&t.uuid).unwrap().state, VmState::ShutOff);
        hv.act(&t.uuid, Action::Start).unwrap();
        assert_eq!(hv.get(&t.uuid).unwrap().state, VmState::Running);
    }
}
