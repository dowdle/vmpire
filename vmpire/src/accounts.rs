//! VMpire accounts and login sessions. Accounts belong to VMpire only:
//! they have nothing to do with the host's operating-system accounts.

use crate::db::now;
use anyhow::{Result, bail};
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use rand::RngCore;
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};

/// Access levels. Stage 1 has administrators only; stage 2 adds the rest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Admin,
}

impl Level {
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Admin => "admin",
        }
    }
    pub fn parse(s: &str) -> Option<Level> {
        match s {
            "admin" => Some(Level::Admin),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct User {
    pub id: i64,
    pub username: String,
    pub level: Level,
}

/// A logged-in session: the user and the token forms must send back.
#[derive(Debug, Clone)]
pub struct Session {
    pub user: User,
    pub csrf: String,
}

/// Sessions end after this long without use.
pub const IDLE_LIMIT: i64 = 12 * 3600;

pub fn valid_username(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.chars().all(|c| c.is_ascii_alphanumeric() || "._-@".contains(c))
}

pub fn hash_password(password: &str) -> Result<String> {
    let salt = SaltString::generate(&mut rand::rngs::OsRng);
    match Argon2::default().hash_password(password.as_bytes(), &salt) {
        Ok(h) => Ok(h.to_string()),
        Err(e) => bail!("cannot hash password: {e}"),
    }
}

fn verify_password(password: &str, hash: &str) -> bool {
    PasswordHash::new(hash)
        .map(|h| Argon2::default().verify_password(password.as_bytes(), &h).is_ok())
        .unwrap_or(false)
}

pub fn add_user(db: &Connection, username: &str, password: &str, level: Level) -> Result<()> {
    if !valid_username(username) {
        bail!("user names may use letters, digits and . _ - @ (up to 64)");
    }
    if password.len() < 8 {
        bail!("passwords need at least 8 characters");
    }
    let hash = hash_password(password)?;
    let n = db.execute(
        "INSERT OR IGNORE INTO users (username, password_hash, level, created_at) VALUES (?1, ?2, ?3, ?4)",
        params![username, hash, level.as_str(), now()],
    )?;
    if n == 0 {
        bail!("there is already a user named {username}");
    }
    Ok(())
}

pub fn set_password(db: &Connection, username: &str, password: &str) -> Result<()> {
    if password.len() < 8 {
        bail!("passwords need at least 8 characters");
    }
    let hash = hash_password(password)?;
    let n = db.execute("UPDATE users SET password_hash = ?1 WHERE username = ?2", params![hash, username])?;
    if n == 0 {
        bail!("no user named {username}");
    }
    // A new password ends that user's sessions.
    db.execute(
        "DELETE FROM sessions WHERE user_id = (SELECT id FROM users WHERE username = ?1)",
        params![username],
    )?;
    Ok(())
}

pub fn remove_user(db: &Connection, username: &str) -> Result<()> {
    if db.execute("DELETE FROM users WHERE username = ?1", params![username])? == 0 {
        bail!("no user named {username}");
    }
    Ok(())
}

pub fn list_users(db: &Connection) -> Result<Vec<User>> {
    let mut st = db.prepare("SELECT id, username, level FROM users ORDER BY username")?;
    let rows = st.query_map([], |r| Ok((r.get(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))?;
    let mut out = Vec::new();
    for r in rows {
        let (id, username, level) = r?;
        if let Some(level) = Level::parse(&level) {
            out.push(User { id, username, level });
        }
    }
    Ok(out)
}

fn random_token() -> String {
    let mut b = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn token_hash(token: &str) -> String {
    Sha256::digest(token.as_bytes()).iter().map(|x| format!("{x:02x}")).collect()
}

/// Checks a user name and password; on success starts a session and returns
/// its token (for the cookie). Only the token's hash is stored.
pub fn login(db: &Connection, username: &str, password: &str) -> Result<Option<String>> {
    let row: Option<(i64, String)> = db
        .query_row(
            "SELECT id, password_hash FROM users WHERE username = ?1",
            params![username],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((id, hash)) = row else {
        // Spend the same time as a real check, so names can't be probed.
        static DUMMY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        let dummy = DUMMY.get_or_init(|| hash_password("not a real password").unwrap_or_default());
        let _ = verify_password(password, dummy);
        return Ok(None);
    };
    if !verify_password(password, &hash) {
        return Ok(None);
    }
    let token = random_token();
    let t = now();
    db.execute(
        "INSERT INTO sessions (token_hash, user_id, csrf, created_at, last_seen) VALUES (?1, ?2, ?3, ?4, ?4)",
        params![token_hash(&token), id, random_token(), t],
    )?;
    Ok(Some(token))
}

/// The session for a cookie token, if it is still valid (and marks it used).
pub fn session(db: &Connection, token: &str) -> Result<Option<Session>> {
    let t = now();
    db.execute("DELETE FROM sessions WHERE last_seen < ?1", params![t - IDLE_LIMIT])?;
    let h = token_hash(token);
    let row = db
        .query_row(
            "SELECT u.id, u.username, u.level, s.csrf FROM sessions s JOIN users u ON u.id = s.user_id
             WHERE s.token_hash = ?1",
            params![h],
            |r| Ok((r.get(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?)),
        )
        .optional()?;
    let Some((id, username, level, csrf)) = row else { return Ok(None) };
    let Some(level) = Level::parse(&level) else { return Ok(None) };
    db.execute("UPDATE sessions SET last_seen = ?1 WHERE token_hash = ?2", params![t, h])?;
    Ok(Some(Session { user: User { id, username, level }, csrf }))
}

pub fn logout(db: &Connection, token: &str) -> Result<()> {
    db.execute("DELETE FROM sessions WHERE token_hash = ?1", params![token_hash(token)])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn users_and_sessions() {
        let db = crate::db::open_memory().unwrap();
        add_user(&db, "alice", "correct horse", Level::Admin).unwrap();
        assert!(add_user(&db, "ALICE", "another one", Level::Admin).is_err());
        assert!(add_user(&db, "bob", "short", Level::Admin).is_err());
        assert!(add_user(&db, "bad name", "long enough", Level::Admin).is_err());
        assert!(login(&db, "alice", "wrong password").unwrap().is_none());
        assert!(login(&db, "nobody", "whatever1").unwrap().is_none());
        let tok = login(&db, "alice", "correct horse").unwrap().unwrap();
        let s = session(&db, &tok).unwrap().unwrap();
        assert_eq!(s.user.username, "alice");
        assert!(session(&db, "not-a-token").unwrap().is_none());
        set_password(&db, "alice", "battery staple").unwrap();
        assert!(session(&db, &tok).unwrap().is_none(), "new password ends sessions");
        let tok = login(&db, "alice", "battery staple").unwrap().unwrap();
        logout(&db, &tok).unwrap();
        assert!(session(&db, &tok).unwrap().is_none());
        assert_eq!(list_users(&db).unwrap().len(), 1);
        remove_user(&db, "alice").unwrap();
        assert!(list_users(&db).unwrap().is_empty());
    }
}
