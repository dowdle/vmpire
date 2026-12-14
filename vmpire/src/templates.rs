//! Templates: a shut-off VM turned into read-only base images (in the
//! vmpire-templates pool) and a hardware description kept in VMpire's
//! database, from which new VMs are made (stage 3 part 3).

use crate::accounts::User;
use crate::db::now;
use crate::edit::{child, devices, disk_target, is, splice};
use crate::hv::{Hypervisor, IMAGES_POOL, TEMPLATES_POOL, err, summary};
use crate::spec::{esc, valid_vm_name};
use anyhow::{Context, Result, anyhow, bail};
use roxmltree::Document;
use rusqlite::{Connection, OptionalExtension, params};
use virt::storage_vol::StorageVol;
use virt::sys;

#[derive(Debug, Clone)]
pub struct Template {
    pub id: i64,
    pub name: String,
    /// VMpire's OS kind slug (linux, windows11, ...).
    pub os: String,
    /// The VM's definition, cleaned of its identity, disks on the bases.
    pub domain_xml: String,
    /// The read-only base images, in the order of the VM's disks.
    pub disks: Vec<String>,
    pub source_vm: String,
    pub created_by: Option<String>,
    pub created_by_id: Option<i64>,
    pub created_at: i64,
}

/// What the Templates page shows of one.
#[derive(Debug, Clone)]
pub struct TemplateInfo {
    pub t: Template,
    pub vcpus: u32,
    pub memory_mib: u64,
    pub firmware: String,
    pub tpm: bool,
    /// (base path, capacity, bytes on disk)
    pub disks: Vec<(String, u64, u64)>,
    /// VMs whose disks are overlays on this template's bases.
    pub used_by: Vec<String>,
}

impl Template {
    pub fn created(&self) -> String {
        crate::db::date(self.created_at)
    }
    pub fn os_label(&self) -> &'static str {
        crate::spec::OsKind::parse(&self.os).map(|o| o.label()).unwrap_or("Other")
    }
    /// Administrators delete any template; others the ones they made.
    pub fn deletable_by(&self, u: &User) -> bool {
        u.is_admin() || self.created_by_id == Some(u.id)
    }
}

impl TemplateInfo {
    pub fn memory(&self) -> String {
        crate::hv::size_label(self.memory_mib * 1024 * 1024)
    }
    pub fn disk_summary(&self) -> String {
        self.disks.iter().map(|d| crate::hv::size_label(d.1)).collect::<Vec<_>>().join(" + ")
    }
    pub fn stored(&self) -> String {
        crate::hv::size_label(self.disks.iter().map(|d| d.2).sum())
    }
}

fn row(r: &rusqlite::Row) -> rusqlite::Result<Template> {
    let disks: String = r.get(4)?;
    Ok(Template {
        id: r.get(0)?,
        name: r.get(1)?,
        os: r.get(2)?,
        domain_xml: r.get(3)?,
        disks: disks.lines().map(String::from).collect(),
        source_vm: r.get(5)?,
        created_by_id: r.get(6)?,
        created_by: r.get(7)?,
        created_at: r.get(8)?,
    })
}

const SELECT: &str = "SELECT t.id, t.name, t.os, t.domain_xml, t.disks, t.source_vm, t.created_by, u.username, t.created_at
     FROM templates t LEFT JOIN users u ON u.id = t.created_by";

pub fn list(db: &Connection) -> Result<Vec<Template>> {
    let mut st = db.prepare(&format!("{SELECT} ORDER BY t.name COLLATE NOCASE"))?;
    let out = st.query_map([], row)?.collect::<rusqlite::Result<_>>()?;
    Ok(out)
}

pub fn get(db: &Connection, name: &str) -> Result<Template> {
    db.query_row(&format!("{SELECT} WHERE t.name = ?1"), params![name], row)
        .optional()?
        .ok_or_else(|| anyhow!("no template named {name}"))
}

pub fn exists(db: &Connection, name: &str) -> Result<bool> {
    Ok(db.query_row("SELECT 1 FROM templates WHERE name = ?1", params![name], |_| Ok(())).optional()?.is_some())
}

pub fn insert(db: &Connection, t: &Template, by: &User) -> Result<()> {
    db.execute(
        "INSERT INTO templates (name, os, domain_xml, disks, source_vm, created_by, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![t.name, t.os, t.domain_xml, t.disks.join("\n"), t.source_vm, by.id, now()],
    )?;
    Ok(())
}

