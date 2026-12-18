//! Who may do what with a VM. Administrators manage every VM; users have
//! the role they are given on each VM, if any. Assignments are kept by
//! the VM's libvirt UUID.

use crate::accounts::{self, User};
use crate::db::now;
use anyhow::{Result, bail};
use rusqlite::{Connection, OptionalExtension, params};

/// A user's role on one VM.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    /// See it, open its console, start, stop, reboot, pause it.
    Use,
    /// All of that, plus change its hardware, delete it, choose its users.
    Manage,
}

impl Role {
    pub const ALL: [Role; 2] = [Role::Use, Role::Manage];

    pub fn manages(self) -> bool {
        self == Role::Manage
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Use => "use",
            Role::Manage => "manage",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Role::Use => "uses it",
            Role::Manage => "manages it",
        }
    }
    pub fn parse(s: &str) -> Option<Role> {
        match s {
            "use" => Some(Role::Use),
            "manage" => Some(Role::Manage),
            _ => None,
        }
    }
}

fn key(uuid: &str) -> String {
    uuid.trim().to_ascii_lowercase()
}

/// The user's role on the VM with this UUID, if they have one: the
/// strongest of their own and their groups' roles. In a pool whose VMs each
/// belong to one person, a role of Use on the pool counts for nothing.
pub fn role(db: &Connection, user: &User, uuid: &str) -> Option<Role> {
    if user.is_admin() {
        return Some(Role::Manage);
    }
    let k = key(uuid);
    let mut st = db
        .prepare_cached(
            "SELECT role FROM vm_access WHERE vm_uuid = ?1 AND user_id = ?2
             UNION ALL
             SELECT ga.role FROM vm_group_access ga JOIN group_members gm ON gm.group_id = ga.group_id
             WHERE ga.vm_uuid = ?1 AND gm.user_id = ?2
             UNION ALL
             SELECT pa.role FROM pool_access pa JOIN pool_vms pv ON pv.pool_id = pa.pool_id
             JOIN pools p ON p.id = pa.pool_id
             WHERE pv.vm_uuid = ?1 AND pa.user_id = ?2 AND (p.assigned = 0 OR pa.role = 'manage')
             UNION ALL
             SELECT pg.role FROM pool_group_access pg JOIN pool_vms pv ON pv.pool_id = pg.pool_id
             JOIN group_members gm ON gm.group_id = pg.group_id
             JOIN pools p ON p.id = pg.pool_id
             WHERE pv.vm_uuid = ?1 AND gm.user_id = ?2 AND (p.assigned = 0 OR pg.role = 'manage')
             UNION ALL
             SELECT 'use' FROM pool_vms pv JOIN pools p ON p.id = pv.pool_id
             WHERE pv.vm_uuid = ?1 AND pv.owner = ?2 AND p.assigned = 1",
        )
        .ok()?;
    let roles = st.query_map(params![k, user.id], |r| r.get::<_, String>(0)).ok()?;
    roles.filter_map(|r| r.ok().and_then(|r| Role::parse(&r))).max()
}

/// Who a role is given to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    User,
    Group,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::User => "user",
            Kind::Group => "group",
        }
    }
    pub fn parse(s: &str) -> Option<Kind> {
        match s {
            "user" => Some(Kind::User),
            "group" => Some(Kind::Group),
            _ => None,
        }
    }
}

/// An assignment as shown on a VM's page.
#[derive(Debug, Clone)]
pub struct Assignment {
    pub kind: Kind,
    pub name: String,
    pub role: Role,
}

impl Assignment {
    pub fn is_group(&self) -> bool {
        self.kind == Kind::Group
    }
    /// The form value naming it: user:NAME or group:NAME.
    pub fn target(&self) -> String {
        format!("{}:{}", self.kind.as_str(), self.name)
    }
}

