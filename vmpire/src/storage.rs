//! Storage locations: the folders VM disks and templates are kept in. Each
//! is two libvirt directory pools (disks, and templates' read-only images),
//! recorded with the mount point its disk should be on, so that a disk that
//! is not mounted is noticed rather than written past.

use crate::accounts::User;
use crate::db::now;
use crate::edit::{child, devices, is};
use crate::hv::{Hypervisor, IMAGES_POOL, TEMPLATES_POOL, err, size_label};
use crate::spec::{esc, valid_vm_name};
use anyhow::{Context, Result, anyhow, bail};
use roxmltree::Document;
use rusqlite::{Connection, OptionalExtension, params};
use std::path::{Path, PathBuf};
use virt::connect::Connect;
use virt::storage_pool::StoragePool;
use virt::sys;

/// The location made from the configuration's folders.
pub const MAIN: i64 = 1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location {
    pub id: i64,
    pub name: String,
    pub images_pool: String,
    pub templates_pool: String,
    /// The folder (for the first location, its disks' folder).
    pub folder: String,
    /// Where its disk is mounted; None: not checked.
    pub mount: Option<String>,
    pub is_default: bool,
    /// Users who create VMs may choose it (administrators always may).
    pub for_users: bool,
}

/// Pools that hold VMs' disks, and those that hold templates' images.
pub fn is_images_pool(name: &str) -> bool {
    name == IMAGES_POOL || name.strip_prefix(IMAGES_POOL).is_some_and(|r| r.starts_with('-'))
}

pub fn is_templates_pool(name: &str) -> bool {
    name == TEMPLATES_POOL || name.strip_prefix(TEMPLATES_POOL).is_some_and(|r| r.starts_with('-'))
}

fn row(r: &rusqlite::Row) -> rusqlite::Result<Location> {
    Ok(Location {
        id: r.get(0)?,
        name: r.get(1)?,
        images_pool: r.get(2)?,
        templates_pool: r.get(3)?,
        folder: r.get(4)?,
        mount: r.get(5)?,
        is_default: r.get(6)?,
        for_users: r.get(7)?,
    })
}

const SELECT: &str = "SELECT id, name, images_pool, templates_pool, folder, mount, is_default, for_users FROM storage_locations";

/// All locations, the first one first.
pub fn list(db: &Connection) -> Result<Vec<Location>> {
    let mut st = db.prepare(&format!("{SELECT} ORDER BY id"))?;
    let out = st.query_map([], row)?.collect::<rusqlite::Result<_>>()?;
    Ok(out)
}

pub fn get(db: &Connection, name: &str) -> Result<Location> {
    db.query_row(&format!("{SELECT} WHERE name = ?1"), params![name], row)
        .optional()?
        .ok_or_else(|| anyhow!("no storage location named {name}"))
}

/// The locations a user may put disks in, the default first.
pub fn open_to(db: &Connection, u: &User) -> Result<Vec<Location>> {
    let mut v = list(db)?;
    v.retain(|l| u.is_admin() || l.for_users);
    v.sort_by_key(|l| !l.is_default);
    Ok(v)
}

/// The location a form names, or with none named the user's first choice.
pub fn choose(db: &Connection, u: &User, name: &str) -> Result<Location> {
    let open = open_to(db, u)?;
    if name.is_empty() {
        return open.into_iter().next().ok_or_else(|| anyhow!("no storage location is open to you; ask an administrator"));
    }
    open.into_iter()
        .find(|l| l.name.eq_ignore_ascii_case(name))
        .ok_or_else(|| anyhow!("no storage location named {name} that you may use"))
}

/// The location a pool of VMs is kept in, else the default.
pub fn of_vm_pool(db: &Connection, pool_id: i64) -> Result<Location> {
    let own = db
        .query_row(&format!("{SELECT} WHERE id = (SELECT location_id FROM pools WHERE id = ?1)"), params![pool_id], row)
        .optional()?;
    match own {
        Some(l) => Ok(l),
        None => Ok(db.query_row(&format!("{SELECT} ORDER BY is_default DESC, id LIMIT 1"), [], row)?),
    }
}

pub fn set_of_vm_pool(db: &Connection, pool: &str, location: i64) -> Result<()> {
    db.execute("UPDATE pools SET location_id = ?2 WHERE name = ?1", params![pool, location])?;
    Ok(())
}

