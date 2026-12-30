// SPDX-License-Identifier: GPL-3.0-or-later
//! Users' profiles (full name, email, about, picture) and notes, and VMs'
//! notes. Notes are one text that two sides keep: a user and the
//! administrators, or a VM's managers. Each save names the version it
//! changed, and one made over a newer version is refused, so that nobody's
//! words are overwritten unseen.

use anyhow::{Result, bail};
use rusqlite::{Connection, OptionalExtension, params};

pub const MAX_NAME: usize = 100;
pub const MAX_EMAIL: usize = 254;
pub const MAX_ABOUT: usize = 4000;
pub const MAX_NOTES: usize = 20000;
pub const MAX_PICTURE: usize = 2 << 20;

#[derive(Clone, Debug, Default)]
pub struct Profile {
    pub full_name: String,
    pub email: String,
    pub about: String,
    /// When the picture was set (0: none), which also tells browsers when
    /// their copy is old.
    pub picture_at: i64,
    pub notes: Notes,
}

impl Profile {
    pub fn has_picture(&self) -> bool {
        self.picture_at > 0
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Notes {
    pub text: String,
    /// Who saved them last, and when (0: never).
    pub by: String,
    pub at: i64,
    /// Counts the saves.
    pub rev: i64,
}

impl Notes {
    pub fn when(&self) -> String {
        crate::log::local(self.at, c"%B %e, %Y, %H:%M")
    }
}

pub fn get(db: &Connection, user_id: i64) -> Result<Profile> {
    Ok(db
        .query_row(
            "SELECT full_name, email, about, picture_at, notes, notes_by, notes_at, notes_rev FROM profiles WHERE user_id = ?1",
            params![user_id],
            |r| {
                Ok(Profile {
                    full_name: r.get(0)?,
                    email: r.get(1)?,
                    about: r.get(2)?,
                    picture_at: r.get(3)?,
                    notes: Notes { text: r.get(4)?, by: r.get(5)?, at: r.get(6)?, rev: r.get(7)? },
                })
            },
        )
        .optional()?
        .unwrap_or_default())
}

fn ensure(db: &Connection, user_id: i64) -> Result<()> {
    db.execute("INSERT OR IGNORE INTO profiles (user_id) VALUES (?1)", params![user_id])?;
    Ok(())
}

/// Text from a form: line ends made Unix ones, and checked for length and
/// control characters (tabs and new lines allowed).
pub fn clean(s: &str, max: usize, what: &str, lines: bool) -> Result<String> {
    let s = s.replace("\r\n", "\n").replace('\r', "\n");
    let s = if lines { s.trim_end().to_string() } else { s.trim().to_string() };
    if s.chars().count() > max {
        bail!("the {what} can be at most {max} characters long");
    }
    if s.chars().any(|c| c.is_control() && !(lines && (c == '\n' || c == '\t'))) {
        bail!("the {what} has characters that cannot be kept");
    }
    Ok(s)
}

/// Returns the full name and email address, tidied.
pub fn check_details(full_name: &str, email: &str) -> Result<(String, String)> {
    let full_name = clean(full_name, MAX_NAME, "full name", false)?;
    let email = clean(email, MAX_EMAIL, "email address", false)?;
    if !email.is_empty() && (!email.contains('@') || email.starts_with('@') || email.ends_with('@') || email.contains(char::is_whitespace)) {
        bail!("that does not look like an email address");
    }
    Ok((full_name, email))
}

pub fn set_details(db: &Connection, user_id: i64, full_name: &str, email: &str, about: &str) -> Result<()> {
    let (full_name, email) = check_details(full_name, email)?;
    let about = clean(about, MAX_ABOUT, "description", true)?;
    ensure(db, user_id)?;
    db.execute(
        "UPDATE profiles SET full_name = ?2, email = ?3, about = ?4 WHERE user_id = ?1",
        params![user_id, full_name, email, about],
    )?;
    Ok(())
}

/// The content type of a picture, by its first bytes: PNG, JPEG or WebP
/// only (no SVG, which can carry scripts).
pub fn picture_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if bytes.len() > 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

pub fn set_picture(db: &Connection, user_id: i64, bytes: &[u8], now: i64) -> Result<()> {
    if bytes.len() > MAX_PICTURE {
        bail!("the picture can be at most 2 MiB");
    }
    let Some(kind) = picture_type(bytes) else {
        bail!("the picture must be a PNG, JPEG or WebP image");
    };
    ensure(db, user_id)?;
    db.execute(
        "UPDATE profiles SET picture = ?2, picture_type = ?3, picture_at = ?4 WHERE user_id = ?1",
        params![user_id, bytes, kind, now],
    )?;
    Ok(())
}

pub fn remove_picture(db: &Connection, user_id: i64) -> Result<()> {
    db.execute("UPDATE profiles SET picture = NULL, picture_type = NULL, picture_at = 0 WHERE user_id = ?1", params![user_id])?;
    Ok(())
}

/// The picture and its content type.
pub fn picture(db: &Connection, user_id: i64) -> Result<Option<(Vec<u8>, String)>> {
    Ok(db
        .query_row(
            "SELECT picture, picture_type FROM profiles WHERE user_id = ?1 AND picture IS NOT NULL",
            params![user_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?)
}

/// When each user's picture was set, for those with one.
pub fn pictures(db: &Connection) -> Result<std::collections::HashMap<i64, i64>> {
    let mut q = db.prepare("SELECT user_id, picture_at FROM profiles WHERE picture_at > 0")?;
    let r = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
    Ok(r)
}

/// The full names of the users who have one, by user name.
pub fn full_names(db: &Connection) -> Result<std::collections::HashMap<String, String>> {
    let mut q = db.prepare("SELECT u.username, p.full_name FROM profiles p JOIN users u ON u.id = p.user_id WHERE p.full_name <> ''")?;
    let r = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
    Ok(r)
}

/// Saving notes over a version that is no longer the newest.
#[derive(Debug)]
pub struct Changed(pub Notes);

impl std::fmt::Display for Changed {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{} changed the notes meanwhile ({}): theirs are shown", self.0.by, self.0.when())
    }
}

impl std::error::Error for Changed {}

/// Where notes are kept: a user's profile or a VM.
pub enum Of<'a> {
    User(i64),
    Vm(&'a str),
}

fn vm_key(uuid: &str) -> String {
    uuid.trim().to_ascii_lowercase()
}

pub fn notes(db: &Connection, of: &Of) -> Result<Notes> {
    let row = |r: &rusqlite::Row| Ok(Notes { text: r.get(0)?, by: r.get(1)?, at: r.get(2)?, rev: r.get(3)? });
    let n = match of {
        Of::User(id) => db.query_row("SELECT notes, notes_by, notes_at, notes_rev FROM profiles WHERE user_id = ?1", params![id], row),
        Of::Vm(u) => db.query_row("SELECT notes, notes_by, notes_at, notes_rev FROM vm_notes WHERE vm_uuid = ?1", params![vm_key(u)], row),
    };
    Ok(n.optional()?.unwrap_or_default())
}

/// Saves notes changed from version `rev`; a Changed error if they have
/// been saved since.
pub fn save_notes(db: &mut Connection, of: &Of, text: &str, rev: i64, by: &str, now: i64) -> Result<Notes> {
    let text = clean(text, MAX_NOTES, "notes", true)?;
    let tx = db.transaction()?;
    let current = notes(&tx, of)?;
    if current.rev != rev {
        return Err(Changed(current).into());
    }
    let new = Notes { text, by: by.to_string(), at: now, rev: rev + 1 };
    match of {
        Of::User(id) => {
            ensure(&tx, *id)?;
            tx.execute(
                "UPDATE profiles SET notes = ?2, notes_by = ?3, notes_at = ?4, notes_rev = ?5 WHERE user_id = ?1",
                params![id, new.text, new.by, new.at, new.rev],
            )?;
        }
        Of::Vm(u) => {
            tx.execute(
                "INSERT INTO vm_notes (vm_uuid, notes, notes_by, notes_at, notes_rev) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(vm_uuid) DO UPDATE SET notes = ?2, notes_by = ?3, notes_at = ?4, notes_rev = ?5",
                params![vm_key(u), new.text, new.by, new.at, new.rev],
            )?;
        }
    }
    tx.commit()?;
    Ok(new)
}

/// A deleted VM's notes go with it.
pub fn forget_vm(db: &Connection, uuid: &str) -> Result<()> {
    db.execute("DELETE FROM vm_notes WHERE vm_uuid = ?1", params![vm_key(uuid)])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_and_picture() {
        let db = crate::db::open_memory().unwrap();
        crate::accounts::add_user(&db, "ann", "a long passphrase", crate::accounts::Level::User, false).unwrap();
        let id = crate::accounts::get_user(&db, "ann").unwrap().id;
        assert!(!get(&db, id).unwrap().has_picture());
        set_details(&db, id, " Ann Example ", "ann@example.org", "Teaches\r\nphysics.\n\n").unwrap();
        let p = get(&db, id).unwrap();
        assert_eq!((p.full_name.as_str(), p.about.as_str()), ("Ann Example", "Teaches\nphysics."));
        assert!(set_details(&db, id, "", "not an address", "").is_err());
        assert!(set_details(&db, id, "bell\x07", "", "").is_err());
        assert!(set_picture(&db, id, b"<svg onload=alert(1)>", 5).is_err());
        set_picture(&db, id, b"\x89PNG\r\n\x1a\nrest", 5).unwrap();
        assert_eq!(picture(&db, id).unwrap().unwrap().1, "image/png");
        assert_eq!(pictures(&db).unwrap().get(&id), Some(&5));
        remove_picture(&db, id).unwrap();
        assert!(picture(&db, id).unwrap().is_none());
        crate::accounts::remove_user(&db, "ann").unwrap();
        assert_eq!(db.query_row("SELECT count(*) FROM profiles", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
    }

    #[test]
    fn notes_not_overwritten() {
        let mut db = crate::db::open_memory().unwrap();
        crate::accounts::add_user(&db, "ann", "a long passphrase", crate::accounts::Level::User, false).unwrap();
        let id = crate::accounts::get_user(&db, "ann").unwrap().id;
        for of in [Of::User(id), Of::Vm("ABC-1")] {
            assert_eq!(notes(&db, &of).unwrap().rev, 0);
            let a = save_notes(&mut db, &of, "first", 0, "alice", 10).unwrap();
            assert_eq!(a.rev, 1);
            // ann saves from the same version later: refused, with alice's
            let e = save_notes(&mut db, &of, "second", 0, "ann", 11).unwrap_err();
            let Changed(theirs) = e.downcast::<Changed>().unwrap();
            assert_eq!((theirs.text.as_str(), theirs.by.as_str()), ("first", "alice"));
            save_notes(&mut db, &of, "first\nand second", 1, "ann", 12).unwrap();
            assert_eq!(notes(&db, &of).unwrap().text, "first\nand second");
        }
        forget_vm(&db, "abc-1").unwrap();
        assert_eq!(notes(&db, &Of::Vm("abc-1")).unwrap(), Notes::default());
    }
}
