//! Templates: a shut-off VM turned into read-only base images (in the
//! vmpire-templates pool) and a hardware description kept in VMpire's
//! database, from which new VMs are made (stage 3 part 3).

use crate::accounts::User;
use crate::db::now;
use crate::edit::{child, devices, disk_target, is, splice};
use crate::helper::{Helper, Image, Keep, Request};
use crate::hv::{Hypervisor, err, summary};
use crate::storage::{disk_files, is_images_pool, is_templates_pool, known_pools};
use crate::spec::{esc, valid_vm_name};
use anyhow::{Context, Result, anyhow, bail};
use roxmltree::Document;
use rusqlite::{Connection, OptionalExtension, params};
use virt::connect::Connect;
use virt::domain::Domain;
use virt::storage_pool::StoragePool;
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
    /// What an administrator or its maker wrote about it.
    pub note: Option<String>,
}

/// The most a template's note may have, in characters.
pub const MAX_NOTE: usize = 500;

/// VMpire's OS kind of a VM, as its definition says ("other" if it does not).
pub fn os_kind(domain_xml: &str) -> String {
    Document::parse(domain_xml)
        .ok()
        .and_then(|d| d.descendants().find(|n| n.tag_name().name() == "os" && n.tag_name().namespace().is_some()).and_then(|n| n.text().map(String::from)))
        .unwrap_or_else(|| "other".into())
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
    /// Its VMs' guests are set up by cloud-init (it is a cloud image's).
    pub fn cloud_init(&self) -> bool {
        crate::images::uses_cloud_init(&self.domain_xml)
    }
    pub fn os_label(&self) -> &'static str {
        crate::spec::OsKind::parse(&self.os).map(|o| o.label()).unwrap_or("Other")
    }
    /// What to know when making VMs from it.
    pub fn note(&self) -> &str {
        self.note.as_deref().unwrap_or_else(|| crate::catalog::about(&self.source_vm))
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
        note: r.get(9)?,
    })
}

const SELECT: &str = "SELECT t.id, t.name, t.os, t.domain_xml, t.disks, t.source_vm, t.created_by, u.username, t.created_at, t.note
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

/// Records where a template's images are now.
pub fn set_images(db: &Connection, name: &str, domain_xml: &str, disks: &[String]) -> Result<()> {
    db.execute("UPDATE templates SET domain_xml = ?2, disks = ?3 WHERE name = ?1", params![name, domain_xml, disks.join("\n")])?;
    Ok(())
}

pub fn exists(db: &Connection, name: &str) -> Result<bool> {
    Ok(db.query_row("SELECT 1 FROM templates WHERE name = ?1", params![name], |_| Ok(())).optional()?.is_some())
}

/// Keeps a note; an empty one too (nothing is then shown).
pub fn set_note(db: &Connection, name: &str, note: &str) -> Result<()> {
    let note = note.split_whitespace().collect::<Vec<_>>().join(" ");
    if note.chars().count() > MAX_NOTE || note.chars().any(char::is_control) {
        bail!("a note may have up to {MAX_NOTE} characters");
    }
    if db.execute("UPDATE templates SET note = ?2 WHERE name = ?1", params![name, note])? == 0 {
        bail!("there is no template named {name}");
    }
    Ok(())
}

pub fn insert(db: &Connection, t: &Template, by: &User) -> Result<()> {
    db.execute(
        "INSERT INTO templates (name, os, domain_xml, disks, source_vm, created_by, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![t.name, t.os, t.domain_xml, t.disks.join("\n"), t.source_vm, by.id, now()],
    )?;
    Ok(())
}

/// Gives a template another name. Its images keep the names they have.
pub fn rename(db: &Connection, name: &str, new: &str) -> Result<()> {
    if !valid_vm_name(new) {
        bail!("template names may use letters, digits and . _ - (up to 64, not starting with . or -)");
    }
    if name == new {
        bail!("it has that name already");
    }
    let t = get(db, name)?;
    // (names differ by more than case; its own may change that)
    if db.query_row("SELECT 1 FROM templates WHERE name = ?1 AND id <> ?2", params![new, t.id], |_| Ok(())).optional()?.is_some() {
        bail!("there is already a template named {new}");
    }
    let tx = db.unchecked_transaction()?;
    tx.execute("UPDATE templates SET name = ?2 WHERE id = ?1", params![t.id, new])?;
    crate::distro::rename_template(&tx, name, new)?;
    tx.commit()?;
    Ok(())
}