fn check_name(db: &Connection, name: &str) -> Result<()> {
    if !valid_vm_name(name) || name.len() > 32 {
        bail!("location names may use letters, digits and . _ - (up to 32, not starting with . or -)");
    }
    if get(db, name).is_ok() {
        bail!("there is already a storage location named {name}");
    }
    Ok(())
}

/// Records a new location, not yet open to users. Its pools are named by
/// its number, so it can be renamed.
pub fn insert(db: &Connection, name: &str, folder: &str, mount: &str) -> Result<Location> {
    check_name(db, name)?;
    for l in list(db)? {
        let (a, b) = (Path::new(&l.folder), Path::new(folder));
        if !l.folder.is_empty() && (a.starts_with(b) || b.starts_with(a)) {
            bail!("{folder} overlaps the storage location {} ({})", l.name, l.folder);
        }
    }
    let id: i64 = db.query_row("SELECT max(id) + 1 FROM storage_locations", [], |r| r.get(0))?;
    db.execute(
        "INSERT INTO storage_locations (id, name, images_pool, templates_pool, folder, mount, is_default, for_users, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, 0, ?7)",
        params![id, name, format!("{IMAGES_POOL}-{id}"), format!("{TEMPLATES_POOL}-{id}"), folder, mount, now()],
    )?;
    get(db, name)
}

pub fn rename(db: &Connection, name: &str, new: &str) -> Result<()> {
    let l = get(db, name)?;
    if !l.name.eq_ignore_ascii_case(new) {
        check_name(db, new)?;
    } else if !valid_vm_name(new) {
        bail!("bad name");
    }
    db.execute("UPDATE storage_locations SET name = ?2 WHERE id = ?1", params![l.id, new])?;
    Ok(())
}

pub fn set_default(db: &Connection, name: &str) -> Result<()> {
    let l = get(db, name)?;
    db.execute("UPDATE storage_locations SET is_default = (id = ?1)", params![l.id])?;
    Ok(())
}

pub fn set_for_users(db: &Connection, name: &str, on: bool) -> Result<()> {
    let l = get(db, name)?;
    db.execute("UPDATE storage_locations SET for_users = ?2 WHERE id = ?1", params![l.id, on])?;
    Ok(())
}

pub fn forget(db: &Connection, l: &Location) -> Result<()> {
    if l.is_default {
        bail!("{} is the default; make another location the default first", l.name);
    }
    db.execute("DELETE FROM storage_locations WHERE id = ?1", params![l.id])?;
    Ok(())
}

pub fn set_main_folder(db: &Connection, folder: &str) -> Result<()> {
    db.execute("UPDATE storage_locations SET folder = ?2 WHERE id = ?1", params![MAIN, folder])?;
    Ok(())
}

// ---- the folders and their disks ----

/// The mount points in a mountinfo file that something is mounted on
/// (an automount point waiting for its disk does not count).
fn mount_points(mountinfo: &str) -> Vec<String> {
    mountinfo
        .lines()
        .filter_map(|l| {
            let (left, right) = l.split_once(" - ")?;
            let fs = right.split(' ').next()?;
            (fs != "autofs").then(|| left.split(' ').nth(4).map(String::from)).flatten()
        })
        .collect()
}

fn mounted() -> Vec<String> {
    std::fs::read_to_string("/proc/self/mountinfo").map(|m| mount_points(&m)).unwrap_or_default()
}

/// The mount point a folder is on.
pub fn mount_of(folder: &Path) -> String {
    let _ = std::fs::metadata(folder); // (mounts it, if it is automounted)
    mounted()
        .into_iter()
        .filter(|m| folder.starts_with(m))
        .max_by_key(String::len)
        .unwrap_or_else(|| "/".into())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Space {
    pub total: u64,
    pub free: u64,
}

impl Space {
    pub fn used(&self) -> u64 {
        self.total.saturating_sub(self.free)
    }
    pub fn percent(&self) -> u64 {
        (self.used() * 100).checked_div(self.total).unwrap_or(0)
    }
    /// Under 5% free, or under 5 GiB (a fifth, on a small disk).
    pub fn low(&self) -> bool {
        self.free < self.total / 20 || self.free < (5 << 30).min(self.total / 5)
    }
    pub fn free_label(&self) -> String {
        size_label(self.free)
    }
    pub fn total_label(&self) -> String {
        size_label(self.total)
    }
}

fn space_of(p: &Path) -> Option<Space> {
    let c = std::ffi::CString::new(p.to_str()?).ok()?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: a valid path and a struct to fill in.
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return None;
    }
    Some(Space { total: s.f_blocks * s.f_frsize, free: s.f_bavail * s.f_frsize })
}