pub fn remove(db: &Connection, name: &str) -> Result<()> {
    db.execute("DELETE FROM templates WHERE name = ?1", params![name])?;
    Ok(())
}

/// The VM's inactive definition made into a template's: no UUID, MAC
/// addresses, UEFI variable store or firmware paths (each new VM gets its
/// own), an empty CD, and each disk's source replaced by `bases[target]`.
pub fn template_xml(xml: &str, name: &str, bases: &[(String, String)]) -> Result<String> {
    let doc = Document::parse(xml)?;
    let root = doc.root_element();
    let mut edits = Vec::new();
    if let Some(u) = child(root, "uuid") {
        edits.push((u.range(), String::new()));
    }
    if let Some(n) = child(root, "name") {
        edits.push((n.range(), format!("<name>{}</name>", esc(name))));
    }
    if let Some(os) = child(root, "os") {
        for n in os.children().filter(|n| is(n, "nvram") || is(n, "loader")) {
            edits.push((n.range(), String::new()));
        }
    }
    let devs = devices(&doc)?;
    for n in devs.children() {
        if is(&n, "interface") {
            if let Some(m) = child(n, "mac") {
                edits.push((m.range(), String::new()));
            }
        } else if is(&n, "disk") {
            let source = child(n, "source");
            match n.attribute("device") {
                Some("cdrom") => {
                    if let Some(s) = source {
                        edits.push((s.range(), String::new()));
                    }
                }
                Some("disk") => {
                    let target = disk_target(n).unwrap_or_default();
                    let base = bases.iter().find(|b| b.0 == target).map(|b| &b.1);
                    match (source, base) {
                        (Some(s), Some(b)) => edits.push((s.range(), format!("<source file='{}'/>", esc(b)))),
                        _ => bail!("disk {target} has no base image"),
                    }
                }
                _ => {}
            }
        }
    }
    Ok(splice(xml, edits))
}

/// The disks of a VM: (target, source file).
fn vm_disks(xml: &str) -> Result<Vec<(String, String)>> {
    let doc = Document::parse(xml)?;
    let mut out = Vec::new();
    for n in devices(&doc)?.children().filter(|n| is(n, "disk") && n.attribute("device") == Some("disk")) {
        let target = disk_target(n).unwrap_or_default();
        let file = child(n, "source").and_then(|s| s.attribute("file")).map(String::from);
        match file {
            Some(f) => out.push((target, f)),
            None => bail!("disk {target} is not a disk image file"),
        }
    }
    if out.is_empty() {
        bail!("the VM has no disk");
    }
    Ok(out)
}

/// The template made from a VM, before it is recorded.
pub struct Made {
    pub template: Template,
    vm_uuid: String,
}

