//! Moving disks between storage locations, and the long jobs VMs may be
//! busy with. A shut-off VM's disk is copied by libvirt; a running VM's by
//! QEMU while it is used, which then switches to the copy. Either way the
//! old file goes only when the VM's definition names the new one.

use crate::edit::{child, devices, disk_target, is, splice};
use crate::hv::{Hypervisor, err, summary};
use crate::log;
use crate::spec::esc;
use crate::storage::{Location, known_pools, pool_of};
use anyhow::{Context, Result, anyhow, bail};
use roxmltree::Document;
use rusqlite::{Connection, params};
use std::collections::HashMap;
use std::ffi::CString;
use std::path::Path;
use std::sync::atomic::{AtomicU8, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use virt::connect::Connect;
use virt::domain::Domain;
use virt::storage_pool::StoragePool;
use virt::storage_vol::StorageVol;
use virt::stream::Stream;
use virt::sys;

/// How far a job is.
#[derive(Debug, Clone)]
enum Progress {
    /// A file growing to about this many bytes.
    File(String, u64),
    Percent(u64),
}

#[derive(Debug, Clone)]
struct Job {
    what: String,
    progress: Progress,
    /// How it ended: a message, or what went wrong.
    result: Option<std::result::Result<String, String>>,
    /// For jobs that can be cancelled.
    stop: Option<Stop>,
}

/// Lets a job be cancelled, until it keeps what it made.
#[derive(Debug, Clone)]
pub struct Stop {
    state: Arc<AtomicU8>,
    /// Who started the job, and so may cancel it.
    by: String,
    /// What is cancelled, such as "the download of x.iso".
    what: String,
}

const GOING: u8 = 0;
const CANCELLED: u8 = 1;
const KEPT: u8 = 2;

impl Stop {
    pub fn new(by: &str, what: &str) -> Stop {
        Stop { state: Arc::new(AtomicU8::new(GOING)), by: by.into(), what: what.into() }
    }

    /// Asks the job to stop. False if it is too late.
    fn ask(&self) -> bool {
        self.state.compare_exchange(GOING, CANCELLED, SeqCst, SeqCst).is_ok() || self.asked()
    }

    #[cfg(test)]
    pub(crate) fn cancel_now(&self) {
        self.ask();
    }

    pub fn asked(&self) -> bool {
        self.state.load(SeqCst) == CANCELLED
    }

    /// An error once the job is cancelled: for between its steps.
    pub fn check(&self) -> Result<()> {
        if self.asked() { Err(anyhow!("cancelled")) } else { Ok(()) }
    }

    /// Before the job keeps what it made: from here on it is too late.
    pub fn keep(&self) -> Result<()> {
        self.state.compare_exchange(GOING, KEPT, SeqCst, SeqCst).map(|_| ()).map_err(|_| anyhow!("cancelled"))
    }
}

/// Jobs by what they work on: a VM's UUID, or a template's key.
#[derive(Default)]
pub struct Jobs(HashMap<String, Job>);

pub fn template_key(name: &str) -> String {
    format!("template:{}", name.to_lowercase())
}

/// A template being imported from a disk image.
pub fn import_key(name: &str) -> String {
    format!("import:{}", name.to_lowercase())
}

pub fn pool_key(name: &str) -> String {
    format!("pool:{}", name.to_lowercase())
}

/// Marks something busy until dropped.
pub struct Busy<'a> {
    hv: &'a Hypervisor,
    key: String,
}

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        self.hv.jobs().0.remove(&self.key);
    }
}

/// One disk to be moved.
struct Plan {
    uuid: String,
    vm: String,
    target: String,
    from: String,
    /// The old file is in VMpire's storage, so it is deleted afterwards.
    ours: bool,
    backing: Option<(String, String)>,
    capacity: u64,
    running: bool,
    pool: String,
    file: String,
    location: String,
}

impl Plan {
    fn volume_xml(&self) -> String {
        let backing = self
            .backing
            .as_ref()
            .map(|(p, f)| format!("<backingStore><path>{}</path><format type='{}'/></backingStore>", esc(p), esc(f)))
            .unwrap_or_default();
        format!(
            "<volume><name>{}</name><capacity unit='bytes'>{}</capacity><allocation>0</allocation>\
             <target><format type='qcow2'/></target>{backing}</volume>",
            esc(&self.file),
            self.capacity
        )
    }
}

