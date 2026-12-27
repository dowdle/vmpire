//! Moving a template to another storage location, also while VMs are linked
//! to it: their disks name the template's files, so once these are copied,
//! the helper service points the disks to the copies.
//!
//! Until the template is recorded with its new files, the old ones count,
//! and afterwards the new: a move that failed or was interrupted is settled
//! by pointing whatever is on the others back to those that count. The
//! others are deleted only when nothing is on them.

use crate::helper::{Helper, Image, Request};
use crate::hv::{Hypervisor, err, size_label};
use crate::log;
use crate::moves::template_key;
use crate::storage::{Location, disk_files, is_images_pool, known_pools, pool_of};
use crate::templates::{self, Template, backing_path};
use anyhow::{Context, Result, anyhow, bail};
use rusqlite::{Connection, OptionalExtension, params};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use virt::connect::Connect;
use virt::sys;

/// The disks that are on some images, and the VMs that have them.
#[derive(Debug, Default)]
pub(crate) struct Linked {
    pub disks: Vec<PathBuf>,
    /// UUID and name.
    pub vms: Vec<(String, String)>,
}

/// Finds the disks on `bases`. Refuses if one of them cannot be pointed
/// elsewhere now, naming all VMs that are in the way.
pub(crate) fn linked(c: &Connect, bases: &[String]) -> Result<Linked> {
    let mut out = Linked::default();
    let (mut missing, mut on) = (Vec::new(), Vec::new());
    for p in known_pools(c)? {
        if !p.active {
            missing.push(p.dir);
            continue;
        }
        // (what libvirt remembers of the files may be old)
        p.pool.refresh(0).map_err(err).with_context(|| format!("cannot look at the disks in {} now", p.dir.display()))?;
        for v in p.pool.list_all_volumes(0).map_err(err)? {
            let Some(b) = backing_path(&v.xml_desc(0).map_err(err)?) else { continue };
            let path = v.path().map_err(err)?;
            if bases.contains(&b) {
                if !is_images_pool(&p.name) {
                    bail!("{path} is made from it, and is not a VM's disk");
                }
                out.disks.push(PathBuf::from(&path));
            }
            on.push((path, b));
        }
    }
    if let Some((top, b)) = on.iter().find(|(_, b)| out.disks.iter().any(|d| d == Path::new(b))) {
        bail!("{b}, which is made from it, has another image made from it in turn: {top}");
    }
    let mut why = Vec::new();
    for d in c.list_all_domains(0).map_err(err)? {
        let name = d.name().map_err(err)?;
        let xml = d.xml_desc(sys::VIR_DOMAIN_XML_INACTIVE).map_err(err)?;
        let files = disk_files(&xml)?;
        if files.iter().any(|f| Path::new(f).parent().is_some_and(|p| missing.iter().any(|m| m == p))) {
            why.push(format!("a disk of {name} is in a storage location that is missing"));
        } else if files.iter().any(|f| out.disks.iter().any(|o| o == Path::new(f))) {
            if let Err(e) = crate::diskops::at_rest(&d).and_then(|()| crate::diskops::no_snapshots(&d)) {
                why.push(format!("{e:#}"));
            }
            out.vms.push((d.uuid_string().map_err(err)?, name.clone()));
        }
        if bases.iter().any(|b| crate::helper::names(&xml, b)) {
            why.push(format!("the definition of {name} names its file"));
        }
    }
    if !why.is_empty() {
        bail!("{}", why.join("; "));
    }
    Ok(out)
}

/// A move, as recorded in the database until it is settled.
struct Move {
    template: i64,
    from: Vec<String>,
    to: Vec<String>,
}

fn unsettled(db: &Connection) -> Result<Vec<Move>> {
    let mut st = db.prepare("SELECT template_id, from_files, to_files FROM template_moves")?;
    let lines = |s: String| s.lines().map(String::from).collect();
    let v = st.query_map([], |r| Ok(Move { template: r.get(0)?, from: lines(r.get(1)?), to: lines(r.get(2)?) }))?.collect::<rusqlite::Result<_>>()?;
    Ok(v)
}

