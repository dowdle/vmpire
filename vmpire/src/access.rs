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

/// The user's role on the VM with this UUID, if they have one.
pub fn role(db: &Connection, user: &User, uuid: &str) -> Option<Role> {
    if user.is_admin() {
        return Some(Role::Manage);
    }
    db.query_row(
        "SELECT role FROM vm_access WHERE vm_uuid = ?1 AND user_id = ?2",
        params![key(uuid), user.id],
        |r| r.get::<_, String>(0),
    )
    .optional()
    .ok()
    .flatten()
    .and_then(|r| Role::parse(&r))
}

/// An assignment as shown on a VM's page.
#[derive(Debug, Clone)]
pub struct Assignment {
    pub user: User,
    pub role: Role,
}

/// Who is assigned to a VM (administrators see every VM and are not listed).
pub fn for_vm(db: &Connection, uuid: &str) -> Result<Vec<Assignment>> {
    let mut st = db.prepare("SELECT user_id, role FROM vm_access WHERE vm_uuid = ?1")?;
    let rows: Vec<(i64, String)> =
        st.query_map(params![key(uuid)], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
    let users = accounts::list_users(db)?;
    let mut out: Vec<Assignment> = rows
        .into_iter()
        .filter_map(|(id, role)| {
            let user = users.iter().find(|u| u.id == id)?.clone();
            Some(Assignment { user, role: Role::parse(&role)? })
        })
        .collect();
    out.sort_by(|a, b| b.role.cmp(&a.role).then_with(|| a.user.username.to_lowercase().cmp(&b.user.username.to_lowercase())));
    Ok(out)
}

/// Every assignment of a user: (VM UUID, role).
pub fn for_user(db: &Connection, user_id: i64) -> Result<Vec<(String, Role)>> {
    let mut st = db.prepare("SELECT vm_uuid, role FROM vm_access WHERE user_id = ?1")?;
    let rows = st.query_map(params![user_id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    let mut out = Vec::new();
    for r in rows {
        let (u, role) = r?;
        if let Some(role) = Role::parse(&role) {
            out.push((u, role));
        }
    }
    Ok(out)
}

/// `by` gives `username` a role on a VM (replacing any role they had).
/// Administrators give either role; a VM's managers give only Use, and
/// cannot change another manager's role.
pub fn grant(db: &Connection, by: &User, uuid: &str, username: &str, role: Role) -> Result<()> {
    let by_role = self::role(db, by, uuid);
    if !by_role.is_some_and(Role::manages) {
        bail!("only the VM's managers and administrators choose its users");
    }
    let target = accounts::get_user(db, username)?;
    if target.is_admin() {
        bail!("{} is an administrator and has every VM already", target.username);
    }
    if !by.is_admin() {
        if role == Role::Manage {
            bail!("only administrators make other users managers");
        }
        if self::role(db, &target, uuid) == Some(Role::Manage) {
            bail!("{} manages this VM; only administrators change that", target.username);
        }
    }
    db.execute(
        "INSERT INTO vm_access (vm_uuid, user_id, role, granted_at) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (vm_uuid, user_id) DO UPDATE SET role = excluded.role, granted_at = excluded.granted_at",
        params![key(uuid), target.id, role.as_str(), now()],
    )?;
    Ok(())
}

/// `by` takes `username`'s role on a VM away (same rules as granting).
pub fn revoke(db: &Connection, by: &User, uuid: &str, username: &str) -> Result<()> {
    if !role(db, by, uuid).is_some_and(Role::manages) {
        bail!("only the VM's managers and administrators choose its users");
    }
    let target = accounts::get_user(db, username)?;
    if !by.is_admin() && role(db, &target, uuid) == Some(Role::Manage) {
        bail!("{} manages this VM; only administrators change that", target.username);
    }
    db.execute("DELETE FROM vm_access WHERE vm_uuid = ?1 AND user_id = ?2", params![key(uuid), target.id])?;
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
        grant(&db, &mia, VM, "ned", Role::Use).unwrap();
        assert_eq!(role(&db, &ned, VM), Some(Role::Use));
        assert!(grant(&db, &mia, VM, "ola", Role::Manage).is_err());
        assert!(grant(&db, &mia, VM, "root", Role::Use).is_err(), "administrators need no assignment");
        // a user cannot assign anyone
        assert!(grant(&db, &ned, VM, "ola", Role::Use).is_err());
        assert!(revoke(&db, &ned, VM, "mia").is_err());
        // an administrator makes ned a manager; mia cannot take that back
        grant(&db, &root, VM, "ned", Role::Manage).unwrap();
        assert!(revoke(&db, &mia, VM, "ned").is_err());
        assert!(grant(&db, &mia, VM, "ned", Role::Use).is_err());
        revoke(&db, &root, VM, "ned").unwrap();
        assert_eq!(role(&db, &ned, VM), None);
        assert_eq!(for_vm(&db, VM).unwrap().len(), 1);
        assert_eq!(for_user(&db, mia.id).unwrap(), vec![(VM.to_lowercase(), Role::Manage)]);
        // removing an account or deleting the VM removes assignments
        crate::accounts::remove_user(&db, "mia").unwrap();
        assert!(for_vm(&db, VM).unwrap().is_empty());
        grant(&db, &root, VM, "ola", Role::Use).unwrap();
        forget_vm(&db, VM).unwrap();
        assert!(for_vm(&db, VM).unwrap().is_empty());
    }
}