impl Location {
    pub fn images_dir(&self) -> PathBuf {
        if self.id == MAIN { PathBuf::from(&self.folder) } else { Path::new(&self.folder).join("images") }
    }

    /// Why the location cannot be used now, if it cannot.
    pub fn check(&self) -> Result<()> {
        if self.folder.is_empty() {
            return Ok(()); // (not known yet: libvirt will tell)
        }
        let dir = self.images_dir();
        let seen = std::fs::metadata(&dir); // (mounts it, if it is automounted)
        if let Some(m) = &self.mount
            && !mounted().contains(m)
        {
            bail!("the storage location {} is missing: no disk is mounted at {m}", self.name);
        }
        if seen.is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) {
            bail!("the storage location {} is missing: there is no folder {}", self.name, dir.display());
        }
        Ok(())
    }

    pub fn space(&self) -> Option<Space> {
        self.check().ok()?;
        space_of(&self.images_dir())
    }

    /// For a form's list.
    pub fn choice(&self) -> (String, String) {
        let state = match (self.check(), self.space()) {
            (Err(_), _) => " (missing)".to_string(),
            (_, Some(s)) => format!(" ({} free)", s.free_label()),
            _ => String::new(),
        };
        (self.name.clone(), format!("{}{state}", self.name))
    }
}

/// What keeps a location from being healthy, for administrators.
pub fn warnings(all: &[Location]) -> Vec<String> {
    all.iter()
        .filter_map(|l| match l.check() {
            Err(e) => Some(format!("{e:#}").replacen("the storage", "The storage", 1) + "."),
            Ok(()) => l
                .space()
                .filter(Space::low)
                .map(|s| format!("The storage location {} is nearly full: {} free.", l.name, s.free_label())),
        })
        .collect()
}

// ---- libvirt's side ----

/// One of VMpire's pools, as libvirt knows it.
pub(crate) struct KnownPool {
    pub name: String,
    pub dir: PathBuf,
    pub active: bool,
    pub pool: StoragePool,
}

/// VMpire's pools of disks and templates.
pub(crate) fn known_pools(c: &Connect) -> Result<Vec<KnownPool>> {
    let mut out = Vec::new();
    for pool in c.list_all_storage_pools(0).map_err(err)? {
        let name = pool.name().map_err(err)?;
        if !is_images_pool(&name) && !is_templates_pool(&name) {
            continue;
        }
        let x = pool.xml_desc(0).map_err(err)?;
        let dir = Document::parse(&x)?.descendants().find(|n| n.has_tag_name("path")).and_then(|n| n.text()).map(PathBuf::from);
        if let Some(dir) = dir {
            out.push(KnownPool { active: pool.is_active().map_err(err)?, name, dir, pool });
        }
    }
    Ok(out)
}

/// The VMpire pool whose folder a file is in, running or not.
pub(crate) fn pool_of<'a>(pools: &'a [KnownPool], file: &str) -> Option<&'a KnownPool> {
    let dir = Path::new(file).parent()?;
    pools.iter().find(|p| p.dir == dir)
}

/// The image files of a VM's disks.
pub(crate) fn disk_files(domain_xml: &str) -> Result<Vec<String>> {
    let doc = Document::parse(domain_xml)?;
    Ok(devices(&doc)?
        .children()
        .filter(|n| is(n, "disk") && n.attribute("device").unwrap_or("disk") == "disk")
        .filter_map(|n| child(n, "source").and_then(|s| s.attribute("file")).map(String::from))
        .collect())
}

/// Refuses to start a VM whose images are gone, saying why.
pub(crate) fn check_disks(c: &Connect, domain_xml: &str) -> Result<()> {
    let pools = known_pools(c)?;
    for f in disk_files(domain_xml)? {
        let gone = std::fs::metadata(&f).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
        if gone && pool_of(&pools, &f).is_some() {
            bail!("its disk image {f} is not there; is the disk of its storage location mounted?");
        }
    }
    Ok(())
}