impl Hypervisor {
    /// Copies a shut-off VM's disks into read-only base images and builds
    /// the template's definition. Nothing changes for the VM yet: finish
    /// with `retire_vm`, or `discard` if the template cannot be recorded.
    pub fn make_template(&self, uuid: &str, name: &str) -> Result<Made> {
        if !valid_vm_name(name) {
            bail!("template names may use letters, digits and . _ - (up to 64, not starting with . or -)");
        }
        self.with(|c| {
            let d = c.lookup_domain_by_uuid_string(uuid).map_err(|_| anyhow!("no such VM"))?;
            let sum = summary(&d)?;
            if sum.state.is_active() {
                bail!("{} is {}; shut it down first", sum.name, sum.state.label());
            }
            let xml = d.xml_desc(sys::VIR_DOMAIN_XML_INACTIVE).map_err(err)?;
            let disks = vm_disks(&xml)?;
            let images = Self::pool(c, IMAGES_POOL)?;
            let images_name = images.name().map_err(err)?;
            let pool = Self::pool(c, TEMPLATES_POOL)?;
            // every disk must be one of VMpire's images (an overlay of a
            // template cannot itself become one yet)
            let mut sources = Vec::new();
            for (target, file) in &disks {
                let v = c.lookup_storage_vol_by_path(file).map_err(|_| anyhow!("{file} is not in a storage pool"))?;
                if v.lookup_storage_pool().and_then(|p| p.name()).ok().as_deref() != Some(images_name.as_str()) {
                    bail!("{file} is not in VMpire's storage, so it cannot become a template");
                }
                let vx = v.xml_desc(0).map_err(err)?;
                if Document::parse(&vx)?.descendants().any(|n| n.has_tag_name("backingStore") && n.children().any(|c| c.has_tag_name("path"))) {
                    bail!("{target} is an overlay on another image; a VM made from a template cannot become a template");
                }
                let base = format!("{name}-{target}.qcow2");
                if pool.lookup_storage_vol_by_name(&base).is_ok() {
                    bail!("a template image named {base} already exists");
                }
                sources.push((target.clone(), file.clone(), v, base));
            }
            let mut made: Vec<StorageVol> = Vec::new();
            let mut bases = Vec::new();
            // Read-only bases. (The copy is written into the new file after
            // it is made, which only root may do with mode 0444: a session
            // connection, running as the user, gets 0644.)
            let mode = if self.uri().contains("session") { "0644" } else { "0444" };
            for (target, _file, v, base) in &sources {
                let vol_xml = format!(
                    "<volume><name>{}</name><capacity>0</capacity><target><format type='qcow2'/>\
                     <permissions><mode>{mode}</mode></permissions></target></volume>",
                    esc(base)
                );
                match StorageVol::create_xml_from(&pool, &vol_xml, v, 0) {
                    Ok(nv) => {
                        bases.push((target.clone(), nv.path().map_err(err)?));
                        made.push(nv);
                    }
                    Err(e) => {
                        for m in made {
                            let _ = m.delete(0);
                        }
                        return Err(err(e)).with_context(|| format!("cannot copy {target} into the template store"));
                    }
                }
            }
            let txml = match template_xml(&xml, name, &bases) {
                Ok(x) => x,
                Err(e) => {
                    for m in made {
                        let _ = m.delete(0);
                    }
                    return Err(e);
                }
            };
            let os = Document::parse(&xml)?
                .descendants()
                .find(|n| n.tag_name().name() == "os" && n.tag_name().namespace().is_some())
                .and_then(|n| n.text())
                .unwrap_or("other")
                .to_string();
            Ok(Made {
                template: Template {
                    id: 0,
                    name: name.to_string(),
                    os,
                    domain_xml: txml,
                    disks: bases.into_iter().map(|b| b.1).collect(),
                    source_vm: sum.name,
                    created_by: None,
                    created_by_id: None,
                    created_at: now(),
                },
                vm_uuid: uuid.to_string(),
            })
        })
    }

    /// The template is recorded: the VM it came from goes, with its disks.
    pub fn retire_vm(&self, made: &Made) -> Result<()> {
        let rep = self.delete_vm(&made.vm_uuid, true)?;
        if !rep.kept.is_empty() {
            eprintln!("vmpired: template {}: kept {}", made.template.name, rep.kept.join(", "));
        }
        Ok(())
    }

    /// The template could not be recorded: its base images go.
    pub fn discard(&self, made: &Made) {
        for p in &made.template.disks {
            let _ = self.delete_base(p);
        }
    }

    fn delete_base(&self, path: &str) -> Result<()> {
        self.with(|c| c.lookup_storage_vol_by_path(path).and_then(|v| v.delete(0)).map_err(err))
    }

    /// Facts about a template for its page, and the VMs using its bases.
    pub fn template_info(&self, t: Template) -> TemplateInfo {
        let doc = Document::parse(&t.domain_xml).ok();
        let root = doc.as_ref().map(|d| d.root_element());
        let text = |name: &str| root.and_then(|r| child(r, name)).and_then(|n| n.text()).map(str::trim).map(String::from);
        let vcpus = text("vcpu").and_then(|v| v.parse().ok()).unwrap_or(0);
        let memory_mib = text("memory").and_then(|v| v.parse::<u64>().ok()).map(|k| k / 1024).unwrap_or(0);
        let os = root.and_then(|r| child(r, "os"));
        let efi = os.is_some_and(|o| o.attribute("firmware") == Some("efi"));
        let sb = os.is_some_and(|o| {
            o.descendants().any(|n| n.has_tag_name("feature") && n.attribute("name") == Some("secure-boot") && n.attribute("enabled") == Some("yes"))
        });
        let firmware = if !efi { "BIOS" } else if sb { "UEFI, Secure Boot" } else { "UEFI" }.to_string();
        let tpm = doc.as_ref().is_some_and(|d| d.descendants().any(|n| is(&n, "tpm")));
        let disks = t
            .disks
            .iter()
            .map(|p| {
                let i = self.with(|c| c.lookup_storage_vol_by_path(p).and_then(|v| v.info()).map_err(err)).ok();
                (p.clone(), i.as_ref().map(|i| i.capacity).unwrap_or(0), i.as_ref().map(|i| i.allocation).unwrap_or(0))
            })
            .collect();
        let used_by = self.overlays_on(&t.disks).unwrap_or_default();
        TemplateInfo { t, vcpus, memory_mib, firmware, tpm, disks, used_by }
    }