/// Refuses while a template has files of a move that is not settled yet.
pub fn check_settled(db: &Connection, t: &Template) -> Result<()> {
    let left = db.query_row("SELECT 1 FROM template_moves WHERE template_id = ?1", params![t.id], |_| Ok(())).optional()?;
    if left.is_some() {
        bail!("moving {} was interrupted, and VMpire is still tidying up; see the activity log or journalctl -u vmpired", t.name);
    }
    Ok(())
}

/// The images to be emptied and deleted, each with the one that counts.
fn others(m: &Move, now: &[String]) -> Result<Vec<(String, String)>> {
    let old = if now == m.to.as_slice() {
        &m.from
    } else if now == m.from.as_slice() {
        &m.to
    } else {
        bail!("the template's images are neither those from before the move nor those from after it");
    };
    if old.len() != now.len() || old.iter().any(|o| now.contains(o)) {
        bail!("the record of the move is not usable");
    }
    Ok(old.iter().cloned().zip(now.iter().cloned()).collect())
}

fn lock(db: &Mutex<Connection>) -> MutexGuard<'_, Connection> {
    db.lock().unwrap_or_else(|p| p.into_inner())
}

impl Hypervisor {
    /// Starts moving a template to another location (which is usable).
    /// VMs linked to it must be shut off, and are busy until it is done.
    /// `done` is told how it ended.
    pub fn move_template(self: &Arc<Self>, helper: &Helper, t: Template, to: &Location, db: Arc<Mutex<Connection>>, done: impl FnOnce(&Result<String, String>) + Send + 'static) -> Result<String> {
        let key = template_key(&t.name);
        self.not_busy(&key)?;
        check_settled(&lock(&db), &t)?;
        let new = self.places_in(&t, to)?;
        let vms = self.with(|c| linked(c, &t.disks))?;
        if !vms.disks.is_empty()
            && let Some(why) = helper.missing()
        {
            bail!("{} is used by VMs, whose disks VMpire's helper service has to change: {why}", t.name);
        }
        for (id, name) in &vms.vms {
            self.not_busy(id).with_context(|| name.clone())?;
        }
        let what = format!("moving the template to {}", to.name);
        let (hv, helper, to, name) = (self.clone(), helper.clone(), to.clone(), t.name.clone());
        let work = move |tell: &dyn Fn(&str, u64)| hv.move_template_now(&helper, &t, &to, &new, &db, tell);
        self.in_background(&key, &what, work, done)?;
        Ok(format!("Started moving the template {name}."))
    }

    /// The files a template's images will be in a location: none may exist.
    fn places_in(&self, t: &Template, to: &Location) -> Result<Vec<String>> {
        let (new, total) = self.with(|c| {
            let pools = known_pools(c)?;
            let pool = pools.iter().find(|p| p.name == to.templates_pool).ok_or_else(|| anyhow!("storage pool {} is missing", to.templates_pool))?;
            if t.disks.iter().any(|d| Path::new(d).parent() == Some(&pool.dir)) {
                bail!("{} is in {} already", t.name, to.name);
            }
            pool.pool.refresh(0).map_err(err)?;
            let (mut new, mut total) = (Vec::new(), 0);
            for d in &t.disks {
                let v = c.lookup_storage_vol_by_path(d).map_err(|_| anyhow!("the template's image {d} is missing"))?;
                let name = v.name().map_err(err)?;
                if pool.pool.lookup_storage_vol_by_name(&name).is_ok() {
                    bail!("{} already has a template image named {name}", to.name);
                }
                total += v.info().map_err(err)?.allocation;
                new.push(pool.dir.join(name).to_string_lossy().into_owned());
            }
            Ok((new, total))
        })?;
        if to.space().is_some_and(|s| s.free < total) {
            bail!("{} has too little free space: the template needs {}", to.name, size_label(total));
        }
        Ok(new)
    }