/// Who is assigned to a VM, managers first (administrators see every VM
/// and are not listed).
pub fn for_vm(db: &Connection, uuid: &str) -> Result<Vec<Assignment>> {
    let k = key(uuid);
    let mut out = Vec::new();
    let mut st = db.prepare(
        "SELECT 'user', u.username, a.role FROM vm_access a JOIN users u ON u.id = a.user_id WHERE a.vm_uuid = ?1
         UNION ALL
         SELECT 'group', g.name, a.role FROM vm_group_access a JOIN groups g ON g.id = a.group_id WHERE a.vm_uuid = ?1",
    )?;
    let rows = st.query_map(params![k], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))?;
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

/// A user's own assignments: (VM UUID, role).
pub fn for_user(db: &Connection, user_id: i64) -> Result<Vec<(String, Role)>> {
    collect(
        db,
        "SELECT vm_uuid, role FROM vm_access WHERE user_id = ?1
         UNION ALL
         SELECT pv.vm_uuid, pa.role FROM pool_access pa JOIN pool_vms pv ON pv.pool_id = pa.pool_id
         JOIN pools p ON p.id = pa.pool_id WHERE pa.user_id = ?1 AND (p.assigned = 0 OR pa.role = 'manage')
         UNION ALL
         SELECT pv.vm_uuid, 'use' FROM pool_vms pv JOIN pools p ON p.id = pv.pool_id WHERE pv.owner = ?1 AND p.assigned = 1",
        user_id,
    )
}

/// A group's assignments: (VM UUID, role).
pub fn for_group(db: &Connection, group_id: i64) -> Result<Vec<(String, Role)>> {
    collect(
        db,
        "SELECT vm_uuid, role FROM vm_group_access WHERE group_id = ?1
         UNION ALL
         SELECT pv.vm_uuid, pg.role FROM pool_group_access pg JOIN pool_vms pv ON pv.pool_id = pg.pool_id
         JOIN pools p ON p.id = pg.pool_id WHERE pg.group_id = ?1 AND (p.assigned = 0 OR pg.role = 'manage')",
        group_id,
    )
}