/// What is kept in a location.
#[derive(Debug, Clone, Default)]
pub struct Contents {
    /// VMs with a disk here.
    pub vms: Vec<String>,
    /// Images here that no VM uses.
    pub stray: Vec<String>,
    /// The size the disks here may grow to.
    pub promised: u64,
}

impl Contents {
    pub fn promised_label(&self) -> String {
        size_label(self.promised)
    }
}

fn dir_pool_xml(name: &str, dir: &Path) -> String {
    format!("<pool type='dir'><name>{}</name><target><path>{}</path></target></pool>", esc(name), esc(&dir.to_string_lossy()))
}

impl Hypervisor {
    /// Defines and starts a new location's pools (its folders exist).
    pub fn define_location(&self, l: &Location) -> Result<()> {
        self.with(|c| {
            let mut made: Vec<StoragePool> = Vec::new();
            for (name, sub) in [(&l.images_pool, "images"), (&l.templates_pool, "templates")] {
                let r = c.define_storage_pool_xml(&dir_pool_xml(name, &Path::new(&l.folder).join(sub)), 0).map_err(err).and_then(|p| {
                    made.push(p.clone());
                    p.create(0).map_err(err)?;
                    p.set_autostart(true).map_err(err)
                });
                if let Err(e) = r {
                    for p in made {
                        let _ = p.destroy();
                        let _ = p.undefine();
                    }
                    return Err(e).context("cannot set up the libvirt storage pools");
                }
            }
            Ok(())
        })
    }

    /// Makes sure a location can be written to: its disk is there and its
    /// pools run (they stop, or do not start, when the disk is missing).
    pub fn usable(&self, l: &Location) -> Result<()> {
        l.check()?;
        self.with(|c| {
            for name in [&l.images_pool, &l.templates_pool] {
                let p = Self::pool(c, name)?;
                if !p.is_active().map_err(err)? {
                    p.create(0).map_err(err).with_context(|| format!("cannot start the storage location {}", l.name))?;
                }
            }
            Ok(())
        })
    }

    /// The first location's folder, as libvirt has it.
    pub fn main_folder(&self) -> Result<String> {
        self.with(|c| {
            known_pools(c)?
                .into_iter()
                .find(|p| p.name == IMAGES_POOL)
                .map(|p| p.dir.to_string_lossy().into_owned())
                .ok_or_else(|| anyhow!("storage pool {IMAGES_POOL} is missing"))
        })
    }

    pub fn contents(&self, l: &Location) -> Result<Contents> {
        self.with(|c| {
            let dir = l.images_dir();
            let mut out = Contents::default();
            let mut used = Vec::new();
            for d in c.list_all_domains(0).map_err(err)? {
                let Ok(x) = d.xml_desc(sys::VIR_DOMAIN_XML_INACTIVE) else { continue };
                let here: Vec<String> = disk_files(&x).unwrap_or_default().into_iter().filter(|f| Path::new(f).parent() == Some(&dir)).collect();
                if !here.is_empty() {
                    out.vms.push(d.name().map_err(err)?);
                    used.extend(here);
                }
            }
            out.vms.sort_by_key(|n| n.to_lowercase());
            if l.check().is_ok()
                && let Ok(p) = Self::pool(c, &l.images_pool)
            {
                let _ = p.refresh(0);
                for v in p.list_all_volumes(0).unwrap_or_default() {
                    if !used.contains(&v.path().map_err(err)?) {
                        out.stray.push(v.name().map_err(err)?);
                    }
                    out.promised += v.info().map(|i| i.capacity).unwrap_or(0);
                }
            }
            Ok(out)
        })
    }

    /// Takes an empty (or lost) location out of libvirt. Its folder stays.
    pub fn undefine_location(&self, l: &Location, templates: &[String]) -> Result<()> {
        if l.id == MAIN {
            bail!("the first location comes from VMpire's configuration and cannot be removed; close it to users and make another the default instead");
        }
        let k = self.contents(l)?;
        if !k.vms.is_empty() {
            bail!("{} still has disks of {}", l.name, k.vms.join(", "));
        }
        if !templates.is_empty() {
            bail!("{} still has the templates {}", l.name, templates.join(", "));
        }
        if !k.stray.is_empty() {
            bail!("{} still has image files no VM uses: {}", l.name, k.stray.join(", "));
        }
        self.with(|c| {
            for name in [&l.images_pool, &l.templates_pool] {
                if let Ok(p) = Self::pool(c, name) {
                    if p.is_active().map_err(err)? {
                        p.destroy().map_err(err)?;
                    }
                    p.undefine().map_err(err)?;
                }
            }
            Ok(())
        })
    }
}