/// The definition with a disk's image replaced by a qcow2 file.
fn with_image(xml: &str, target: &str, file: &str) -> Result<String> {
    let doc = Document::parse(xml)?;
    let disk = devices(&doc)?
        .children()
        .find(|n| is(n, "disk") && disk_target(*n).as_deref() == Some(target))
        .ok_or_else(|| anyhow!("no disk {target}"))?;
    let source = child(disk, "source").ok_or_else(|| anyhow!("{target} has no source"))?;
    let mut edits = vec![(source.range(), format!("<source file='{}'/>", esc(file)))];
    if let Some(b) = child(disk, "backingStore") {
        edits.push((b.range(), String::new()));
    }
    if let Some(t) = child(disk, "driver").and_then(|d| d.attribute_node("type")) {
        edits.push((t.range_value(), "qcow2".into()));
    }
    Ok(splice(xml, edits))
}

/// What a running VM's definition says of a copy: None, no copy; else
/// its file and whether it has caught up.
fn mirror(live_xml: &str, target: &str) -> Option<(String, bool)> {
    let doc = Document::parse(live_xml).ok()?;
    let disk = devices(&doc).ok()?.children().find(|n| is(n, "disk") && disk_target(*n).as_deref() == Some(target))?;
    let m = child(disk, "mirror")?;
    let file = child(m, "source").and_then(|s| s.attribute("file")).or(m.attribute("file"))?;
    Some((file.to_string(), m.attribute("ready") == Some("yes")))
}

fn source_of(xml: &str, target: &str) -> Option<String> {
    let doc = Document::parse(xml).ok()?;
    let disk = devices(&doc).ok()?.children().find(|n| is(n, "disk") && disk_target(*n).as_deref() == Some(target))?;
    child(disk, "source")?.attribute("file").map(String::from)
}

fn block_copy(d: &Domain, target: &str, file: &str, shallow: bool) -> Result<()> {
    let disk = CString::new(target)?;
    let dest = CString::new(format!("<disk type='file'><source file='{}'/><driver type='qcow2'/></disk>", esc(file)))?;
    let mut flags = sys::VIR_DOMAIN_BLOCK_COPY_REUSE_EXT | sys::VIR_DOMAIN_BLOCK_COPY_TRANSIENT_JOB;
    if shallow {
        flags |= sys::VIR_DOMAIN_BLOCK_COPY_SHALLOW;
    }
    // SAFETY: the domain is open and the strings outlive the call; no parameters.
    let r = unsafe { sys::virDomainBlockCopy(d.as_ptr(), disk.as_ptr(), dest.as_ptr(), std::ptr::null_mut(), 0, flags) };
    if r < 0 { Err(err(virt::error::Error::last_error())) } else { Ok(()) }
}

fn block_job_end(d: &Domain, target: &str, pivot: bool) -> Result<()> {
    let disk = CString::new(target)?;
    let flags = if pivot { sys::VIR_DOMAIN_BLOCK_JOB_ABORT_PIVOT } else { 0 };
    // SAFETY: as above.
    let r = unsafe { sys::virDomainBlockJobAbort(d.as_ptr(), disk.as_ptr(), flags) };
    if r < 0 { Err(err(virt::error::Error::last_error())) } else { Ok(()) }
}

/// The share of a running copy that is done, or None if there is no job.
fn block_job_percent(d: &Domain, target: &str) -> Option<u64> {
    let disk = CString::new(target).ok()?;
    let mut i: sys::virDomainBlockJobInfo = unsafe { std::mem::zeroed() };
    // SAFETY: as above, with a struct to fill in.
    let r = unsafe { sys::virDomainGetBlockJobInfo(d.as_ptr(), disk.as_ptr(), &mut i, 0) };
    #[allow(clippy::unnecessary_cast)]
    (r > 0).then(|| (i.cur as u64 * 100).checked_div(i.end as u64).unwrap_or(0))
}