fn collect(db: &Connection, sql: &str, id: i64) -> Result<Vec<(String, Role)>> {
    let mut st = db.prepare(sql)?;
    let rows = st.query_map(params![id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    // (a VM can come both directly and through a pool: the stronger role)
    let mut out: Vec<(String, Role)> = Vec::new();
    for r in rows {
        let (u, role) = r?;
        if let Some(role) = Role::parse(&role) {
            match out.iter_mut().find(|o| o.0 == u) {
                Some(o) => o.1 = o.1.max(role),
                None => out.push((u, role)),
            }
        }
    }
    Ok(out)
}

/// The role a user or group has been given on a VM directly.
fn given(db: &Connection, kind: Kind, id: i64, uuid: &str) -> Result<Option<Role>> {
    let sql = match kind {
        Kind::User => "SELECT role FROM vm_access WHERE vm_uuid = ?1 AND user_id = ?2",
        Kind::Group => "SELECT role FROM vm_group_access WHERE vm_uuid = ?1 AND group_id = ?2",
    };
    Ok(db.query_row(sql, params![key(uuid), id], |r| r.get::<_, String>(0)).optional()?.and_then(|r| Role::parse(&r)))
}

/// Finds a user (not an administrator) or a group by name: (id, name).
fn target(db: &Connection, kind: Kind, name: &str) -> Result<(i64, String)> {
    match kind {
        Kind::User => {
            let u = accounts::get_user(db, name)?;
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

/// `by` gives a user or group a role on a VM (replacing any role it had).
/// Administrators give either role; a VM's managers give only Use, and
/// cannot change a role of Manage.
pub fn grant(db: &Connection, by: &User, uuid: &str, kind: Kind, name: &str, role: Role) -> Result<()> {
    if !self::role(db, by, uuid).is_some_and(Role::manages) {
        bail!("only the VM's managers and administrators choose its users");
    }
    let (id, name) = target(db, kind, name)?;
    if !by.is_admin() {
        if role == Role::Manage {
            bail!("only administrators give the manager role");
        }
        if given(db, kind, id, uuid)? == Some(Role::Manage) {
            bail!("{name} manages this VM; only administrators change that");
        }
    }
    let sql = match kind {
        Kind::User => {
            "INSERT INTO vm_access (vm_uuid, user_id, role, granted_at) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (vm_uuid, user_id) DO UPDATE SET role = excluded.role, granted_at = excluded.granted_at"
        }
        Kind::Group => {
            "INSERT INTO vm_group_access (vm_uuid, group_id, role, granted_at) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (vm_uuid, group_id) DO UPDATE SET role = excluded.role, granted_at = excluded.granted_at"
        }
    };
    db.execute(sql, params![key(uuid), id, role.as_str(), now()])?;
    Ok(())
}

/// `by` takes a user's or group's role on a VM away (same rules as granting).
pub fn revoke(db: &Connection, by: &User, uuid: &str, kind: Kind, name: &str) -> Result<()> {
    if !self::role(db, by, uuid).is_some_and(Role::manages) {
        bail!("only the VM's managers and administrators choose its users");
    }
    let (id, name) = match kind {
        Kind::User => {
            let u = accounts::get_user(db, name)?;
            (u.id, u.username)
        }
        Kind::Group => target(db, kind, name)?,
    };
    if !by.is_admin() && given(db, kind, id, uuid)? == Some(Role::Manage) {
        bail!("{name} manages this VM; only administrators change that");
    }
    let sql = match kind {
        Kind::User => "DELETE FROM vm_access WHERE vm_uuid = ?1 AND user_id = ?2",
        Kind::Group => "DELETE FROM vm_group_access WHERE vm_uuid = ?1 AND group_id = ?2",
    };
    db.execute(sql, params![key(uuid), id])?;
    Ok(())
}

/// A user who creates a VM manages it (administrators need no assignment).
pub fn creator(db: &Connection, user: &User, uuid: &str) -> Result<()> {
    if user.is_admin() {
        return Ok(());
    }
    db.execute(
        "INSERT OR REPLACE INTO vm_access (vm_uuid, user_id, role, granted_at) VALUES (?1, ?2, 'manage', ?3)",
        params![key(uuid), user.id, now()],
    )?;
    Ok(())
}

/// A deleted VM's assignments go with it.
pub fn forget_vm(db: &Connection, uuid: &str) -> Result<()> {
    db.execute("DELETE FROM vm_access WHERE vm_uuid = ?1", params![key(uuid)])?;
    db.execute("DELETE FROM vm_group_access WHERE vm_uuid = ?1", params![key(uuid)])?;
    crate::pools::forget_vm(db, uuid)?;
    crate::desktop::forget_vm(db, uuid)?;
    crate::customize::keep_for_vm(db, uuid, None)?;
    crate::profiles::forget_vm(db, uuid)?;
    crate::distro::forget_vm(db, uuid)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::{Level, add_user, get_user};

    const VM: &str = "0F8A2C1E-1111-2222-3333-444455556666";

    #[test]
    fn roles() {
        let db = crate::db::open_memory().unwrap();
        add_user(&db, "root", "correct horse", Level::Admin, false).unwrap();
        add_user(&db, "mia", "correct horse", Level::User, true).unwrap();
        add_user(&db, "ned", "correct horse", Level::User, false).unwrap();
        add_user(&db, "ola", "correct horse", Level::User, false).unwrap();
        let (root, mia, ned) = (get_user(&db, "root").unwrap(), get_user(&db, "mia").unwrap(), get_user(&db, "ned").unwrap());
        assert_eq!(role(&db, &root, VM), Some(Role::Manage));
        assert_eq!(role(&db, &mia, VM), None);
        // mia creates the VM: she manages it (UUIDs compare case-blind)
        creator(&db, &mia, VM).unwrap();
        assert_eq!(role(&db, &mia, &VM.to_lowercase()), Some(Role::Manage));
        // a manager gives users Use, never Manage
        grant(&db, &mia, VM, Kind::User, "ned", Role::Use).unwrap();
        assert_eq!(role(&db, &ned, VM), Some(Role::Use));
        assert!(grant(&db, &mia, VM, Kind::User, "ola", Role::Manage).is_err());
        assert!(grant(&db, &mia, VM, Kind::User, "root", Role::Use).is_err(), "administrators need no assignment");
        // a user cannot assign anyone
        assert!(grant(&db, &ned, VM, Kind::User, "ola", Role::Use).is_err());
        assert!(revoke(&db, &ned, VM, Kind::User, "mia").is_err());
        // an administrator makes ned a manager; mia cannot take that back
        grant(&db, &root, VM, Kind::User, "ned", Role::Manage).unwrap();
        assert!(revoke(&db, &mia, VM, Kind::User, "ned").is_err());
        assert!(grant(&db, &mia, VM, Kind::User, "ned", Role::Use).is_err());
        revoke(&db, &root, VM, Kind::User, "ned").unwrap();
        assert_eq!(role(&db, &ned, VM), None);
        assert_eq!(for_vm(&db, VM).unwrap().len(), 1);
        assert_eq!(for_user(&db, mia.id).unwrap(), vec![(VM.to_lowercase(), Role::Manage)]);
        // removing an account or deleting the VM removes assignments
        crate::accounts::remove_user(&db, "mia").unwrap();
        assert!(for_vm(&db, VM).unwrap().is_empty());
        grant(&db, &root, VM, Kind::User, "ola", Role::Use).unwrap();
        forget_vm(&db, VM).unwrap();
        assert!(for_vm(&db, VM).unwrap().is_empty());
    }

    #[test]
    fn group_roles() {
        use crate::groups::{add_group, add_member, remove_group};
        let db = crate::db::open_memory().unwrap();
        add_user(&db, "root", "correct horse", Level::Admin, false).unwrap();
        add_user(&db, "mia", "correct horse", Level::User, true).unwrap();
        add_user(&db, "pat", "correct horse", Level::User, false).unwrap();
        let (root, mia, pat) = (get_user(&db, "root").unwrap(), get_user(&db, "mia").unwrap(), get_user(&db, "pat").unwrap());
        add_group(&db, "lab").unwrap();
        add_group(&db, "staff").unwrap();
        add_member(&db, "lab", "pat").unwrap();
        add_member(&db, "staff", "pat").unwrap();
        creator(&db, &mia, VM).unwrap();
        // a manager lets a group use the VM; its members use it
        grant(&db, &mia, VM, Kind::Group, "lab", Role::Use).unwrap();
        assert_eq!(role(&db, &pat, VM), Some(Role::Use));
        assert!(grant(&db, &mia, VM, Kind::Group, "staff", Role::Manage).is_err());
        // the strongest role wins
        grant(&db, &root, VM, Kind::Group, "staff", Role::Manage).unwrap();
        assert_eq!(role(&db, &pat, VM), Some(Role::Manage));
        assert!(revoke(&db, &mia, VM, Kind::Group, "staff").is_err(), "managers can't take Manage away");
        // pat manages through the group, so may let others use it
        assert!(grant(&db, &pat, VM, Kind::User, "mia", Role::Use).is_err(), "mia manages it already");
        grant(&db, &pat, VM, Kind::Group, "lab", Role::Use).unwrap();
        let list = for_vm(&db, VM).unwrap();
        assert_eq!(list.iter().map(|a| a.target()).collect::<Vec<_>>(), vec!["group:staff", "user:mia", "group:lab"]);
        remove_group(&db, "staff").unwrap();
        assert_eq!(role(&db, &pat, VM), Some(Role::Use));
        assert_eq!(for_group(&db, crate::groups::get_group(&db, "lab").unwrap().id).unwrap().len(), 1);
        forget_vm(&db, VM).unwrap();
        assert_eq!(role(&db, &pat, VM), None);
    }
}