/// The locations of a VM's disks, by device; not of those kept elsewhere.
pub fn places_of(all: &[Location], d: &crate::hv::VmDetails) -> Vec<(String, String)> {
    let of = |f: &str| all.iter().find(|l| Path::new(f).parent() == Some(l.images_dir().as_path())).map(|l| l.name.clone());
    d.disks.iter().filter(|k| !k.cdrom).filter_map(|k| Some((k.target.clone(), of(k.source.as_deref()?)?))).collect()
}

/// The templates with images in a location.
pub fn templates_in(l: &Location, all: &[crate::templates::Template]) -> Vec<String> {
    if l.id == MAIN {
        // (its templates have a folder of their own: those in no other location)
        return vec![];
    }
    let dir = Path::new(&l.folder).join("templates");
    all.iter().filter(|t| t.disks.iter().any(|d| Path::new(d).parent() == Some(&dir))).map(|t| t.name.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locations() {
        let db = crate::db::open_memory().unwrap();
        crate::accounts::add_user(&db, "alice", "long enough pw", crate::accounts::Level::Admin, false).unwrap();
        crate::accounts::add_user(&db, "bob", "long enough pw", crate::accounts::Level::User, true).unwrap();
        let (alice, bob) = (crate::accounts::get_user(&db, "alice").unwrap(), crate::accounts::get_user(&db, "bob").unwrap());
        let main = choose(&db, &bob, "").unwrap();
        assert_eq!((main.id, main.images_pool.as_str(), main.is_default), (MAIN, IMAGES_POOL, true));
        set_main_folder(&db, "/var/lib/libvirt/images/vmpire").unwrap();

        let big = insert(&db, "big", "/srv/vms", "/srv/vms").unwrap();
        assert_eq!(big.images_pool, "vmpire-images-2");
        assert!(insert(&db, "BIG", "/x", "/").is_err() && insert(&db, "in", "/srv/vms/in", "/").is_err());
        assert!(insert(&db, "over", "/srv", "/").is_err() && insert(&db, "beside", "/srv/vms2", "/").is_ok());
        // closed to users until opened
        assert!(choose(&db, &bob, "big").is_err() && choose(&db, &alice, "big").is_ok());
        set_for_users(&db, "big", true).unwrap();
        set_default(&db, "big").unwrap();
        assert_eq!(choose(&db, &bob, "").unwrap().name, "big");
        rename(&db, "big", "fast").unwrap();
        assert!(rename(&db, "fast", "main").is_err());
        let fast = get(&db, "fast").unwrap();
        assert!(forget(&db, &fast).is_err(), "the default stays");
        set_default(&db, "main").unwrap();
        forget(&db, &get(&db, "fast").unwrap()).unwrap();
        assert_eq!(list(&db).unwrap().len(), 2);
    }

    #[test]
    fn pools_and_mounts() {
        assert!(is_images_pool("vmpire-images") && is_images_pool("vmpire-images-2") && !is_images_pool("vmpire-images2"));
        assert!(is_templates_pool("vmpire-templates-3") && !is_templates_pool("vmpire-iso") && !is_images_pool("vmpire-templates"));
        let m = "22 1 8:1 / / rw shared:1 - ext4 /dev/sda1 rw\n\
                 30 22 0:40 / /srv/vms rw shared:9 - xfs /dev/sdb1 rw\n\
                 31 22 0:41 / /data rw - autofs systemd-1 rw\n";
        assert_eq!(mount_points(m), ["/", "/srv/vms"]);
        let gone = Location {
            id: 2,
            name: "big".into(),
            images_pool: String::new(),
            templates_pool: String::new(),
            folder: "/nowhere/vms".into(),
            mount: Some("/nowhere".into()),
            is_default: false,
            for_users: false,
        };
        assert!(gone.check().unwrap_err().to_string().contains("no disk is mounted at /nowhere"));
        assert_eq!(gone.choice().1, "big (missing)");
        assert!(Space { total: 100 << 30, free: 4 << 30 }.low() && !Space { total: 100 << 30, free: 6 << 30 }.low());
        assert!(!Space { total: 4 << 30, free: 3 << 30 }.low());
    }
}