    fn move_template_now(&self, helper: &Helper, t: &Template, to: &Location, new: &[String], db: &Mutex<Connection>, tell: &dyn Fn(&str, u64)) -> Result<String> {
        let vms = self.with(|c| linked(c, &t.disks))?;
        // (they do not start, change or go until this is done)
        let _busy = vms.vms.iter().map(|(id, name)| self.claim(id, "its template is being moved").with_context(|| name.clone())).collect::<Result<Vec<_>>>()?;
        lock(db).execute(
            "INSERT INTO template_moves (template_id, from_files, to_files) VALUES (?1, ?2, ?3)",
            params![t.id, t.disks.join("\n"), new.join("\n")],
        )?;
        let r = (|| {
            tell(&format!("copying it to {}", to.name), 0);
            let (xml, disks) = self.copy_template(t, to)?;
            if disks != new {
                bail!("the copies are not where they should be");
            }
            for (from, to) in t.disks.iter().zip(new) {
                self.repoint(helper, from, to, tell)?;
            }
            templates::set_images(&lock(db), &t.name, &xml, new)
        })();
        tell("tidying up", 99);
        let tidy = self.settle_template(helper, t.id, db);
        let later = "VMpire tries again every half minute";
        match (r, tidy) {
            (Ok(()), Ok(())) => Ok(match vms.vms.len() {
                0 => format!("Moved the template {} to {}.", t.name, to.name),
                n => format!("Moved the template {} to {}; {n} VM{} linked to it use{} it there.", t.name, to.name, if n == 1 { "" } else { "s" }, if n == 1 { "s" } else { "" }),
            }),
            (Ok(()), Err(e)) => Ok(format!("Moved the template {} to {}, but its old images could not be deleted yet: {e:#}. {later}.", t.name, to.name)),
            (Err(e), Ok(())) => Err(e.context(format!("the template {} stays where it was", t.name))),
            (Err(e), Err(u)) => Err(anyhow!("the template {} stays where it was: {e:#}. The copy could not be removed yet: {u:#}. {later}", t.name)),
        }
    }

    /// Has the helper point all disks on one image to another, its copy.
    fn repoint(&self, helper: &Helper, from: &str, to: &str, tell: &dyn Fn(&str, u64)) -> Result<()> {
        // (its own look at what is linked is newer than this one)
        if !helper.socket.exists() {
            let l = self.with(|c| linked(c, &[from.to_string()]))?;
            return if l.disks.is_empty() { Ok(()) } else { Err(anyhow!("VMpire's helper service is not running on the host")) };
        }
        let image = |path: &str| {
            self.with(|c| {
                let v = c.lookup_storage_vol_by_path(path).map_err(|_| anyhow!("the image {path} is missing"))?;
                let pool = v.lookup_storage_pool().and_then(|p| p.name()).map_err(err)?;
                Ok(Image { pool, volume: v.name().map_err(err)? })
            })
        };
        let r = Request::Repoint { from: image(from)?, to: image(to)? };
        let what = "comparing the copy, and pointing the VMs' disks to it";
        tell(what, 0);
        helper.ask(&r, |s| {
            if let Some(n) = s.strip_suffix('%').and_then(|n| n.parse().ok()) {
                tell(what, n);
            }
        })?;
        Ok(())
    }

    /// Ends a move, done or not: see the top. The template is claimed, and
    /// so are the VMs linked to it.
    fn settle_template(&self, helper: &Helper, id: i64, db: &Mutex<Connection>) -> Result<()> {
        let (m, all) = {
            let db = lock(db);
            (unsettled(&db)?.into_iter().find(|m| m.template == id), templates::list(&db)?)
        };
        let Some(m) = m else { return Ok(()) };
        let t = all.iter().find(|t| t.id == id).ok_or_else(|| anyhow!("the template is gone"))?;
        for (old, now) in others(&m, &t.disks)? {
            if all.iter().any(|t| t.disks.contains(&old)) {
                bail!("{old} is a template's");
            }
            let there = self.with(|c| {
                // a missing disk is not a missing file: wait for it
                let pools = known_pools(c)?;
                let p = pool_of(&pools, &old).filter(|p| p.active).ok_or_else(|| anyhow!("the storage of {old} is missing"))?;
                p.pool.refresh(0).map_err(err)?;
                Ok(c.lookup_storage_vol_by_path(&old).is_ok())
            })?;
            if !there {
                continue;
            }
            // (asked even if nothing seems to be on it: a helper still at
            // work for a vmpired that stopped is waited for this way)
            self.repoint(helper, &old, &now, &|_, _| {})?;
            let users = self.overlays_on(std::slice::from_ref(&old))?;
            if !users.is_empty() {
                bail!("{old} is still used by {}", users.join(", "));
            }
            self.delete_base(&old)?;
        }
        lock(db).execute("DELETE FROM template_moves WHERE template_id = ?1", params![id])?;
        Ok(())
    }

