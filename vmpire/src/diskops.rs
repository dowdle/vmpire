//! Work on a shut-off VM's disk that the helper service does, in the
//! background: giving freed space back to the host, and growing a disk
//! together with its last partition.

use crate::edit::Edit;
use crate::helper::{Helper, Request};
use crate::hv::{Hypervisor, err, size_label, summary};
use anyhow::{Result, anyhow, bail};
use std::sync::Arc;
use virt::domain::Domain;
use virt::sys;

/// Refuses a VM whose disks must not change behind its back: one that
/// runs, or whose memory was saved with its disks as they are now.
pub(crate) fn at_rest(d: &Domain) -> Result<()> {
    let sum = summary(d)?;
    if sum.state.is_active() {
        bail!("{} is {}; shut it down first", sum.name, sum.state.label());
    }
    if d.has_managed_save(0).map_err(err)? {
        bail!("{} has a saved state; start it and shut it down first", sum.name);
    }
    Ok(())
}

pub(crate) fn no_snapshots(d: &Domain) -> Result<()> {
    if !d.list_all_snapshots(0).map_err(err)?.is_empty() {
        bail!("{} has snapshots; delete them first", d.name().map_err(err)?);
    }
    Ok(())
}

impl Hypervisor {
    /// Whether the helper can work on a disk now; returns the space it takes.
    pub(crate) fn ready(&self, helper: &Helper, uuid: &str, target: &str) -> Result<u64> {
        if let Some(why) = helper.missing() {
            bail!("{why}");
        }
        self.not_busy(uuid)?;
        self.with(|c| {
            let d = c.lookup_domain_by_uuid_string(uuid).map_err(|_| anyhow!("no such VM"))?;
            at_rest(&d)?;
            no_snapshots(&d)?;
            let xml = d.xml_desc(sys::VIR_DOMAIN_XML_INACTIVE).map_err(err)?;
            let (_, file) = crate::templates::vm_disks(&xml)?.into_iter().find(|x| x.0 == target).ok_or_else(|| anyhow!("no disk {target}"))?;
            let v = c.lookup_storage_vol_by_path(&file).map_err(|_| anyhow!("{target} is not in VMpire's storage"))?;
            Ok(v.info().map_err(err)?.allocation)
        })
    }

    /// Starts giving the space a disk's guest has freed back to the host.
    /// `done` is told how it ended.
    pub fn compact_disk(self: &Arc<Self>, helper: &Helper, uuid: &str, target: &str, done: impl FnOnce(&Result<String, String>) + Send + 'static) -> Result<String> {
        let before = self.ready(helper, uuid, target)?;
        let (hv, helper, vm, disk) = (self.clone(), helper.clone(), uuid.to_string(), target.to_string());
        let what = format!("compacting {target}");
        let doing = what.clone();
        let work = move |tell: &dyn Fn(&str, u64)| {
            tell(&doing, 50);
            helper.ask(&Request::Compact { vm: vm.clone(), disk: disk.clone() }, |_| {}).map_err(|e| e.context(format!("cannot compact {disk}")))?;
            let after = hv.space_taken(&vm, &disk).unwrap_or(before);
            Ok(match before.saturating_sub(after) {
                n if n < 1024 * 1024 => format!("Compacted {disk}: there was nothing to give back."),
                n => format!("Compacted {disk}: it takes {} now, {} less.", size_label(after), size_label(n)),
            })
        };
        self.in_background(uuid, &what, work, done)?;
        Ok(format!("Started {what}."))
    }

    fn space_taken(&self, uuid: &str, target: &str) -> Option<u64> {
        self.details(uuid).ok()?.disks.into_iter().find(|k| k.target == target)?.allocation
    }

    /// Makes a shut-off VM's disk larger and starts growing its last
    /// partition to fill it. Where that cannot be done, the disk has grown
    /// all the same, and the result says why the partition has not.
    pub fn grow_disk_and_partition(self: &Arc<Self>, helper: &Helper, uuid: &str, target: &str, gib: u64, done: impl FnOnce(&Result<String, String>) + Send + 'static) -> Result<String> {
        self.ready(helper, uuid, target)?;
        self.edit(uuid, Edit::GrowDisk { target: target.into(), gib })?;
        let (helper, vm, disk) = (helper.clone(), uuid.to_string(), target.to_string());
        let what = format!("growing the partition on {target}");
        let doing = what.clone();
        let work = move |tell: &dyn Fn(&str, u64)| {
            tell(&doing, 50);
            let grown = helper.ask(&Request::GrowPartition { vm: vm.clone(), disk: disk.clone() }, |_| {});
            // (as it was before a disk was grown without its partition; if this
            // fails, the guest just goes on not doing it)
            let _ = helper.ask(&Request::SelfGrow { vm, on: true }, |_| {});
            Ok(match grown {
                Ok(grown) => format!("{disk} is now {gib} GiB, and so grew {grown}."),
                Err(e) => format!("{disk} is now {gib} GiB, but nothing inside it was grown: {e:#}. Grow the partition and file system inside the VM to use it."),
            })
        };
        self.in_background(uuid, &what, work, done)?;
        Ok(format!("{target} is now {gib} GiB. Started {what}."))
    }

    /// Makes a shut-off VM's disk larger and nothing in it, now or later:
    /// many guests make the file system fill the disk at the next start
    /// (cloud-init, growroot), so that is switched off in the guest first.
    pub fn grow_disk_only(self: &Arc<Self>, helper: &Helper, uuid: &str, target: &str, gib: u64, done: impl FnOnce(&Result<String, String>) + Send + 'static) -> Result<String> {
        self.ready(helper, uuid, target)?;
        let least = self.details(uuid)?.disks.into_iter().find(|k| k.target == target).ok_or_else(|| anyhow!("no disk {target}"))?.grow_min();
        if gib < least {
            bail!("disks can only grow: {target} can be {least} GiB or more");
        }
        let cloud = self.uses_cloud_init(uuid)?;
        let (hv, helper, vm, disk) = (self.clone(), helper.clone(), uuid.to_string(), target.to_string());
        let what = format!("growing {target}");
        let doing = what.clone();
        let work = move |tell: &dyn Fn(&str, u64)| {
            tell(&doing, 50);
            let left = match helper.ask(&Request::SelfGrow { vm: vm.clone(), on: false }, |_| {}) {
                Ok(t) if t == "off" => "Its partitions and file systems stay as they are: the guest was told not to grow them when it starts.",
                Ok(_) => "Its partitions and file systems stay as they are.",
                // (better not at all than against what was asked)
                Err(e) if cloud => return Err(e.context(format!("{disk} was not grown, as the guest could not be told to leave its file system alone"))),
                Err(_) => "VMpire changed nothing inside it, but could not look whether the guest grows its file system by itself.",
            };
            hv.edit_now(&vm, Edit::GrowDisk { target: disk.clone(), gib })?;
            Ok(format!("{disk} is now {gib} GiB. {left}"))
        };
        self.in_background(uuid, &what, work, done)?;
        Ok(format!("Started {what}."))
    }
}