/// Copies and switches one disk. On failure the copy is gone and the VM
/// is as it was.
fn run(hv: &Hypervisor, p: &Plan) -> Result<String> {
    let c = hv.own()?;
    let d = c.lookup_domain_by_uuid_string(&p.uuid).map_err(|_| anyhow!("no such VM"))?;
    let src = c.lookup_storage_vol_by_path(&p.from).map_err(err)?;
    let pool = Hypervisor::pool(&c, &p.pool)?;
    let new = if p.running {
        StorageVol::create_xml(&pool, &p.volume_xml(), 0).map_err(err)
    } else if let Some((base, _)) = &p.backing {
        copy_overlay(&c, &d, &pool, &src, &p.file, base)
    } else {
        StorageVol::create_xml_from(&pool, &p.volume_xml(), &src, 0).map_err(err)
    }
    .context("cannot copy the disk")?;
    let path = new.path().map_err(err)?;
    let switched = if p.running { run_live(hv, p, &d, &path) } else { switch_definition(&c, &d, &p.target, &p.from, &path) };
    if let Err(e) = switched {
        // (never the file a definition names)
        let named = [0, sys::VIR_DOMAIN_XML_INACTIVE].iter().any(|f| d.xml_desc(*f).is_ok_and(|x| source_of(&x, &p.target).as_ref() == Some(&path)));
        if !named {
            let _ = new.delete(0);
        }
        return Err(e);
    }
    let done = format!("Moved {} to {}.", p.target, p.location);
    if !p.ours {
        return Ok(format!("{done} The old file, {}, is not in VMpire's storage and was kept.", p.from));
    }
    match src.delete(0) {
        Ok(()) => Ok(done),
        Err(e) => Ok(format!("{done} The old file, {}, could not be deleted: {}.", p.from, e.message())),
    }
}

/// Copies an image that is based on another, such as a template's, byte by
/// byte, so that the copy is based on it too: libvirt's own copies hold all of
/// what is in both. On failure there is no copy.
fn copy_overlay(c: &Connect, d: &Domain, pool: &StoragePool, src: &StorageVol, file: &str, base: &str) -> Result<StorageVol> {
    // (raw, so that libvirt writes nothing of its own into it)
    let xml = format!("<volume><name>{}</name><capacity>0</capacity><allocation>0</allocation><target><format type='raw'/></target></volume>", esc(file));
    let changed = || Ok::<_, anyhow::Error>(changed_at(&src.xml_desc(0).map_err(err)?));
    let before = changed()?;
    let new = StorageVol::create_xml(pool, &xml, 0).map_err(err)?;
    let r = (|| {
        copy_bytes(c, src, &new)?;
        // (nothing keeps others, such as virsh, from starting it meanwhile)
        if d.is_active().map_err(err)? || changed()? != before {
            bail!("the VM was started, or its disk changed, during the copy; the disk stays where it was");
        }
        settled(|| pool.refresh(0).map_err(err))?;
        let v = pool.lookup_storage_vol_by_name(file).map_err(err)?;
        if crate::templates::backing_path(&v.xml_desc(0).map_err(err)?).as_deref() != Some(base) {
            bail!("the copy is not based on {base}");
        }
        Ok(v)
    })();
    if r.is_err() {
        let _ = settled(|| new.delete(0).map_err(err));
    }
    r
}

/// When an image was last written to, from libvirt's description of it.
fn changed_at(volume_xml: &str) -> Option<String> {
    let doc = Document::parse(volume_xml).ok()?;
    doc.descendants().find(|n| n.has_tag_name("mtime"))?.text().map(String::from)
}

fn copy_bytes(c: &Connect, src: &StorageVol, new: &StorageVol) -> Result<()> {
    let (from, to) = (Stream::new(c, 0).map_err(err)?, Stream::new(c, 0).map_err(err)?);
    src.download(&from, 0, 0, 0).map_err(err)?;
    if let Err(e) = new.upload(&to, 0, 0, 0) {
        let _ = from.abort();
        return Err(err(e));
    }
    let mut buf = vec![0; 256 * 1024];
    let r = (|| {
        loop {
            let n = from.recv(&mut buf).map_err(err)? as usize;
            if n == 0 {
                return Ok(());
            }
            let mut sent = 0;
            while sent < n {
                match to.send(&buf[sent..n]).map_err(err)? {
                    0 => bail!("libvirt takes no more of the copy"),
                    m => sent += m as usize,
                }
            }
        }
    })();
    if r.is_err() {
        let _ = (from.abort(), to.abort());
        return r;
    }
    // (only this says whether all of it was written)
    let read = from.finish().map_err(err);
    to.finish().map_err(err)?;
    read
}