    /// Images in VMpire's pool whose backing file is one of `bases`.
    pub fn overlays_on(&self, bases: &[String]) -> Result<Vec<String>> {
        self.with(|c| {
            let pool = Self::pool(c, IMAGES_POOL)?;
            let _ = pool.refresh(0);
            let mut out = Vec::new();
            for v in pool.list_all_volumes(0).map_err(err)? {
                let Ok(x) = v.xml_desc(0) else { continue };
                let Ok(doc) = Document::parse(&x) else { continue };
                let backing = doc
                    .descendants()
                    .find(|n| n.has_tag_name("backingStore"))
                    .and_then(|b| b.children().find(|n| n.has_tag_name("path")))
                    .and_then(|p| p.text());
                if backing.is_some_and(|b| bases.iter().any(|base| base == b)) {
                    out.push(v.name().map_err(err)?);
                }
            }
            Ok(out)
        })
    }

    /// Deletes a template's base images (none may be in use).
    pub fn delete_template_images(&self, t: &Template) -> Result<()> {
        let users = self.overlays_on(&t.disks)?;
        if !users.is_empty() {
            bail!("{} is still used by {}", t.name, users.join(", "));
        }
        for p in &t.disks {
            if let Err(e) = self.delete_base(p) {
                // already gone is fine
                if self.with(|c| c.lookup_storage_vol_by_path(p).map(|_| ()).map_err(err)).is_ok() {
                    return Err(e);
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VM: &str = "<domain type='kvm'>
  <name>web1</name>
  <uuid>0f8a2c1e-1111-2222-3333-444455556666</uuid>
  <metadata><vmpire:vm xmlns:vmpire='https://github.com/dowdle/vmpire'><vmpire:os>linux</vmpire:os></vmpire:vm></metadata>
  <memory unit='KiB'>2097152</memory>
  <vcpu placement='static'>2</vcpu>
  <os firmware='efi'>
    <type arch='x86_64' machine='pc-q35-11.1'>hvm</type>
    <loader readonly='yes' type='pflash'>/usr/share/edk2/ovmf/OVMF_CODE.fd</loader>
    <nvram template='/usr/share/edk2/ovmf/OVMF_VARS.fd'>/var/lib/libvirt/qemu/nvram/web1_VARS.fd</nvram>
  </os>
  <devices>
    <disk type='file' device='disk'><driver name='qemu' type='qcow2'/><source file='/img/web1.qcow2'/><target dev='vda' bus='virtio'/></disk>
    <disk type='file' device='disk'><driver name='qemu' type='qcow2'/><source file='/img/web1-disk2.qcow2'/><target dev='vdb' bus='virtio'/></disk>
    <disk type='file' device='cdrom'><driver name='qemu' type='raw'/><source file='/iso/x.iso'/><target dev='sda' bus='sata'/><readonly/></disk>
    <interface type='user'><mac address='52:54:00:12:34:56'/><backend type='passt'/><model type='virtio'/></interface>
  </devices>
</domain>";

    #[test]
    fn template_definition() {
        let bases = vec![("vda".to_string(), "/t/base-vda.qcow2".to_string()), ("vdb".to_string(), "/t/base-vdb.qcow2".to_string())];
        let x = template_xml(VM, "base", &bases).unwrap();
        assert!(x.contains("<name>base</name>"));
        for gone in ["<uuid>", "<nvram", "<loader", "52:54:00:12:34:56", "/img/web1", "/iso/x.iso"] {
            assert!(!x.contains(gone), "{gone} should be gone");
        }
        assert!(x.contains("<source file='/t/base-vda.qcow2'/>") && x.contains("<source file='/t/base-vdb.qcow2'/>"));
        assert!(x.contains("<vmpire:os>linux</vmpire:os>"));
        Document::parse(&x).unwrap();
        assert!(template_xml(VM, "base", &bases[..1]).is_err(), "every disk needs a base");
        assert_eq!(vm_disks(VM).unwrap().len(), 2);
    }
}
