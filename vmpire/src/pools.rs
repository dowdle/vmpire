//! Pools: numbered VMs (NAME-01, NAME-02, ...) made from one template and
//! assigned together. A role on a pool is that role on each of its VMs.

use crate::access::{Assignment, Kind, Role};
use crate::db::now;
use crate::spec::valid_vm_name;
use anyhow::{Result, anyhow, bail};
use rusqlite::{Connection, OptionalExtension, params};

#[derive(Debug, Clone)]
pub struct Pool {
    pub id: i64,
    pub name: String,
    pub template: String,
    pub created_at: i64,
    /// Its VMs are numbered from here.
    pub first_number: u32,
    /// The fixed address of the VM with that number; the others' follow.
    pub first_address: Option<std::net::Ipv4Addr>,
    /// (number, VM UUID), by number.
    pub vms: Vec<(u32, String)>,
}

impl Pool {
    pub fn created(&self) -> String {
        crate::db::date(self.created_at)
    }
    /// The name of the pool's VM with this number.
    pub fn vm_name(&self, n: u32) -> String {
        vm_name(&self.name, n)
    }
    pub fn first_vm(&self) -> String {
        self.vm_name(self.first_number)
    }
    /// The lowest numbers not in use, `count` of them.
    pub fn free_numbers(&self, count: usize) -> Vec<u32> {
        (self.first_number..).filter(|n| !self.vms.iter().any(|v| v.0 == *n)).take(count).collect()
    }
    /// The fixed address of the VM with this number, if the pool has them.
    pub fn address(&self, n: u32) -> Result<Option<std::net::Ipv4Addr>> {
        self.first_address.map(|a| crate::addresses::plus(a, n.saturating_sub(self.first_number))).transpose()
    }
}

pub fn vm_name(pool: &str, n: u32) -> String {
    format!("{pool}-{n:02}")
}

/// The most VMs one pool holds.
pub const MAX_VMS: u32 = 200;

pub fn check_name(name: &str) -> Result<()> {
    if !valid_vm_name(name) || name.len() > 60 {
        bail!("pool names may use letters, digits and . _ - (up to 60, not starting with . or -)");
    }
    Ok(())
}