/// libvirt looks at a storage pool by itself after a copy, and refuses other
/// work on it for that moment.
fn settled<T>(f: impl Fn() -> Result<T>) -> Result<T> {
    for _ in 0..20 {
        if let Ok(x) = f() {
            return Ok(x);
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    f()
}

fn switch_definition(c: &Connect, d: &Domain, target: &str, from: &str, path: &str) -> Result<()> {
    let xml = d.xml_desc(sys::VIR_DOMAIN_XML_INACTIVE).map_err(err)?;
    match source_of(&xml, target) {
        Some(f) if f == path => return Ok(()),
        Some(f) if f == from => {}
        _ => bail!("{target} was changed meanwhile"),
    }
    c.define_domain_xml(&with_image(&xml, target, path)?).map_err(err).context("libvirt refused the change")?;
    Ok(())
}

fn run_live(hv: &Hypervisor, p: &Plan, d: &Domain, path: &str) -> Result<()> {
    let stopped = || anyhow!("{} stopped while its disk was being copied; the disk stays where it was", p.vm);
    block_copy(d, &p.target, path, p.backing.is_some())?;
    loop {
        std::thread::sleep(Duration::from_secs(1));
        if !d.is_active().map_err(err)? {
            return Err(stopped());
        }
        let live = d.xml_desc(0).map_err(err)?;
        match mirror(&live, &p.target) {
            Some((_, true)) => break,
            Some(_) => hv.set_percent(&p.uuid, block_job_percent(d, &p.target).unwrap_or(0)),
            None => bail!("the copy failed (is {} full?); the disk stays where it was", p.location),
        }
    }
    if let Err(e) = block_job_end(d, &p.target, true) {
        if !d.is_active().unwrap_or(false) {
            return Err(stopped());
        }
        let _ = block_job_end(d, &p.target, false);
        return Err(e).context("the VM could not switch to the copy");
    }
    let c = hv.own()?;
    let d = c.lookup_domain_by_uuid_string(&p.uuid).map_err(err)?;
    switch_definition(&c, &d, &p.target, &p.from, path)
}

impl Hypervisor {
    /// A connection of its own, for work that takes long: the shared one is
    /// held by whoever uses it.
    pub(crate) fn own(&self) -> Result<Connect> {
        Connect::open(Some(self.uri())).map_err(err).with_context(|| format!("cannot connect to libvirt at {}", self.uri()))
    }

    /// Marks a VM or template busy, unless it is already.
    pub fn claim(&self, key: &str, what: &str) -> Result<Busy<'_>> {
        self.begin(key, what, Progress::Percent(0))?;
        Ok(Busy { hv: self, key: key.to_ascii_lowercase() })
    }

    fn begin(&self, key: &str, what: &str, progress: Progress) -> Result<()> {
        self.not_busy(key)?;
        self.jobs().0.insert(key.to_ascii_lowercase(), Job { what: what.into(), progress, result: None, stop: None });
        Ok(())
    }

    pub fn not_busy(&self, key: &str) -> Result<()> {
        match self.jobs().0.get(&key.to_ascii_lowercase()) {
            Some(j) if j.result.is_none() => bail!("busy: {}; wait until that is done", j.what),
            _ => Ok(()),
        }
    }

    /// What a VM's job is at now.
    pub(crate) fn set_job(&self, key: &str, what: &str) {
        if let Some(j) = self.jobs().0.get_mut(&key.to_ascii_lowercase()) {
            j.what = what.into();
        }
    }

    fn set_percent(&self, key: &str, n: u64) {
        if let Some(j) = self.jobs().0.get_mut(&key.to_ascii_lowercase()) {
            j.progress = Progress::Percent(n);
        }
    }

    /// Shows a job's progress by how large a file has grown.
    fn set_file(&self, key: &str, file: String, total: u64) {
        if let Some(j) = self.jobs().0.get_mut(&key.to_ascii_lowercase()) {
            j.progress = Progress::File(file, total);
        }
    }

    /// Does long work on something in the background, which is busy until
    /// then. `work` is given a way to tell how far it is; `done` is told
    /// how it ended, as `job_result` is.
    pub fn in_background(
        self: &Arc<Self>,
        key: &str,
        what: &str,
        work: impl FnOnce(&dyn Fn(&str, u64)) -> Result<String> + Send + 'static,
        done: impl FnOnce(&std::result::Result<String, String>) + Send + 'static,
    ) -> Result<()> {
        self.in_background_until(None, key, what, work, done)
    }

    /// The same, for work that can be cancelled: it checks `stop`, and
    /// cleans up when that says so.
    pub fn in_background_until(
        self: &Arc<Self>,
        stop: Option<Stop>,
        key: &str,
        what: &str,
        work: impl FnOnce(&dyn Fn(&str, u64)) -> Result<String> + Send + 'static,
        done: impl FnOnce(&std::result::Result<String, String>) + Send + 'static,
    ) -> Result<()> {
        self.begin(key, what, Progress::Percent(0))?;
        if let Some(j) = self.jobs().0.get_mut(&key.to_ascii_lowercase()) {
            j.stop = stop.clone();
        }
        let (hv, key) = (self.clone(), key.to_string());
        std::thread::spawn(move || {
            let tell = |what: &str, percent: u64| {
                hv.set_job(&key, what);
                hv.set_percent(&key, percent);
            };
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&tell))).unwrap_or_else(|_| Err(anyhow!("internal error")));
            let r = match r {
                // (asked for, so not a failure)
                Err(e) => match stop.filter(|s| s.asked()) {
                    Some(s) => Ok(format!("Cancelled {}; nothing was kept.", s.what)),
                    None => Err(format!("{e:#}")),
                },
                Ok(m) => Ok(m),
            };
            done(&r);
            if let Some(j) = hv.jobs().0.get_mut(&key.to_ascii_lowercase()) {
                j.result = Some(r);
            }
        });
        Ok(())
    }

    /// The job a VM is busy with: what, and percent done.
    pub fn job(&self, key: &str) -> Option<(String, u64)> {
        let j = self.jobs().0.get(&key.to_ascii_lowercase()).filter(|j| j.result.is_none()).cloned()?;
        let n = match j.progress {
            Progress::Percent(n) => n,
            Progress::File(f, total) => {
                use std::os::unix::fs::MetadataExt;
                std::fs::metadata(f).map(|m| m.blocks() * 512 * 100).unwrap_or(0).checked_div(total).unwrap_or(0)
            }
        };
        Some((j.what, n.min(99)))
    }

    /// Whether a job that runs can be cancelled by this user, and whether
    /// it has been.
    pub fn cancellable(&self, key: &str, user: &str, admin: bool) -> (bool, bool) {
        let jobs = self.jobs();
        let stop = jobs.0.get(&key.to_ascii_lowercase()).filter(|j| j.result.is_none()).and_then(|j| j.stop.as_ref());
        stop.map_or((false, false), |s| ((admin || s.by == user) && s.state.load(SeqCst) == GOING, s.asked()))
    }

    /// Cancels a job, which then ends by itself, very soon or after the
    /// step it is at.
    pub fn cancel(&self, key: &str, user: &str, admin: bool) -> Result<()> {
        let stop = self.jobs().0.get(&key.to_ascii_lowercase()).filter(|j| j.result.is_none()).and_then(|j| j.stop.clone());
        let stop = stop.ok_or_else(|| anyhow!("it has already ended"))?;
        if !admin && stop.by != user {
            bail!("only {} or an administrator can cancel it", stop.by);
        }
        if !stop.ask() {
            bail!("too late to cancel: it is just being finished");
        }
        Ok(())
    }

    /// The keys of the jobs, busy or ended, whose keys start with `prefix`.
    pub fn job_keys(&self, prefix: &str) -> Vec<String> {
        let mut k: Vec<String> = self.jobs().0.keys().filter(|k| k.starts_with(prefix)).cloned().collect();
        k.sort();
        k
    }

    /// How a VM's last job ended, told once.
    pub fn job_result(&self, key: &str) -> Option<std::result::Result<String, String>> {
        let key = &key.to_ascii_lowercase();
        let mut jobs = self.jobs();
        jobs.0.get(key).filter(|j| j.result.is_some())?;
        jobs.0.remove(key).and_then(|j| j.result)
    }

    /// Starts moving a disk to another location (which is usable). `done`
    /// is told how it ended.
    pub fn move_disk(self: &Arc<Self>, uuid: &str, target: &str, to: &Location, db: Arc<Mutex<Connection>>, done: impl FnOnce(&std::result::Result<String, String>) + Send + 'static) -> Result<String> {
        self.not_busy(uuid)?;
        let (p, total) = self.with(|c| plan(c, uuid, target, to))?;
        if to.space().is_some_and(|s| s.free < total) {
            bail!("{} has too little free space: the disk needs {}", to.name, crate::hv::size_label(total));
        }
        let what = format!("moving {target} to {}", to.name);
        let dest = to.images_dir().join(&p.file).to_string_lossy().into_owned();
        self.begin(uuid, &what, if p.running { Progress::Percent(0) } else { Progress::File(dest.clone(), total) })?;
        let noted = db.lock().unwrap_or_else(|p| p.into_inner()).execute(
            "INSERT OR REPLACE INTO disk_moves (vm_uuid, target, from_file, from_ours, to_file) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![p.uuid, p.target, p.from, p.ours, dest],
        );
        if let Err(e) = noted {
            self.jobs().0.remove(&uuid.to_ascii_lowercase());
            return Err(e.into());
        }
        let hv = self.clone();
        std::thread::spawn(move || {
            // (a panic must not leave the VM busy for ever)
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&hv, &p))).unwrap_or_else(|_| Err(anyhow!("internal error")));
            if let Err(e) = &r {
                eprintln!("vmpired: moving {} of {} to {} failed: {e:#}", p.target, p.vm, p.location);
            }
            // (after a failure, settle_moves makes sure the copy is gone)
            if r.is_ok() {
                let _ = db.lock().unwrap_or_else(|p| p.into_inner()).execute("DELETE FROM disk_moves WHERE to_file = ?1", params![dest]);
            }
            let r = r.map_err(|e| format!("Moving {} to {} failed: {e:#}", p.target, p.location));
            done(&r);
            if let Some(j) = hv.jobs().0.get_mut(&p.uuid.to_ascii_lowercase()) {
                j.result = Some(r);
            }
        });
        Ok(format!("Started {what}."))
    }

    /// Finishes or undoes the moves a vmpired that stopped left behind:
    /// whichever file the VM uses stays, the other goes. What cannot be
    /// settled yet (libvirt may still be copying) is left for next time.
    pub fn settle_moves(&self, db: &Mutex<Connection>) -> Result<()> {
        let lock = || db.lock().unwrap_or_else(|p| p.into_inner());
        let left: Vec<Left> = {
            let db = lock();
            let mut st = db.prepare("SELECT vm_uuid, target, from_file, from_ours, to_file FROM disk_moves")?;
            let row = |r: &rusqlite::Row| Ok(Left { uuid: r.get(0)?, target: r.get(1)?, from: r.get(2)?, ours: r.get(3)?, to: r.get(4)? });
            st.query_map([], row)?.collect::<rusqlite::Result<_>>()?
        };
        for m in left {
            // (one under way has its own thread; claiming keeps new ones off)
            let Ok(_busy) = self.claim(&m.uuid, "tidying up after a move") else { continue };
            match self.with(|c| settle(c, &m)) {
                Ok(()) => {
                    let name = self.get(&m.uuid).map(|v| v.name).unwrap_or_default();
                    let db = lock();
                    db.execute("DELETE FROM disk_moves WHERE to_file = ?1", params![m.to])?;
                    let e = log::Entry {
                        user: log::SELF.into(),
                        kind: "vm".into(),
                        what: "Move disk".into(),
                        vm: Some(m.uuid.clone()),
                        object: name,
                        detail: format!("tidied up after an interrupted move of {}", m.target),
                        ok: true,
                        ..Default::default()
                    };
                    log::write(&db, &e, log::to_stderr);
                }
                Err(e) => eprintln!("vmpired: an unfinished move of {} of {} is not settled yet: {e:#}", m.target, m.uuid),
            }
        }
        Ok(())
    }

    /// Copies a template's images to another location. Returns its
    /// new definition and images; the old ones are left.
    pub fn copy_template(&self, t: &crate::templates::Template, to: &Location) -> Result<(String, Vec<String>)> {
        let c = self.own()?;
        let pool = Hypervisor::pool(&c, &to.templates_pool)?;
        let dir = known_pools(&c)?.into_iter().find(|p| p.name == to.templates_pool).map(|p| p.dir).unwrap_or_default();
        let mode = if self.uri().contains("session") { "0644" } else { "0444" };
        let mut xml = t.domain_xml.clone();
        let mut made: Vec<StorageVol> = Vec::new();
        let r = (|| {
            let mut disks = Vec::new();
            for old in &t.disks {
                let src = c.lookup_storage_vol_by_path(old).map_err(|_| anyhow!("the template's image {old} is missing"))?;
                let name = src.name().map_err(err)?;
                let dest = dir.join(&name).to_string_lossy().into_owned();
                self.set_file(&template_key(&t.name), dest, src.info().map_err(err)?.allocation);
                let vx = format!(
                    "<volume><name>{}</name><capacity>0</capacity><target><format type='qcow2'/>\
                     <permissions><mode>{mode}</mode></permissions></target></volume>",
                    esc(&name)
                );
                let v = StorageVol::create_xml_from(&pool, &vx, &src, 0).map_err(err).with_context(|| format!("cannot copy {name}"))?;
                let new = v.path().map_err(err)?;
                made.push(v);
                let doc = Document::parse(&xml)?;
                let target = devices(&doc)?
                    .children()
                    .filter(|n| is(n, "disk"))
                    .find(|n| child(*n, "source").and_then(|s| s.attribute("file")) == Some(old))
                    .and_then(disk_target)
                    .ok_or_else(|| anyhow!("the template has no disk {old}"))?;
                xml = with_image(&xml, &target, &new)?;
                disks.push(new);
            }
            Ok((xml, disks))
        })();
        if r.is_err() {
            for v in made {
                let _ = v.delete(0);
            }
        }
        r
    }
}

