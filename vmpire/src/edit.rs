//! Changing a VM's hardware. Settings stored in libvirt's definition are
//! edited by replacing only the XML elements concerned (the rest of the
//! definition stays as libvirt wrote it); where QEMU can apply a change to
//! a running VM (CD media, growing a disk, adding devices), it is applied
//! live too.

use crate::hv::{Hypervisor, err, summary};
use crate::spec::esc;
use anyhow::{Context, Result, anyhow, bail};
use roxmltree::{Document, Node};
use virt::connect::Connect;
use virt::domain::Domain;
use virt::storage_vol::StorageVol;
use virt::sys;

#[derive(Debug, Clone)]
pub enum Edit {
    CpuMemory { vcpus: u32, memory_mib: u64 },
    Cpu(crate::cpu::CpuType),
    Autostart(bool),
    /// Never merge its memory with other VMs'.
    NeverShare(bool),
    /// Give memory it has freed back to the host.
    GiveBack(bool),
    /// A new disk, in a storage location's pool.
    AddDisk { gib: u64, pool: String },
    GrowDisk { target: String, gib: u64 },
    RemoveDisk { target: String, delete_image: bool },
    /// Insert an ISO (its path) or, with None, eject.
    Cd { target: String, iso: Option<String> },
    RemoveCd { target: String },
    AddCd,
    AddNic { net: crate::spec::Net },
    RemoveNic { mac: String },
    /// Boot from the CD first instead of the first disk.
    BootCdFirst(bool),
}

const GIB: u64 = 1024 * 1024 * 1024;

/// libvirt's own elements (VMpire's metadata has a namespace).
pub(crate) fn is(n: &Node, name: &str) -> bool {
    n.is_element() && n.tag_name().name() == name && n.tag_name().namespace().is_none()
}

pub(crate) fn child<'a, 'i>(n: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    n.children().find(|c| is(c, name))
}

pub(crate) fn devices<'a, 'i>(doc: &'a Document<'i>) -> Result<Node<'a, 'i>> {
    child(doc.root_element(), "devices").ok_or_else(|| anyhow!("the VM has no devices section"))
}

pub(crate) fn disk_target(n: Node) -> Option<String> {
    child(n, "target").and_then(|t| t.attribute("dev")).map(String::from)
}

fn find_disk<'a, 'i>(doc: &'a Document<'i>, target: &str) -> Result<Node<'a, 'i>> {
    devices(doc)?
        .children()
        .find(|n| is(n, "disk") && disk_target(*n).as_deref() == Some(target))
        .ok_or_else(|| anyhow!("no disk {target}"))
}

/// Applies (byte range, replacement) pairs to a text.
pub(crate) fn splice(text: &str, mut edits: Vec<(std::ops::Range<usize>, String)>) -> String {
    edits.sort_by_key(|(r, _)| std::cmp::Reverse(r.start));
    let mut s = text.to_string();
    for (r, new) in edits {
        s.replace_range(r, &new);
    }
    s
}

/// The next free device name for a bus: vda, vdb… or sda, sdb…
fn next_target(doc: &Document, bus: &str) -> Result<String> {
    let prefix = if bus == "virtio" { "vd" } else { "sd" };
    let used: Vec<String> = doc
        .descendants()
        .filter(|n| is(n, "disk"))
        .filter_map(disk_target)
        .collect();
    for c in 'a'..='z' {
        let t = format!("{prefix}{c}");
        if !used.contains(&t) {
            return Ok(t);
        }
    }
    bail!("no free device names left on the {bus} bus")
}

pub fn check_cpu_memory(vcpus: u32, memory_mib: u64) -> Result<()> {
    if !(1..=256).contains(&vcpus) {
        bail!("CPUs must be between 1 and 256");
    }
    if !(128..=4 * 1024 * 1024).contains(&memory_mib) {
        bail!("memory must be between 128 MiB and 4 TiB");
    }
    Ok(())
}

impl Hypervisor {
    pub fn edit(&self, uuid: &str, edit: Edit) -> Result<String> {
        self.not_busy(uuid)?;
        self.edit_now(uuid, edit)
    }