fn load(db: &Connection, where_: &str, arg: &dyn rusqlite::ToSql) -> Result<Vec<Pool>> {
    let mut st = db.prepare(&format!(
        "SELECT p.id, p.name, t.name, p.created_at, p.first_number, p.first_address FROM pools p JOIN templates t ON t.id = p.template_id {where_} ORDER BY p.name COLLATE NOCASE"
    ))?;
    let mut pools: Vec<Pool> = st
        .query_map([arg], |r| Ok(Pool { id: r.get(0)?, name: r.get(1)?, template: r.get(2)?, created_at: r.get(3)?, first_number: r.get(4)?, first_address: r.get::<_, Option<String>>(5)?.and_then(|a| a.parse().ok()), vms: vec![] }))?
        .collect::<rusqlite::Result<_>>()?;
    let mut st = db.prepare("SELECT number, vm_uuid FROM pool_vms WHERE pool_id = ?1 ORDER BY number")?;
    for p in &mut pools {
        p.vms = st.query_map(params![p.id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
    }
    Ok(pools)
}

pub fn list(db: &Connection) -> Result<Vec<Pool>> {
    load(db, "WHERE ?1 = 1", &1)
}

pub fn get(db: &Connection, name: &str) -> Result<Pool> {
    load(db, "WHERE p.name = ?1", &name)?.pop().ok_or_else(|| anyhow!("no pool named {name}"))
}

pub fn create(db: &Connection, name: &str, template_id: i64, by: i64) -> Result<()> {
    check_name(name)?;
    if db.query_row("SELECT 1 FROM pools WHERE name = ?1", params![name], |_| Ok(())).optional()?.is_some() {
        bail!("there is already a pool named {name}");
    }
    db.execute(
        "INSERT INTO pools (name, template_id, created_by, created_at) VALUES (?1, ?2, ?3, ?4)",
        params![name, template_id, by, now()],
    )?;
    Ok(())
}

/// The highest number a pool may start at.
pub const MAX_FIRST: u32 = 9000;

pub fn set_first_number(db: &Connection, name: &str, n: u32) -> Result<()> {
    if n > MAX_FIRST {
        bail!("pools are numbered from 0 to {MAX_FIRST} on");
    }
    db.execute("UPDATE pools SET first_number = ?2 WHERE name = ?1", params![name, n])?;
    Ok(())
}

pub fn set_first_address(db: &Connection, name: &str, a: Option<std::net::Ipv4Addr>) -> Result<()> {
    db.execute("UPDATE pools SET first_address = ?2 WHERE name = ?1", params![name, a.map(|a| a.to_string())])?;
    Ok(())
}

pub fn remove(db: &Connection, id: i64) -> Result<()> {
    db.execute("DELETE FROM pools WHERE id = ?1", params![id])?;
    Ok(())
}

pub fn add_vm(db: &Connection, pool_id: i64, number: u32, uuid: &str) -> Result<()> {
    db.execute(
        "INSERT INTO pool_vms (pool_id, number, vm_uuid) VALUES (?1, ?2, ?3)",
        params![pool_id, number, uuid.to_ascii_lowercase()],
    )?;
    Ok(())
}

/// Takes a VM out of its pool (called when the VM is deleted).
pub fn forget_vm(db: &Connection, uuid: &str) -> Result<()> {
    db.execute("DELETE FROM pool_vms WHERE vm_uuid = ?1", params![uuid.trim().to_ascii_lowercase()])?;
    Ok(())
}

/// The pool a VM belongs to, and its number there.
pub fn of_vm(db: &Connection, uuid: &str) -> Result<Option<(String, u32)>> {
    Ok(db
        .query_row(
            "SELECT p.name, v.number FROM pool_vms v JOIN pools p ON p.id = v.pool_id WHERE v.vm_uuid = ?1",
            params![uuid.trim().to_ascii_lowercase()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?)
}

/// How a pool's VMs use the host's memory: (gives freed memory back, never
/// shares it), None where they are as the template has it.
pub fn memory(db: &Connection, pool_id: i64) -> Result<(Option<bool>, Option<bool>)> {
    Ok(db.query_row("SELECT give_back, never_share FROM pools WHERE id = ?1", params![pool_id], |r| Ok((r.get(0)?, r.get(1)?)))?)
}

pub fn set_memory(db: &Connection, pool_id: i64, give_back: bool, never_share: bool) -> Result<()> {
    db.execute("UPDATE pools SET give_back = ?2, never_share = ?3 WHERE id = ?1", params![pool_id, give_back, never_share])?;
    Ok(())
}

/// Whether the pool's VMs have their CD drives taken out.
pub fn no_cd(db: &Connection, pool_id: i64) -> Result<bool> {
    Ok(db.query_row("SELECT no_cd FROM pools WHERE id = ?1", params![pool_id], |r| r.get(0))?)
}

pub fn set_no_cd(db: &Connection, pool_id: i64, on: bool) -> Result<()> {
    db.execute("UPDATE pools SET no_cd = ?2 WHERE id = ?1", params![pool_id, on])?;
    Ok(())
}

/// Pools made from a template.
pub fn using_template(db: &Connection, template_id: i64) -> Result<Vec<String>> {
    let mut st = db.prepare("SELECT name FROM pools WHERE template_id = ?1 ORDER BY name")?;
    let out = st.query_map(params![template_id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    Ok(out)
}

pub fn access(db: &Connection, pool_id: i64) -> Result<Vec<Assignment>> {
    let mut st = db.prepare(
        "SELECT 'user', u.username, a.role FROM pool_access a JOIN users u ON u.id = a.user_id WHERE a.pool_id = ?1
         UNION ALL
         SELECT 'group', g.name, a.role FROM pool_group_access a JOIN groups g ON g.id = a.group_id WHERE a.pool_id = ?1",
    )?;
    let rows = st.query_map(params![pool_id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))?;
    let mut out = Vec::new();
    for r in rows {
        let (kind, name, role) = r?;
        if let (Some(kind), Some(role)) = (Kind::parse(&kind), Role::parse(&role)) {
            out.push(Assignment { kind, name, role });
        }
    }
    out.sort_by(|a, b| {
        b.role
            .cmp(&a.role)
            .then_with(|| (a.kind == Kind::User).cmp(&(b.kind == Kind::User)))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(out)
}

fn target(db: &Connection, kind: Kind, name: &str) -> Result<(i64, String)> {
    match kind {
        Kind::User => {
            let u = crate::accounts::get_user(db, name)?;
            if u.is_admin() {
                bail!("{} is an administrator and has every VM already", u.username);
            }
            Ok((u.id, u.username))
        }
        Kind::Group => {
            let g = crate::groups::get_group(db, name)?;
            Ok((g.id, g.name))
        }
    }
}

/// Gives a user or group a role on every VM of the pool (administrators only:
/// the caller checks).
pub fn grant(db: &Connection, pool_id: i64, kind: Kind, name: &str, role: Role) -> Result<String> {
    let (id, name) = target(db, kind, name)?;
    let sql = match kind {
        Kind::User => "INSERT INTO pool_access (pool_id, user_id, role) VALUES (?1, ?2, ?3)
                       ON CONFLICT (pool_id, user_id) DO UPDATE SET role = excluded.role",
        Kind::Group => "INSERT INTO pool_group_access (pool_id, group_id, role) VALUES (?1, ?2, ?3)
                        ON CONFLICT (pool_id, group_id) DO UPDATE SET role = excluded.role",
    };
    db.execute(sql, params![pool_id, id, role.as_str()])?;
    Ok(name)
}

pub fn revoke(db: &Connection, pool_id: i64, kind: Kind, name: &str) -> Result<String> {
    let (id, name) = target(db, kind, name)?;
    let sql = match kind {
        Kind::User => "DELETE FROM pool_access WHERE pool_id = ?1 AND user_id = ?2",
        Kind::Group => "DELETE FROM pool_group_access WHERE pool_id = ?1 AND group_id = ?2",
    };
    if db.execute(sql, params![pool_id, id])? == 0 {
        bail!("{name} has no role on this pool");
    }
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_settings() {
        let db = crate::db::open_memory().unwrap();
        db.execute_batch("INSERT INTO users (id, username, password_hash, level, created_at) VALUES (1, 'a', 'x', 'admin', 0);
            INSERT INTO templates (id, name, os, domain_xml, disks, source_vm, created_by, created_at) VALUES (1, 't', 'linux', '<domain/>', '', 'v', 1, 0);").unwrap();
        create(&db, "lab", 1, 1).unwrap();
        let id = get(&db, "lab").unwrap().id;
        assert_eq!(memory(&db, id).unwrap(), (None, None));
        set_memory(&db, id, true, false).unwrap();
        assert_eq!(memory(&db, id).unwrap(), (Some(true), Some(false)));
        assert!(!no_cd(&db, id).unwrap());
        set_no_cd(&db, id, true).unwrap();
        assert!(no_cd(&db, id).unwrap());
    }

    #[test]
    fn numbers_and_addresses() {
        let db = crate::db::open_memory().unwrap();
        db.execute_batch("INSERT INTO users (id, username, password_hash, level, created_at) VALUES (1, 'a', 'x', 'admin', 0);
            INSERT INTO templates (id, name, os, domain_xml, disks, source_vm, created_by, created_at) VALUES (1, 't', 'linux', '<domain/>', '', 'v', 1, 0);").unwrap();
        create(&db, "kvm", 1, 1).unwrap();
        let p = get(&db, "kvm").unwrap();
        assert_eq!((p.free_numbers(2), p.address(1).unwrap()), (vec![1, 2], None));
        set_first_number(&db, "kvm", 101).unwrap();
        set_first_address(&db, "kvm", Some("192.168.122.101".parse().unwrap())).unwrap();
        add_vm(&db, p.id, 102, "a").unwrap();
        let p = get(&db, "kvm").unwrap();
        assert_eq!(p.free_numbers(3), vec![101, 103, 104]);
        assert_eq!(p.vm_name(101), "kvm-101");
        assert_eq!(p.address(162).unwrap().unwrap().to_string(), "192.168.122.162");
        assert!(set_first_number(&db, "kvm", MAX_FIRST + 1).is_err());
    }
    use crate::accounts::{Level, add_user, get_user};

    #[test]
    fn pool_roles() {
        let db = crate::db::open_memory().unwrap();
        add_user(&db, "erin", "long password 1", Level::User, false).unwrap();
        add_user(&db, "fred", "long password 2", Level::User, false).unwrap();
        crate::groups::add_group(&db, "class").unwrap();
        crate::groups::add_member(&db, "class", "fred").unwrap();
        db.execute(
            "INSERT INTO templates (name, os, domain_xml, disks, source_vm, created_at) VALUES ('base', 'linux', '<domain/>', '/t/a', 'x', 0)",
            [],
        )
        .unwrap();
        create(&db, "lab", 1, 1).unwrap();
        assert!(create(&db, "LAB", 1, 1).is_err(), "names are unique, any case");
        assert!(check_name("-x").is_err());
        let p = get(&db, "lab").unwrap();
        add_vm(&db, p.id, 1, "AAAA").unwrap();
        add_vm(&db, p.id, 3, "bbbb").unwrap();
        let p = get(&db, "lab").unwrap();
        assert_eq!(p.free_numbers(3), vec![2, 4, 5]);
        assert_eq!(p.vm_name(2), "lab-02");
        assert_eq!(of_vm(&db, "aaaa").unwrap(), Some(("lab".into(), 1)));
        let (erin, fred) = (get_user(&db, "erin").unwrap(), get_user(&db, "fred").unwrap());
        assert_eq!(crate::access::role(&db, &erin, "aaaa"), None);
        grant(&db, p.id, Kind::User, "erin", Role::Use).unwrap();
        grant(&db, p.id, Kind::Group, "class", Role::Manage).unwrap();
        assert_eq!(crate::access::role(&db, &erin, "bbbb"), Some(Role::Use));
        assert_eq!(crate::access::role(&db, &fred, "aaaa"), Some(Role::Manage));
        assert_eq!(crate::access::for_user(&db, erin.id).unwrap().len(), 2);
        assert_eq!(access(&db, p.id).unwrap().len(), 2);
        forget_vm(&db, "bbbb").unwrap();
        assert_eq!(crate::access::role(&db, &erin, "bbbb"), None, "a VM out of the pool loses the pool's roles");
        revoke(&db, p.id, Kind::User, "erin").unwrap();
        assert_eq!(crate::access::role(&db, &erin, "aaaa"), None);
        assert_eq!(using_template(&db, 1).unwrap(), vec!["lab".to_string()]);
        remove(&db, p.id).unwrap();
        assert_eq!(crate::access::role(&db, &fred, "aaaa"), None);
        assert!(of_vm(&db, "aaaa").unwrap().is_none());
    }
}