/// A move as recorded in the database.
struct Left {
    uuid: String,
    target: String,
    from: String,
    ours: bool,
    to: String,
}

fn settle(c: &Connect, m: &Left) -> Result<()> {
    let discard = |file: &str| -> Result<()> {
        // a missing disk is not a missing file: wait for it
        let pools = known_pools(c)?;
        if let Some(p) = pool_of(&pools, file) {
            if !p.active {
                bail!("the storage of {file} is missing");
            }
            p.pool.refresh(0).map_err(err)?;
        }
        match c.lookup_storage_vol_by_path(file) {
            Ok(v) => v.delete(0).map(|_| ()).map_err(err),
            Err(_) => Ok(()), // (gone already)
        }
    };
    let Ok(d) = c.lookup_domain_by_uuid_string(&m.uuid) else { return discard(&m.to) };
    if d.is_active().map_err(err)? {
        let live = d.xml_desc(0).map_err(err)?;
        if mirror(&live, &m.target).is_some_and(|(f, _)| f == m.to) {
            block_job_end(&d, &m.target, false)?;
        } else if source_of(&live, &m.target).as_ref() == Some(&m.to) {
            // it had switched, and its definition had not
            switch_definition(c, &d, &m.target, &m.from, &m.to)?;
        }
    }
    let now = source_of(&d.xml_desc(sys::VIR_DOMAIN_XML_INACTIVE).map_err(err)?, &m.target);
    if now.as_ref() != Some(&m.to) {
        discard(&m.to)
    } else if m.ours {
        discard(&m.from)
    } else {
        Ok(())
    }
}

