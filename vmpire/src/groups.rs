//! Groups of VMpire users. Administrators make them; a group can be given
//! a role on VMs (see access.rs), which its members then have.

use crate::accounts::{self, User};
use crate::db::now;
use anyhow::{Result, bail};
use rusqlite::{Connection, OptionalExtension, params};

#[derive(Debug, Clone)]
pub struct Group {
    pub id: i64,
    pub name: String,
    pub created_at: i64,
    /// Member user names, sorted.
    pub members: Vec<String>,
}

impl Group {
    pub fn created(&self) -> String {
        crate::db::date(self.created_at)
    }
    pub fn has(&self, username: &str) -> bool {
        self.members.iter().any(|m| m.eq_ignore_ascii_case(username))
    }
}

pub fn add_group(db: &Connection, name: &str) -> Result<()> {
    if !accounts::valid_username(name) {
        bail!("group names may use letters, digits and . _ - @ (up to 64)");
    }
    if db.execute("INSERT OR IGNORE INTO groups (name, created_at) VALUES (?1, ?2)", params![name, now()])? == 0 {
        bail!("there is already a group named {name}");
    }
    Ok(())
}

fn id_of(db: &Connection, name: &str) -> Result<(i64, String)> {
    match db
        .query_row("SELECT id, name FROM groups WHERE name = ?1", params![name], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?
    {
        Some(g) => Ok(g),
        None => bail!("no group named {name}"),
    }
}

pub fn get_group(db: &Connection, name: &str) -> Result<Group> {
    let (id, _) = id_of(db, name)?;
    list_groups(db)?.into_iter().find(|g| g.id == id).ok_or_else(|| anyhow::anyhow!("no group named {name}"))
}

/// Removes a group (its members' accounts stay; its VM roles go).
pub fn remove_group(db: &Connection, name: &str) -> Result<()> {
    let (id, _) = id_of(db, name)?;
    db.execute("DELETE FROM groups WHERE id = ?1", params![id])?;
    Ok(())
}

pub fn add_member(db: &Connection, group: &str, username: &str) -> Result<()> {
    let (gid, gname) = id_of(db, group)?;
    let u = accounts::get_user(db, username)?;
    if db.execute("INSERT OR IGNORE INTO group_members (group_id, user_id) VALUES (?1, ?2)", params![gid, u.id])? == 0 {
        bail!("{} is already in {gname}", u.username);
    }
    Ok(())
}

pub fn remove_member(db: &Connection, group: &str, username: &str) -> Result<()> {
    let (gid, gname) = id_of(db, group)?;
    let u = accounts::get_user(db, username)?;
    if db.execute("DELETE FROM group_members WHERE group_id = ?1 AND user_id = ?2", params![gid, u.id])? == 0 {
        bail!("{} is not in {gname}", u.username);
    }
    Ok(())
}

pub fn list_groups(db: &Connection) -> Result<Vec<Group>> {
    let mut st = db.prepare("SELECT id, name, created_at FROM groups ORDER BY name COLLATE NOCASE")?;
    let groups: Vec<(i64, String, i64)> =
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?;
    let mut m = db.prepare(
        "SELECT u.username FROM group_members gm JOIN users u ON u.id = gm.user_id
         WHERE gm.group_id = ?1 ORDER BY u.username COLLATE NOCASE",
    )?;
    let mut out = Vec::new();
    for (id, name, created_at) in groups {
        let members = m.query_map(params![id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        out.push(Group { id, name, created_at, members });
    }
    Ok(out)
}

/// The groups a user is in (names, sorted).
pub fn of_user(db: &Connection, user: &User) -> Result<Vec<String>> {
    let mut st = db.prepare(
        "SELECT g.name FROM group_members gm JOIN groups g ON g.id = gm.group_id
         WHERE gm.user_id = ?1 ORDER BY g.name COLLATE NOCASE",
    )?;
    let names = st.query_map(params![user.id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    Ok(names)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::{Level, add_user, get_user, remove_user};

    #[test]
    fn groups_and_members() {
        let db = crate::db::open_memory().unwrap();
        add_user(&db, "root", "correct horse", Level::Admin, false).unwrap();
        add_user(&db, "pat", "correct horse", Level::User, false).unwrap();
        add_group(&db, "lab").unwrap();
        assert!(add_group(&db, "LAB").is_err());
        assert!(add_group(&db, "bad name").is_err());
        add_member(&db, "lab", "pat").unwrap();
        assert!(add_member(&db, "lab", "pat").is_err());
        assert!(add_member(&db, "lab", "nobody").is_err());
        assert!(get_group(&db, "lab").unwrap().has("PAT"));
        assert_eq!(of_user(&db, &get_user(&db, "pat").unwrap()).unwrap(), vec!["lab".to_string()]);
        remove_member(&db, "lab", "pat").unwrap();
        assert!(get_group(&db, "lab").unwrap().members.is_empty());
        add_member(&db, "lab", "pat").unwrap();
        remove_user(&db, "pat").unwrap();
        assert!(get_group(&db, "lab").unwrap().members.is_empty(), "removing an account leaves its groups");
        remove_group(&db, "lab").unwrap();
        assert!(list_groups(&db).unwrap().is_empty());
    }
}