    /// The same as part of a job the VM is busy with.
    pub(crate) fn edit_now(&self, uuid: &str, edit: Edit) -> Result<String> {
        self.with(|c| {
            let d = c.lookup_domain_by_uuid_string(uuid).map_err(|_| anyhow!("no such VM"))?;
            let running = summary(&d)?.state.is_active();
            let xml = d.xml_desc(sys::VIR_DOMAIN_XML_INACTIVE).map_err(err)?;
            let doc = Document::parse(&xml)?;
            let later = if running { " It takes effect when the VM is next started." } else { "" };
            let both = sys::VIR_DOMAIN_DEVICE_MODIFY_CONFIG | if running { sys::VIR_DOMAIN_DEVICE_MODIFY_LIVE } else { 0 };
            match edit {
                Edit::CpuMemory { vcpus, memory_mib } => {
                    check_cpu_memory(vcpus, memory_mib)?;
                    let root = doc.root_element();
                    let mut edits = Vec::new();
                    let vcpu = child(root, "vcpu").ok_or_else(|| anyhow!("no vcpu element"))?;
                    edits.push((vcpu.range(), format!("<vcpu placement='static'>{vcpus}</vcpu>")));
                    let kib = memory_mib * 1024;
                    let mem = child(root, "memory").ok_or_else(|| anyhow!("no memory element"))?;
                    edits.push((mem.range(), format!("<memory unit='KiB'>{kib}</memory>")));
                    if let Some(cur) = child(root, "currentMemory") {
                        edits.push((cur.range(), format!("<currentMemory unit='KiB'>{kib}</currentMemory>")));
                    }
                    define(c, &splice(&xml, edits))?;
                    Ok(format!("Set {vcpus} CPUs and {} of memory.{later}", crate::hv::size_label(memory_mib * 1024 * 1024)))
                }
                Edit::Cpu(cpu) => {
                    let e = crate::cpu::edit(&xml, doc.root_element(), &cpu)?;
                    define(c, &splice(&xml, vec![e]))?;
                    Ok(format!("Set the CPU type.{later}"))
                }
                Edit::Autostart(on) => {
                    d.set_autostart(on).map_err(err)?;
                    Ok(if on { "The VM will start when the host starts." } else { "The VM will not start with the host." }.into())
                }
                Edit::NeverShare(on) => {
                    define(c, &splice(&xml, crate::memory::set_never_shared(&xml, doc.root_element(), on)?))?;
                    let what = if on { "The VM's memory is never shared with other VMs." } else { "The VM's memory may be shared with other VMs." };
                    Ok(format!("{what}{later}"))
                }
                Edit::GiveBack(on) => {
                    define(c, &splice(&xml, crate::memory::set_gives_back(&xml, &doc, on)?))?;
                    let what = if on { "The VM gives memory it has freed back to the host." } else { "The VM keeps memory it has freed." };
                    Ok(format!("{what}{later}"))
                }
                Edit::AddDisk { gib, pool } => {
                    if !(1..=64 * 1024).contains(&gib) {
                        bail!("the disk must be between 1 GiB and 64 TiB");
                    }
                    let name = summary(&d)?.name;
                    // same bus as the VM's first disk
                    let bus = devices(&doc)?
                        .children()
                        .find(|n| is(n, "disk") && n.attribute("device") == Some("disk"))
                        .and_then(|n| child(n, "target"))
                        .and_then(|t| t.attribute("bus"))
                        .unwrap_or("virtio")
                        .to_string();
                    let target = next_target(&doc, &bus)?;
                    let pool = Hypervisor::pool(c, &pool)?;
                    let vol_name = (2..100)
                        .map(|i| format!("{name}-disk{i}.qcow2"))
                        .find(|v| pool.lookup_storage_vol_by_name(v).is_err())
                        .ok_or_else(|| anyhow!("too many disks"))?;
                    let vol = StorageVol::create_xml(
                        &pool,
                        &format!(
                            "<volume><name>{}</name><capacity unit='GiB'>{gib}</capacity><allocation>0</allocation>\
                             <target><format type='qcow2'/></target></volume>",
                            esc(&vol_name)
                        ),
                        0,
                    )
                    .map_err(err)
                    .context("cannot create the disk image")?;
                    let path = vol.path().map_err(err)?;
                    let dev = format!(
                        "<disk type='file' device='disk'><driver name='qemu' type='qcow2' discard='unmap'/>\
                         <source file='{}'/><target dev='{target}' bus='{bus}'/></disk>",
                        esc(&path)
                    );
                    // SATA cannot be added to a running VM; virtio usually can.
                    let live = running && bus == "virtio";
                    let flags = sys::VIR_DOMAIN_DEVICE_MODIFY_CONFIG | if live { sys::VIR_DOMAIN_DEVICE_MODIFY_LIVE } else { 0 };
                    match d.attach_device_flags(&dev, flags) {
                        Ok(()) => {}
                        Err(e) if live => {
                            // hot-plug refused (no free slot, say): add it for the next start
                            d.attach_device_flags(&dev, sys::VIR_DOMAIN_DEVICE_MODIFY_CONFIG).map_err(|e2| {
                                let _ = vol.delete(0);
                                anyhow!("{} ({})", e2.message(), e.message())
                            })?;
                            return Ok(format!("Added a {gib} GiB disk ({target}). It appears when the VM is next started."));
                        }
                        Err(e) => {
                            let _ = vol.delete(0);
                            return Err(err(e));
                        }
                    }
                    let when = if running && !live { later } else { "" };
                    Ok(format!("Added a {gib} GiB disk ({target}).{when}"))
                }
                Edit::GrowDisk { target, gib } => {
                    let disk = find_disk(&doc, &target)?;
                    let path = child(disk, "source")
                        .and_then(|s| s.attribute("file"))
                        .ok_or_else(|| anyhow!("{target} is not a disk image file"))?
                        .to_string();
                    let bytes = gib * GIB;
                    let vol = c.lookup_storage_vol_by_path(&path).ok();
                    let now = match &vol {
                        Some(v) => v.info().map_err(err)?.capacity,
                        None => 0,
                    };
                    if vol.is_some() && bytes <= now {
                        bail!("{target} is already {}; disks can only grow", crate::hv::size_label(now));
                    }
                    if running {
                        d.block_resize(&target, bytes, sys::VIR_DOMAIN_BLOCK_RESIZE_BYTES).map_err(err)?;
                    } else {
                        let v = vol.ok_or_else(|| anyhow!("{path} is not in a storage pool libvirt knows"))?;
                        v.resize(bytes, 0).map_err(err)?;
                    }
                    // (cloud-init grows the first disk's at every start)
                    let inside = if crate::images::uses_cloud_init(&xml) && target.ends_with('a') {
                        if running { "The guest's file system grows to fill it at its next start (cloud-init), unless that was switched off by growing a disk without its partition." } else { "The guest's file system grows to fill it when it starts (cloud-init)." }
                    } else {
                        "If the guest does not grow its partition and file system at its next start, grow them inside the VM to use it."
                    };
                    Ok(format!("{target} is now {gib} GiB. {inside}"))
                }
                Edit::RemoveDisk { target, delete_image } => {
                    if running {
                        bail!("shut the VM down before removing a disk");
                    }
                    let disk = find_disk(&doc, &target)?;
                    if disk.attribute("device") == Some("cdrom") {
                        bail!("{target} is a CD drive, not a disk");
                    }
                    let path = child(disk, "source").and_then(|s| s.attribute("file")).map(String::from);
                    d.detach_device_flags(&xml[disk.range()], sys::VIR_DOMAIN_DEVICE_MODIFY_CONFIG).map_err(err)?;
                    let mut msg = format!("Removed {target}.");
                    if let (true, Some(p)) = (delete_image, path) {
                        let ours = c.lookup_storage_vol_by_path(&p).ok().filter(|v| {
                            v.lookup_storage_pool().and_then(|vp| vp.name()).is_ok_and(|n| crate::storage::is_images_pool(&n))
                        });
                        match ours {
                            Some(v) => {
                                v.delete(0).map_err(err).context("removed the disk but could not delete its image")?;
                                msg += &format!(" Deleted {p}.");
                            }
                            None => msg += &format!(" Kept {p} (not in VMpire's storage)."),
                        }
                    }
                    Ok(msg)
                }
                Edit::Cd { target, iso } => {
                    let disk = find_disk(&doc, &target)?;
                    if disk.attribute("device") != Some("cdrom") {
                        bail!("{target} is not a CD drive");
                    }
                    let bus = child(disk, "target").and_then(|t| t.attribute("bus")).unwrap_or("sata");
                    let boot = child(disk, "boot").map(|b| xml[b.range()].to_string()).unwrap_or_default();
                    let source = iso.as_ref().map(|p| format!("<source file='{}'/>", esc(p))).unwrap_or_default();
                    let dev = format!(
                        "<disk type='file' device='cdrom'><driver name='qemu' type='raw'/>{source}\
                         <target dev='{target}' bus='{bus}'/><readonly/>{boot}</disk>"
                    );
                    d.update_device_flags(&dev, both).map_err(err)?;
                    Ok(match iso {
                        Some(p) => format!("Inserted {}.", p.rsplit('/').next().unwrap_or(&p)),
                        None => "Ejected the CD.".into(),
                    })
                }
                Edit::RemoveCd { target } => {
                    if running {
                        bail!("shut the VM down before removing its CD drive");
                    }
                    // (an ISO in it is only let go of, never deleted)
                    define(c, &without_cd(&xml, &target)?)?;
                    Ok(format!("Removed the CD drive {target}."))
                }
                Edit::AddCd => {
                    if running {
                        bail!("shut the VM down before adding a CD drive");
                    }
                    define(c, &with_cd(&xml)?)?;
                    Ok("Added a CD drive.".into())
                }
                Edit::AddNic { net } => {
                    // the same model as the VM's other cards, else by its disk bus
                    let devs = devices(&doc)?;
                    let model = devs
                        .children()
                        .find(|n| is(n, "interface"))
                        .and_then(|n| child(n, "model"))
                        .and_then(|m| m.attribute("type"))
                        .map(String::from)
                        .unwrap_or_else(|| {
                            let virtio = devs.descendants().any(|n| is(&n, "target") && n.attribute("bus") == Some("virtio"));
                            if virtio { "virtio".into() } else { "e1000e".into() }
                        });
                    let dev = match &net {
                        crate::spec::Net::Network(n) => format!(
                            "<interface type='network'><source network='{}'/><model type='{model}'/></interface>",
                            esc(n)
                        ),
                        crate::spec::Net::Bridge(b) => format!(
                            "<interface type='bridge'><source bridge='{}'/><model type='{model}'/></interface>",
                            esc(b)
                        ),
                        crate::spec::Net::User => {
                            format!("<interface type='user'><backend type='passt'/><model type='{model}'/></interface>")
                        }
                        crate::spec::Net::None => bail!("choose a network"),
                    };
                    match d.attach_device_flags(&dev, both) {
                        Ok(()) => Ok("Added a network card.".into()),
                        Err(e) if running => {
                            d.attach_device_flags(&dev, sys::VIR_DOMAIN_DEVICE_MODIFY_CONFIG)
                                .map_err(|e2| anyhow!("{} ({})", e2.message(), e.message()))?;
                            Ok("Added a network card. It appears when the VM is next started.".into())
                        }
                        Err(e) => Err(err(e)),
                    }
                }
                Edit::RemoveNic { mac } => {
                    let nic = devices(&doc)?
                        .children()
                        .find(|n| is(n, "interface") && child(*n, "mac").and_then(|m| m.attribute("address")) == Some(mac.as_str()))
                        .ok_or_else(|| anyhow!("no network card {mac}"))?;
                    let dev = detach_nic_xml(&xml, nic, &mac);
                    d.detach_device_flags(&dev, sys::VIR_DOMAIN_DEVICE_MODIFY_CONFIG).map_err(err)?;
                    let had: Vec<_> = crate::addresses::cards(&xml)?.into_iter().filter(|x| x.0.eq_ignore_ascii_case(&mac)).collect();
                    crate::addresses::forget(c, &had);
                    if running {
                        if let Err(e) = d.detach_device_flags(&dev, sys::VIR_DOMAIN_DEVICE_MODIFY_LIVE) {
                            return Ok(format!(
                                "Removed the network card {mac}; the running VM keeps it until it is next started ({}).",
                                e.message()
                            ));
                        }
                        // libvirt reports success even when the guest has not let go of it
                        let live = d.xml_desc(0).map_err(err)?;
                        if has_nic(&Document::parse(&live)?, &mac) {
                            return Ok(format!(
                                "Removed the network card {mac}; the running VM has not released it yet, and keeps it until it does or is next started."
                            ));
                        }
                    }
                    Ok(format!("Removed the network card {mac}."))
                }
                Edit::BootCdFirst(cd_first) => {
                    let devs = devices(&doc)?;
                    let first_disk = devs.children().find(|n| is(n, "disk") && n.attribute("device") == Some("disk"));
                    let cd = devs.children().find(|n| is(n, "disk") && n.attribute("device") == Some("cdrom"));
                    if cd_first && cd.is_none() {
                        bail!("the VM has no CD drive");
                    }
                    let mut edits = Vec::new();
                    // per-device boot order replaces any <os><boot dev=…/> entries
                    if let Some(os) = child(doc.root_element(), "os") {
                        for b in os.children().filter(|n| is(n, "boot")) {
                            edits.push((b.range(), String::new()));
                        }
                    }
                    for n in devs.children().filter(|n| is(n, "disk") || is(n, "interface") || is(n, "hostdev")) {
                        if let Some(b) = child(n, "boot") {
                            edits.push((b.range(), String::new()));
                        }
                    }
                    let mut order = vec![];
                    if cd_first {
                        order.extend(cd);
                        order.extend(first_disk);
                    } else {
                        order.extend(first_disk);
                        order.extend(cd);
                    }
                    for (i, n) in order.into_iter().enumerate() {
                        // insert just before the element's closing tag
                        let r = n.range();
                        let end = xml[..r.end].rfind("</").unwrap_or(r.end);
                        edits.push((end..end, format!("<boot order='{}'/>", i + 1)));
                    }
                    define(c, &splice(&xml, edits))?;
                    let what = if cd_first { "the CD" } else { "the disk" };
                    Ok(format!("The VM boots from {what} first.{later}"))
                }
            }
        })
    }
}