    /// Settles the moves that failed halfway, or that a vmpired that
    /// stopped left behind. In the background: comparing takes a while.
    pub fn settle_template_moves(self: &Arc<Self>, helper: &Helper, db: &Arc<Mutex<Connection>>) -> Result<()> {
        let left = unsettled(&lock(db))?;
        for m in left {
            let t = templates::list(&lock(db))?.into_iter().find(|t| t.id == m.template);
            let Some(t) = t else {
                eprintln!("vmpired: a template that was being moved is gone; look for images of it: {} {}", m.from.join(" "), m.to.join(" "));
                lock(db).execute("DELETE FROM template_moves WHERE template_id = ?1", params![m.template])?;
                continue;
            };
            let key = template_key(&t.name);
            if self.not_busy(&key).is_err() {
                continue; // (under way)
            }
            let (hv, helper, db) = (self.clone(), helper.clone(), db.clone());
            std::thread::spawn(move || {
                let Ok(_busy) = hv.claim(&key, "tidying up after a move") else { return };
                let r = (|| {
                    let old: Vec<String> = others(&m, &t.disks)?.into_iter().map(|o| o.0).collect();
                    let vms = hv.with(|c| linked(c, &old))?.vms;
                    let _busy = vms.iter().map(|v| hv.claim(&v.0, "its template is being moved")).collect::<Result<Vec<_>>>()?;
                    hv.settle_template(&helper, t.id, &db)
                })();
                match r {
                    Ok(()) => {
                        let e = log::Entry {
                            user: log::SELF.into(),
                            kind: "template".into(),
                            what: "Move template".into(),
                            object: t.name.clone(),
                            detail: "tidied up after an interrupted move".into(),
                            ok: true,
                            ..Default::default()
                        };
                        log::write(&lock(&db), &e, log::to_stderr);
                    }
                    Err(e) => eprintln!("vmpired: an unfinished move of the template {} is not settled yet: {e:#}", t.name),
                }
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &[&str]) -> Vec<String> {
        s.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn what_counts() {
        let m = Move { template: 1, from: v(&["/a/x", "/a/y"]), to: v(&["/b/x", "/b/y"]) };
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        // not recorded yet: back to the old files
        assert_eq!(others(&m, &m.from).unwrap(), [pair("/b/x", "/a/x"), pair("/b/y", "/a/y")]);
        // recorded: on to the new ones
        assert_eq!(others(&m, &m.to).unwrap(), [pair("/a/x", "/b/x"), pair("/a/y", "/b/y")]);
        assert!(others(&m, &v(&["/a/x", "/b/y"])).is_err(), "a mixture");
        assert!(others(&Move { template: 1, from: v(&["/a/x"]), to: v(&["/a/x"]) }, &v(&["/a/x"])).is_err(), "never what counts");
        assert!(others(&Move { template: 1, from: v(&["/a/x"]), to: v(&["/b/x", "/b/y"]) }, &v(&["/a/x"])).is_err());
    }

    #[test]
    fn recorded() {
        let db = crate::db::open_memory().unwrap();
        db.execute_batch(
            "INSERT INTO templates (id, name, os, domain_xml, disks, source_vm, created_at) VALUES (1, 't', 'linux', '<domain/>', '/a/x', 'v', 0);",
        )
        .unwrap();
        let t = templates::get(&db, "t").unwrap();
        assert!(check_settled(&db, &t).is_ok());
        db.execute("INSERT INTO template_moves (template_id, from_files, to_files) VALUES (1, '/a/x\n/a/y', '/b/x\n/b/y')", []).unwrap();
        assert!(check_settled(&db, &t).is_err());
        let m = unsettled(&db).unwrap().remove(0);
        assert_eq!((m.template, m.from, m.to), (1, v(&["/a/x", "/a/y"]), v(&["/b/x", "/b/y"])));
    }
}