fn plan(c: &Connect, uuid: &str, target: &str, to: &Location) -> Result<(Plan, u64)> {
    let d = c.lookup_domain_by_uuid_string(uuid).map_err(|_| anyhow!("no such VM"))?;
    let sum = summary(&d)?;
    let xml = d.xml_desc(sys::VIR_DOMAIN_XML_INACTIVE).map_err(err)?;
    let running = sum.state.is_active();
    {
        let doc = Document::parse(&xml)?;
        let disk = devices(&doc)?
            .children()
            .find(|n| is(n, "disk") && disk_target(*n).as_deref() == Some(target))
            .ok_or_else(|| anyhow!("no disk {target}"))?;
        if disk.attribute("device").unwrap_or("disk") != "disk" {
            bail!("{target} is not a disk");
        }
    }
    let from = source_of(&xml, target).ok_or_else(|| anyhow!("{target} is not a disk image file"))?;
    if running && source_of(&d.xml_desc(0).map_err(err)?, target).as_ref() != Some(&from) {
        bail!("{target} differs between the running VM and its settings; restart the VM first");
    }
    if !d.list_all_snapshots(0).map_err(err)?.is_empty() {
        bail!("{} has snapshots; delete them first", sum.name);
    }
    if !running && d.has_managed_save(0).map_err(err)? {
        bail!("{} has a saved state; start it and shut it down first", sum.name);
    }
    for o in c.list_all_domains(0).map_err(err)? {
        if o.uuid_string().map_err(err)? != d.uuid_string().map_err(err)?
            && o.xml_desc(sys::VIR_DOMAIN_XML_INACTIVE).is_ok_and(|x| crate::storage::disk_files(&x).is_ok_and(|f| f.contains(&from)))
        {
            bail!("{} uses {from} too", o.name().map_err(err)?);
        }
    }
    let pools = known_pools(c)?;
    let owner = pool_of(&pools, &from);
    if owner.is_some_and(|p| p.name == to.images_pool) {
        bail!("{target} is in {} already", to.name);
    }
    let src = c.lookup_storage_vol_by_path(&from).map_err(|_| anyhow!("{from} is not in a storage pool libvirt knows"))?;
    let vx = src.xml_desc(0).map_err(err)?;
    let vdoc = Document::parse(&vx)?;
    let format_of = |n: roxmltree::Node| n.children().find(|x| x.has_tag_name("format")).and_then(|f| f.attribute("type")).map(String::from);
    let format = vdoc.descendants().find(|n| n.has_tag_name("target")).and_then(format_of).unwrap_or_default();
    if format != "qcow2" && format != "raw" {
        bail!("{target} is a {format} image; only qcow2 and raw images can be moved");
    }
    let backing = vdoc.descendants().find(|n| n.has_tag_name("backingStore")).and_then(|b| {
        let path = b.children().find(|n| n.has_tag_name("path"))?.text()?.to_string();
        Some((path, format_of(b).unwrap_or_else(|| "qcow2".into())))
    });
    let info = src.info().map_err(err)?;
    let name = Path::new(&from).file_name().and_then(|n| n.to_str()).ok_or_else(|| anyhow!("bad file name"))?;
    let file = if name.ends_with(".qcow2") { name.to_string() } else { format!("{}.qcow2", name.trim_end_matches(".img").trim_end_matches(".raw")) };
    let pool = Hypervisor::pool(c, &to.images_pool)?;
    let _ = pool.refresh(0);
    if pool.lookup_storage_vol_by_name(&file).is_ok() {
        bail!("{} already has an image named {file}", to.name);
    }
    let p = Plan {
        uuid: uuid.to_string(),
        vm: sum.name,
        target: target.to_string(),
        ours: owner.is_some(),
        from,
        backing,
        capacity: info.capacity,
        running,
        pool: to.images_pool.clone(),
        file,
        location: to.name.clone(),
    };
    Ok((p, info.allocation))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn definitions() {
        let v = "<volume><target><path>/a</path><timestamps><atime>1.5</atime><mtime>2.25</mtime></timestamps></target></volume>";
        assert_eq!(changed_at(v).as_deref(), Some("2.25"));
        let x = "<domain><devices><disk type='file' device='disk'><driver name='qemu' type='raw' discard='unmap'/>\
                 <source file='/a/x.img'/><backingStore/><target dev='vda' bus='virtio'/><boot order='1'/></disk></devices></domain>";
        let n = with_image(x, "vda", "/b/x&y.qcow2").unwrap();
        assert!(n.contains("<driver name='qemu' type='qcow2' discard='unmap'/><source file='/b/x&amp;y.qcow2'/><target"), "{n}");
        assert_eq!(source_of(&n, "vda").as_deref(), Some("/b/x&y.qcow2"));
        assert!(with_image(x, "vdb", "/b").is_err() && mirror(x, "vda").is_none());
        let live = x.replace("<backingStore/>", "<mirror type='file' job='copy' ready='yes'><format type='qcow2'/><source file='/b/x'/></mirror>");
        assert_eq!(mirror(&live, "vda"), Some(("/b/x".into(), true)));
    }

    #[test]
    fn busy() {
        let hv = Hypervisor::new("test:///default");
        {
            let _b = hv.claim("u", "copying").unwrap();
            assert!(hv.claim("u", "x").is_err() && hv.not_busy("v").is_ok());
            assert_eq!(hv.job("u"), Some(("copying".into(), 0)));
            assert!(hv.job_result("u").is_none());
        }
        assert!(hv.not_busy("u").is_ok() && hv.job("u").is_none());
    }

    #[test]
    fn cancelling() {
        let hv = Arc::new(Hypervisor::new("test:///default"));
        let start = |key: &str| {
            let stop = Stop::new("bob", "the test");
            let s = stop.clone();
            hv.in_background_until(Some(stop.clone()), key, "downloading", move |_| {
                while !s.asked() {
                    std::thread::sleep(Duration::from_millis(5));
                }
                s.keep()?;
                Ok("kept".into())
            }, |_| {}).unwrap();
            stop
        };
        start("a");
        assert!(hv.cancel("a", "carol", false).is_err(), "someone else's");
        assert_eq!(hv.cancellable("a", "carol", false), (false, false));
        assert_eq!(hv.cancellable("a", "bob", false), (true, false));
        hv.cancel("a", "bob", false).unwrap();
        let r = loop {
            if let Some(r) = hv.job_result("a") {
                break r;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        assert!(r.unwrap().starts_with("Cancelled the test;"));
        assert!(hv.cancel("a", "bob", false).is_err(), "it has ended");
        // too late: what it made is being kept
        let s = Stop::new("bob", "the test");
        s.keep().unwrap();
        assert!(!s.ask() && s.check().is_ok());
    }
}