fn define(c: &Connect, xml: &str) -> Result<Domain> {
    c.define_domain_xml(xml).map_err(err).context("libvirt refused the change")
}

/// The definition without a CD drive. If the VM booted only from it, it
/// boots from its disk.
fn without_cd(xml: &str, target: &str) -> Result<String> {
    let doc = Document::parse(xml)?;
    let cd = find_disk(&doc, target)?;
    if cd.attribute("device") != Some("cdrom") {
        bail!("{target} is not a CD drive");
    }
    let mut edits = vec![(cd.range(), String::new())];
    let drives = |kind: &str| devices(&doc).map(|d| d.children().filter(|n| is(n, "disk") && n.attribute("device") == Some(kind)).collect::<Vec<_>>());
    if drives("cdrom")?.len() == 1 {
        // boot entries by kind of device, as virt-manager may write them
        let os = child(doc.root_element(), "os").ok_or_else(|| anyhow!("no os element"))?;
        let boots: Vec<Node> = os.children().filter(|n| is(n, "boot")).collect();
        let (cds, others): (Vec<&Node>, Vec<&Node>) = boots.iter().partition(|b| b.attribute("dev") == Some("cdrom"));
        for (i, b) in cds.iter().enumerate() {
            let new = if i == 0 && others.is_empty() { "<boot dev='hd'/>" } else { "" };
            edits.push((b.range(), new.into()));
        }
        // or an order on each device
        let ordered = devices(&doc)?.children().any(|n| n != cd && child(n, "boot").is_some());
        if child(cd, "boot").is_some() && !ordered {
            if let Some(d) = drives("disk")?.first() {
                let r = d.range();
                let end = xml[..r.end].rfind("</").unwrap_or(r.end);
                edits.push((end..end, "<boot order='1'/>".into()));
            }
        }
    }
    Ok(splice(xml, edits))
}