pub fn remove(db: &Connection, name: &str) -> Result<()> {
    db.execute("DELETE FROM templates WHERE name = ?1", params![name])?;
    Ok(())
}

/// The VM's inactive definition made into a template's: no UUID, MAC
/// addresses, UEFI variable store or firmware paths (each new VM gets its
/// own), no template it was made from, an empty CD, and each disk's source
/// replaced by `bases[target]`.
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
    // a clone's own template: the new one does not depend on it
    for n in doc.descendants().filter(|n| is_made_from(n)) {
        edits.push((n.range(), String::new()));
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

/// The image a volume is an overlay on, from its description.
pub(crate) fn backing_path(vol_xml: &str) -> Option<String> {
    let doc = Document::parse(vol_xml).ok()?;
    doc.descendants()
        .find(|n| n.has_tag_name("backingStore"))
        .and_then(|b| b.children().find(|n| n.has_tag_name("path")))
        .and_then(|p| p.text())
        .map(String::from)
}

/// The disks of a VM: (target, source file).
pub(crate) fn vm_disks(xml: &str) -> Result<Vec<(String, String)>> {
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
    /// the template's definition. A clone's disks are merged with its
    /// template's images, so the new template stands alone. Nothing changes for the VM yet: finish
    /// with `retire_vm`, or `discard` if the template cannot be recorded.
    /// With `generalize`, the helper service clears the copy's identity.
    pub fn make_template(&self, uuid: &str, name: &str, templates: &str, generalize: Option<(&Helper, Vec<Keep>)>) -> Result<Made> {
        if !valid_vm_name(name) {
            bail!("template names may use letters, digits and . _ - (up to 64, not starting with . or -)");
        }
        // (copying takes a while: not on the shared connection)
        let _busy = self.claim(uuid, "making a template")?;
        let c = &self.own()?;
        (|| {
            let d = c.lookup_domain_by_uuid_string(uuid).map_err(|_| anyhow!("no such VM"))?;
            let sum = summary(&d)?;
            if sum.state.is_active() {
                bail!("{} is {}; shut it down first", sum.name, sum.state.label());
            }
            let xml = d.xml_desc(sys::VIR_DOMAIN_XML_INACTIVE).map_err(err)?;
            let disks = vm_disks(&xml)?;
            let pool = Self::pool(c, templates)?;
            // every disk must be one of VMpire's images, alone or an overlay
            // on a template's (the copy below holds both, merged)
            let mut sources = Vec::new();
            for (target, file) in &disks {
                let v = c.lookup_storage_vol_by_path(file).map_err(|_| anyhow!("{file} is not in a storage pool"))?;
                if !v.lookup_storage_pool().and_then(|p| p.name()).is_ok_and(|n| is_images_pool(&n)) {
                    bail!("{file} is not in VMpire's storage, so it cannot become a template");
                }
                let vx = v.xml_desc(0).map_err(err)?;
                if let Some(b) = backing_path(&vx) {
                    let of_template = c
                        .lookup_storage_vol_by_path(&b)
                        .and_then(|v| v.lookup_storage_pool())
                        .and_then(|p| p.name())
                        .is_ok_and(|p| is_templates_pool(&p));
                    if !of_template {
                        bail!("{target} is an overlay on {b}, which is not one of VMpire's template images");
                    }
                }
                let base = free_file(&pool, &format!("{name}-{target}"))?;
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
            let generalized = generalize.map_or(Ok(String::new()), |(helper, keep)| {
                let images = sources.iter().map(|s| Image { pool: templates.into(), volume: s.3.clone() }).collect();
                self.set_job(uuid, "generalizing the new template");
                helper.ask(&Request::Generalize { images, keep }, |_| {}).context("cannot generalize the template")
            });
            let txml = match generalized.and_then(|_| template_xml(&xml, name, &bases)) {
                Ok(x) => x,
                Err(e) => {
                    for m in made {
                        let _ = m.delete(0);
                    }
                    return Err(e);
                }
            };
            let os = os_kind(&xml);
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
                    note: None,
                },
                vm_uuid: uuid.to_string(),
            })
        })()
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

    pub(crate) fn delete_base(&self, path: &str) -> Result<()> {
        self.with(|c| c.lookup_storage_vol_by_path(path).and_then(|v| v.delete(0)).map_err(err))
    }

    /// Facts about a template for its page, and the VMs using its bases.
    pub fn template_info(&self, t: Template) -> TemplateInfo {
        let doc = Document::parse(&t.domain_xml).ok();
        let root = doc.as_ref().map(|d| d.root_element());
        let text = |name: &str| root.and_then(|r| child(r, name)).and_then(|n| n.text()).map(str::trim).map(String::from);
        let vcpus = text("vcpu").and_then(|v| v.parse().ok()).unwrap_or(0);
        // (libvirt's definitions say KiB; an imported image's template, MiB)
        let unit = root.and_then(|r| child(r, "memory")).and_then(|n| n.attribute("unit")).unwrap_or("KiB");
        let memory_mib = text("memory")
            .and_then(|v| v.parse::<u64>().ok())
            .map(|n| match unit {
                "MiB" | "M" => n,
                "GiB" | "G" => n * 1024,
                _ => n / 1024,
            })
            .unwrap_or(0);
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

    /// The VMs (or, for an image no VM uses, the image's file name) whose
    /// disks are overlays on one of `bases`. VMs with a disk in a location
    /// that is missing count too: what their disks build on cannot be seen.
    pub fn overlays_on(&self, bases: &[String]) -> Result<Vec<String>> {
        self.with(|c| {
            let mut out = Vec::new();
            let mut missing = Vec::new();
            for p in known_pools(c)?.into_iter().filter(|p| is_images_pool(&p.name)) {
                if !p.active || p.pool.refresh(0).is_err() {
                    missing.push(p.dir);
                    continue;
                }
                for v in p.pool.list_all_volumes(0).map_err(err)? {
                    let Ok(x) = v.xml_desc(0) else { continue };
                    if backing_path(&x).is_some_and(|b| bases.contains(&b)) {
                        out.push((v.path().map_err(err)?, v.name().map_err(err)?));
                    }
                }
            }
            if out.is_empty() && missing.is_empty() {
                return Ok(vec![]);
            }
            let mut names = Vec::new();
            for d in c.list_all_domains(0).map_err(err)? {
                let Ok(x) = d.xml_desc(sys::VIR_DOMAIN_XML_INACTIVE) else { continue };
                let Ok(files) = disk_files(&x) else { continue };
                let unseen = files.iter().any(|f| std::path::Path::new(f).parent().is_some_and(|p| missing.iter().any(|m| m == p)));
                if unseen || out.iter().any(|(p, _)| files.contains(p)) {
                    let n = d.name().map_err(err)?;
                    out.retain(|(p, _)| !files.contains(p));
                    names.push(if unseen { format!("{n} (perhaps: its disk is missing)") } else { n });
                }
            }
            names.sort();
            names.extend(out.into_iter().map(|o| o.1));
            Ok(names)
        })
    }

    /// Makes a VM from a template: an overlay image on each base (the VM
    /// keeps only its own changes) and the template's hardware, with a new
    /// UUID, MAC addresses, UEFI variables and TPM. With `grow`, the first
    /// disk is at least that large (in bytes). Returns the UUID.
    pub fn create_from_template(&self, t: &Template, name: &str, start: bool, images: &str, grow: Option<u64>) -> Result<String> {
        self.not_busy(&crate::moves::template_key(&t.name))?;
        if !valid_vm_name(name) {
            bail!("VM names may use letters, digits and . _ - (up to 64, not starting with . or -)");
        }
        self.with(|c| {
            if c.lookup_domain_by_name(name).is_ok() {
                bail!("there is already a VM named {name}");
            }
            let pool = Self::pool(c, images)?;
            let disks = vm_disks(&t.domain_xml)?;
            let mut made: Vec<StorageVol> = Vec::new();
            let cleanup = |made: Vec<StorageVol>| {
                for m in made {
                    let _ = m.delete(0);
                }
            };
            let mut overlays = Vec::new();
            for (i, (target, base)) in disks.iter().enumerate() {
                let stem = if i == 0 { name.to_string() } else { format!("{name}-{target}") };
                let r = (|| -> Result<String> {
                    let file = free_file(&pool, &stem)?;
                    let bv = c.lookup_storage_vol_by_path(base).map_err(|_| anyhow!("the template's image {base} is missing"))?;
                    let mut cap = bv.info().map_err(err)?.capacity;
                    if i == 0 && let Some(g) = grow {
                        cap = cap.max(g);
                    }
                    let v = StorageVol::create_xml(&pool, &overlay_xml(&file, cap, base), 0)
                        .map_err(err)
                        .with_context(|| format!("cannot create the disk image {file}"))?;
                    let p = v.path().map_err(err)?;
                    made.push(v);
                    Ok(p)
                })();
                match r {
                    Ok(p) => overlays.push((target.clone(), p)),
                    Err(e) => {
                        cleanup(made);
                        return Err(e);
                    }
                }
            }
            let xml = match vm_xml(&t.domain_xml, name, &t.name, &overlays) {
                Ok(x) => x,
                Err(e) => {
                    cleanup(made);
                    return Err(e);
                }
            };
            let dom = match define_new(c, &xml) {
                Ok(d) => d,
                Err(e) => {
                    cleanup(made);
                    return Err(e);
                }
            };
            let uuid = dom.uuid_string().map_err(err)?;
            if start {
                dom.create().map_err(err).context("the VM was created but did not start")?;
            }
            Ok(uuid)
        })
    }

    /// Throws away a shut-off VM's changes to its template: each overlay
    /// disk is made again, empty, on its base (keeping its size). Disks
    /// added later, UEFI variables and the TPM are kept.
    pub fn reset_to_template(&self, uuid: &str) -> Result<String> {
        self.not_busy(uuid)?;
        self.with(|c| {
            let d = c.lookup_domain_by_uuid_string(uuid).map_err(|_| anyhow!("no such VM"))?;
            let sum = summary(&d)?;
            if sum.state.is_active() {
                bail!("{} is {}; shut it down first", sum.name, sum.state.label());
            }
            let xml = d.xml_desc(sys::VIR_DOMAIN_XML_INACTIVE).map_err(err)?;
            crate::storage::check_disks(c, &xml)?;
            let mut todo = Vec::new();
            for (target, file) in vm_disks(&xml)? {
                let Ok(v) = c.lookup_storage_vol_by_path(&file) else { continue };
                let vx = v.xml_desc(0).map_err(err)?;
                let doc = Document::parse(&vx)?;
                let Some(base) = doc
                    .descendants()
                    .find(|n| n.has_tag_name("backingStore"))
                    .and_then(|b| b.children().find(|n| n.has_tag_name("path")))
                    .and_then(|p| p.text())
                    .map(String::from)
                else {
                    continue;
                };
                let from_template = c
                    .lookup_storage_vol_by_path(&base)
                    .and_then(|b| b.lookup_storage_pool())
                    .and_then(|p| p.name())
                    .is_ok_and(|n| is_templates_pool(&n));
                if from_template {
                    todo.push((target, v, base));
                }
            }
            if todo.is_empty() {
                bail!("{} was not made from a template", sum.name);
            }
            let mut done = Vec::new();
            for (target, v, base) in todo {
                let pool = v.lookup_storage_pool().map_err(err)?;
                let name = v.name().map_err(err)?;
                let cap = v.info().map_err(err)?.capacity;
                v.delete(0).map_err(err).with_context(|| format!("cannot delete {name}"))?;
                StorageVol::create_xml(&pool, &overlay_xml(&name, cap, &base), 0)
                    .map_err(err)
                    .with_context(|| format!("{target} was emptied but could not be made again; the VM cannot start until it is"))?;
                done.push(target);
            }
            Ok(format!("Reset {} to its template ({}).", sum.name, done.join(", ")))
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

/// A qcow2 overlay image on `base`.
fn overlay_xml(name: &str, capacity: u64, base: &str) -> String {
    format!(
        "<volume><name>{}</name><capacity unit='bytes'>{capacity}</capacity><allocation>0</allocation>\
         <target><format type='qcow2'/></target>\
         <backingStore><path>{}</path><format type='qcow2'/></backingStore></volume>",
        esc(name),
        esc(base)
    )
}

/// A template's definition made into a VM's: its name, the overlays as
/// disks, and the template it came from in VMpire's metadata.
pub fn vm_xml(template_xml: &str, name: &str, template: &str, overlays: &[(String, String)]) -> Result<String> {
    let doc = Document::parse(template_xml)?;
    let root = doc.root_element();
    let mut edits = Vec::new();
    if let Some(n) = child(root, "name") {
        edits.push((n.range(), format!("<name>{}</name>", esc(name))));
    }
    for n in devices(&doc)?.children().filter(|n| is(n, "disk") && n.attribute("device") == Some("disk")) {
        let target = disk_target(n).unwrap_or_default();
        let o = overlays.iter().find(|o| o.0 == target).ok_or_else(|| anyhow!("no image for {target}"))?;
        let s = child(n, "source").ok_or_else(|| anyhow!("{target} has no source"))?;
        edits.push((s.range(), format!("<source file='{}'/>", esc(&o.1))));
    }
    // <vmpire:template> after <vmpire:os>, with the same prefix
    let ns = Some("https://github.com/dowdle/vmpire");
    if let Some(os) = doc.descendants().find(|n| n.tag_name().name() == "os" && n.tag_name().namespace() == ns) {
        let text = &template_xml[os.range()];
        let prefix = text[1..].split(':').next().filter(|p| !p.contains('>') && !p.contains(' ')).unwrap_or("vmpire");
        let at = os.range().end;
        edits.push((at..at, format!("<{prefix}:template>{}</{prefix}:template>", esc(template))));
    }
    Ok(splice(template_xml, edits))
}

/// A name for a new image that no file has yet. A VM or template that was
/// renamed keeps its files, so one that is new may find its name taken.
pub(crate) fn free_file(pool: &StoragePool, stem: &str) -> Result<String> {
    std::iter::once(format!("{stem}.qcow2"))
        .chain((2..1000).map(|i| format!("{stem}_{i}.qcow2")))
        .find(|f| pool.lookup_storage_vol_by_name(f).is_err())
        .ok_or_else(|| anyhow!("too many disk images named {stem}"))
}

/// The file with a VM's UEFI settings, and where it is in the definition.
fn nvram(xml: &str) -> Option<(String, std::ops::Range<usize>)> {
    let doc = Document::parse(xml).ok()?;
    let n = child(child(doc.root_element(), "os")?, "nvram")?;
    // (libvirt may write the path as text or as a source)
    let t = n.children().find(|t| t.is_text() && t.text().is_some_and(|t| t.starts_with('/')));
    let t = t.map(|t| (t.text().unwrap_or_default().to_string(), t.range()));
    t.or_else(|| child(n, "source").and_then(|s| s.attribute_node("file")).map(|a| (a.value().to_string(), a.range_value())))
}

/// Defines a new VM. libvirt names the file with its UEFI settings after it,
/// but a VM that had the name before and was renamed still uses that file.
pub(crate) fn define_new(c: &Connect, xml: &str) -> Result<Domain> {
    let d = c.define_domain_xml(xml).map_err(err).context("libvirt refused the VM definition")?;
    let r = (|| {
        let x = d.xml_desc(sys::VIR_DOMAIN_XML_INACTIVE).map_err(err)?;
        let Some((file, at)) = nvram(&x) else { return Ok(()) };
        let uuid = d.uuid_string().map_err(err)?;
        for o in c.list_all_domains(0).map_err(err)? {
            if o.uuid_string().is_ok_and(|u| u != uuid) && o.xml_desc(sys::VIR_DOMAIN_XML_INACTIVE).ok().and_then(|x| nvram(&x)).is_some_and(|n| n.0 == file) {
                let (dir, name) = file.rsplit_once('/').ok_or_else(|| anyhow!("no folder in {file}"))?;
                c.define_domain_xml(&splice(&x, vec![(at, esc(&format!("{dir}/{uuid}_{name}")))])).map_err(err)?;
                break;
            }
        }
        anyhow::Ok(())
    })();
    if let Err(e) = r {
        // (not with its UEFI settings: they may be the other VM's)
        let _ = d.undefine_flags(sys::VIR_DOMAIN_UNDEFINE_KEEP_NVRAM);
        return Err(e.context("cannot give the VM a file of its own for its UEFI settings"));
    }
    Ok(d)
}

/// VMpire's metadata with another template's name in it, if it has `old`:
/// as libvirt gives it on its own, without the namespace.
fn made_from_renamed(metadata: &str, old: &str, new: &str) -> Option<String> {
    let doc = Document::parse(metadata).ok()?;
    let n = doc.descendants().find(|n| n.tag_name().name() == "template").filter(|n| n.text() == Some(old))?;
    let t = n.first_child()?.range();
    Some(splice(metadata, vec![(t, esc(new))]))
}

impl Hypervisor {
    /// Renames a shut-off VM. Its files keep their names.
    pub fn rename_vm(&self, uuid: &str, new: &str) -> Result<String> {
        if !valid_vm_name(new) {
            bail!("VM names may use letters, digits and . _ - (up to 64, not starting with . or -)");
        }
        let _busy = self.claim(uuid, "renaming")?;
        self.with(|c| {
            let d = c.lookup_domain_by_uuid_string(uuid).map_err(|_| anyhow!("no such VM"))?;
            let sum = summary(&d)?;
            if sum.name == new {
                bail!("it has that name already");
            }
            if sum.state.is_active() {
                bail!("{} is {}; shut it down first", sum.name, sum.state.label());
            }
            if d.has_managed_save(0).unwrap_or(false) {
                bail!("{} has a saved state: start it and shut it down first", sum.name);
            }
            if c.lookup_domain_by_name(new).is_ok() {
                bail!("there is already a VM named {new}");
            }
            d.rename(new, 0).map_err(err)?;
            Ok(sum.name)
        })
    }

    /// The VMs made from templates: (UUID, template).
    pub fn made_from(&self) -> Result<Vec<(String, String)>> {
        self.with(|c| {
            let all = c.list_all_domains(0).map_err(err)?;
            Ok(all.iter().filter_map(|d| Some((d.uuid_string().ok()?, made_from(&d.xml_desc(sys::VIR_DOMAIN_XML_INACTIVE).ok()?)?))).collect())
        })
    }

    /// Has the VMs made from a template say its new name. Returns those
    /// that do not.
    pub fn rename_made_from(&self, old: &str, new: &str) -> Result<Vec<String>> {
        const NS: &str = "https://github.com/dowdle/vmpire";
        self.with(|c| {
            let mut left = Vec::new();
            for d in c.list_all_domains(0).map_err(err)? {
                let kind = sys::VIR_DOMAIN_METADATA_ELEMENT as i32;
                let Ok(had) = d.metadata(kind, Some(NS), sys::VIR_DOMAIN_AFFECT_CONFIG) else { continue };
                let Some(now) = made_from_renamed(&had, old, new) else { continue };
                let live = if d.is_active().unwrap_or(false) { sys::VIR_DOMAIN_AFFECT_LIVE } else { 0 };
                if d.set_metadata(kind, Some(&now), Some("vmpire"), Some(NS), sys::VIR_DOMAIN_AFFECT_CONFIG | live).is_err() {
                    left.push(d.name().unwrap_or_default());
                }
            }
            Ok(left)
        })
    }
}

/// VMpire's metadata element naming the template a VM was made from.
fn is_made_from(n: &roxmltree::Node) -> bool {
    n.tag_name().name() == "template" && n.tag_name().namespace() == Some("https://github.com/dowdle/vmpire")
}

/// The template a VM was made from, from VMpire's metadata.
pub fn made_from(domain_xml: &str) -> Option<String> {
    let doc = Document::parse(domain_xml).ok()?;
    doc.descendants()
        .find(is_made_from)
        .and_then(|n| n.text())
        .map(String::from)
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
    fn renamed() {
        let db = crate::db::open_memory().unwrap();
        crate::accounts::add_user(&db, "ann", "a long password", crate::accounts::Level::Admin, true).unwrap();
        let ann = crate::accounts::get_user(&db, "ann").unwrap();
        for n in ["deb", "other"] {
            insert(&db, &Template { id: 0, name: n.into(), os: "linux".into(), domain_xml: "<domain/>".into(), disks: vec![], source_vm: "x".into(), created_by: None, created_by_id: None, created_at: 0, note: None }, &ann).unwrap();
        }
        crate::distro::set_template(&db, "deb", "debian", 1).unwrap();
        for bad in ["other", "OTHER", "deb", "a b", ""] {
            assert!(rename(&db, "deb", bad).is_err(), "{bad}");
        }
        rename(&db, "deb", "Deb").unwrap();
        assert_eq!(crate::distro::of_template(&db, "Deb").as_deref(), Some("debian"));
        rename(&db, "Deb", "class").unwrap();
        assert!(!exists(&db, "deb").unwrap() && exists(&db, "class").unwrap());
        assert_eq!((crate::distro::of_template(&db, "class").as_deref(), crate::distro::of_template(&db, "deb")), (Some("debian"), None));

        let m = "<vm>\n  <os>linux</os>\n  <template>deb</template>\n</vm>";
        assert_eq!(made_from_renamed(m, "deb", "class").unwrap(), m.replace(">deb<", ">class<"));
        assert!(made_from_renamed(m, "de", "class").is_none());
        // both ways that libvirt writes where the UEFI settings are
        let x = VM.replace("web1_VARS.fd</nvram>", "web1_VARS.fd</nvram>\n");
        let (f, at) = nvram(&x).unwrap();
        assert_eq!((f.as_str(), &x[at]), ("/var/lib/libvirt/qemu/nvram/web1_VARS.fd", "/var/lib/libvirt/qemu/nvram/web1_VARS.fd"));
        let x = "<domain><os><nvram type='file'><source file='/n/a.fd'/></nvram></os></domain>";
        let (f, at) = nvram(x).unwrap();
        assert_eq!((f.as_str(), &x[at]), ("/n/a.fd", "/n/a.fd"));
        assert!(nvram("<domain><os/></domain>").is_none());
    }

    /// libvirt's test driver.
    #[test]
    fn vm_renamed() {
        let hv = Hypervisor::new("test:///default");
        let v = hv.list().unwrap().into_iter().find(|v| v.name == "test").unwrap();
        assert!(hv.rename_vm(&v.uuid, "b").unwrap_err().to_string().contains("shut it down"));
        assert!(hv.rename_vm(&v.uuid, "a b").is_err() && hv.rename_vm(&v.uuid, "test").is_err());
    }

    #[test]
    fn notes() {
        let db = crate::db::open_memory().unwrap();
        crate::accounts::add_user(&db, "ann", "a long password", crate::accounts::Level::Admin, true).unwrap();
        let ann = crate::accounts::get_user(&db, "ann").unwrap();
        let t = |name: &str, from: &str| Template { id: 0, name: name.into(), os: "linux".into(), domain_xml: "<domain/>".into(), disks: vec![], source_vm: from.into(), created_by: None, created_by_id: None, created_at: 0, note: None };
        insert(&db, &t("deb", "debian-13-nocloud-amd64.qcow2"), &ann).unwrap();
        insert(&db, &t("mine", "web-01"), &ann).unwrap();
        // an image's own, until someone writes another
        assert!(get(&db, "deb").unwrap().note().contains("no SSH server"));
        assert_eq!(get(&db, "mine").unwrap().note(), "");
        set_note(&db, "deb", " Has nginx.\n User: ann ").unwrap();
        assert_eq!(get(&db, "deb").unwrap().note(), "Has nginx. User: ann");
        set_note(&db, "deb", "").unwrap();
        assert_eq!(get(&db, "deb").unwrap().note(), "");
        assert!(set_note(&db, "deb", &"x".repeat(MAX_NOTE + 1)).is_err() && set_note(&db, "none", "x").is_err());
    }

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
        let ov = vec![("vda".to_string(), "/i/new1.qcow2".to_string()), ("vdb".to_string(), "/i/new1-vdb.qcow2".to_string())];
        let v = vm_xml(&x, "new1", "base", &ov).unwrap();
        assert!(v.contains("<name>new1</name>") && v.contains("/i/new1.qcow2") && v.contains("/i/new1-vdb.qcow2"));
        assert!(!v.contains("/t/base-"));
        assert_eq!(made_from(&v).as_deref(), Some("base"));
        assert_eq!(made_from(VM), None);
        // a template made from that clone names no template; its clones name it alone
        let t2 = template_xml(&v, "base2", &bases).unwrap();
        assert_eq!(made_from(&t2), None);
        let v2 = vm_xml(&t2, "new2", "base2", &ov).unwrap();
        assert_eq!(made_from(&v2).as_deref(), Some("base2"));
        assert_eq!(v2.matches("vmpire:template>").count(), 2);
    }

    #[test]
    fn backing() {
        assert_eq!(backing_path("<volume><name>a</name><target/></volume>"), None);
        assert_eq!(backing_path("<volume><backingStore/></volume>"), None);
        assert_eq!(backing_path("<volume><backingStore><path>/t/b.qcow2</path></backingStore></volume>").as_deref(), Some("/t/b.qcow2"));
    }
}