/// The definition with an empty CD drive, last in the boot order.
fn with_cd(xml: &str) -> Result<String> {
    let doc = Document::parse(xml)?;
    let devs = devices(&doc)?;
    if devs.children().any(|n| is(&n, "disk") && n.attribute("device") == Some("cdrom")) {
        bail!("the VM already has a CD drive");
    }
    let target = next_target(&doc, "sata")?;
    let last = devs.children().filter_map(|n| child(n, "boot")).filter_map(|b| b.attribute("order")?.parse::<u32>().ok()).max();
    let boot = last.map(|o| format!("<boot order='{}'/>", o + 1)).unwrap_or_default();
    let r = devs.range();
    let end = xml[..r.end].rfind("</").ok_or_else(|| anyhow!("the VM has no devices"))?;
    let cd = format!(
        "<disk type='file' device='cdrom'><driver name='qemu' type='raw'/><target dev='{target}' bus='sata'/><readonly/>{boot}</disk>"
    );
    Ok(splice(xml, vec![(end..end, cd)]))
}

fn has_nic(doc: &Document, mac: &str) -> bool {
    doc.descendants().any(|n| is(&n, "interface") && child(n, "mac").and_then(|m| m.attribute("address")) == Some(mac))
}

/// What libvirt needs to find a card to remove: its type, MAC address and,
/// for all but user-mode cards, its source (libvirt refuses the description
/// without one). Not the rest, which need not match the running VM's.
fn detach_nic_xml(xml: &str, nic: Node, mac: &str) -> String {
    let kind = nic.attribute("type").unwrap_or("network");
    let source = child(nic, "source").map(|s| &xml[s.range()]).unwrap_or("");
    format!("<interface type='{}'><mac address='{}'/>{source}</interface>", esc(kind), esc(mac))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splicing() {
        assert_eq!(splice("abcdef", vec![(1..2, "X".into()), (4..4, "Y".into())]), "aXcdYef");
        let doc = Document::parse("<domain><devices><disk><target dev='vda' bus='virtio'/></disk></devices></domain>").unwrap();
        assert_eq!(next_target(&doc, "virtio").unwrap(), "vdb");
        assert_eq!(next_target(&doc, "sata").unwrap(), "sda");
    }

    #[test]
    fn removing_and_adding_a_cd() {
        let disk = "<disk type='file' device='disk'><target dev='vda' bus='virtio'/>";
        let cd = "<disk type='file' device='cdrom'><source file='/iso/x.iso'/><target dev='sda' bus='sata'/>";
        let x = format!("<domain><os/><devices>{disk}<boot order='2'/></disk>{cd}<boot order='1'/></disk></devices></domain>");
        let gone = without_cd(&x, "sda").unwrap();
        assert_eq!(gone, format!("<domain><os/><devices>{disk}<boot order='2'/></disk></devices></domain>"));
        assert!(without_cd(&x, "vda").is_err() && with_cd(&x).is_err());
        let back = with_cd(&gone).unwrap();
        assert!(back.contains("<target dev='sda' bus='sata'/><readonly/><boot order='3'/></disk></devices>"), "{back}");
        // only the CD was in the boot order
        let x = format!("<domain><os/><devices>{disk}</disk>{cd}<boot order='1'/></disk></devices></domain>");
        assert!(without_cd(&x, "sda").unwrap().contains(&format!("{disk}<boot order='1'/></disk>")));
        // boot entries by kind
        let x = format!("<domain><os><boot dev='cdrom'/></os><devices>{disk}</disk>{cd}</disk></devices></domain>");
        assert!(without_cd(&x, "sda").unwrap().contains("<os><boot dev='hd'/></os>"));
        let x = x.replace("<boot dev='cdrom'/>", "<boot dev='cdrom'/><boot dev='hd'/>");
        assert!(without_cd(&x, "sda").unwrap().contains("<os><boot dev='hd'/></os>"));
        assert!(!with_cd(&without_cd(&x, "sda").unwrap()).unwrap().contains("order="));
    }

    #[test]
    fn detaching_a_nic_names_its_source() {
        let x = "<domain><devices>\
            <interface type='network'><mac address='52:54:00:00:00:01'/><source network='default'/><model type='virtio'/></interface>\
            <interface type='bridge'><mac address='52:54:00:00:00:02'/><source bridge='br0'/><model type='virtio'/></interface>\
            <interface type='user'><mac address='52:54:00:00:00:03'/><backend type='passt'/></interface>\
            </devices></domain>";
        let doc = Document::parse(x).unwrap();
        assert!(has_nic(&doc, "52:54:00:00:00:02") && !has_nic(&doc, "52:54:00:00:00:09"));
        let got: Vec<String> = devices(&doc)
            .unwrap()
            .children()
            .filter(|n| is(n, "interface"))
            .map(|n| detach_nic_xml(x, n, child(n, "mac").unwrap().attribute("address").unwrap()))
            .collect();
        assert_eq!(
            got,
            [
                "<interface type='network'><mac address='52:54:00:00:00:01'/><source network='default'/></interface>",
                "<interface type='bridge'><mac address='52:54:00:00:00:02'/><source bridge='br0'/></interface>",
                "<interface type='user'><mac address='52:54:00:00:00:03'/></interface>",
            ]
        );
    }
}
