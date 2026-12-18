//! VMpire accounts and login sessions. Accounts belong to VMpire only:
//! they have nothing to do with the host's operating-system accounts, but
//! one can be set to log in with the password of the host's account of the
//! same name (host.rs). It has no password here then.

use crate::db::now;
use anyhow::{Result, bail};
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use rand::RngCore;
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};

/// Account levels: administrators can do everything; users only what
/// they are given (VMs assigned to them, and creating VMs if allowed).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Admin,
    User,
}

impl Level {
    pub const ALL: [Level; 2] = [Level::Admin, Level::User];

    pub fn as_str(self) -> &'static str {
        match self {
            Level::Admin => "admin",
            Level::User => "user",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Level::Admin => "Administrator",
            Level::User => "User",
        }
    }
    pub fn parse(s: &str) -> Option<Level> {
        match s {
            "admin" | "administrator" => Some(Level::Admin),
            "user" => Some(Level::User),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct User {
    pub id: i64,
    pub username: String,
    pub level: Level,
    /// May create VMs (administrators always may).
    pub can_create: bool,
    pub created_at: i64,
    /// Logs in with the password of the host's account of this name.
    pub host: bool,
}

impl User {
    pub fn is_admin(&self) -> bool {
        self.level == Level::Admin
    }
    pub fn may_create(&self) -> bool {
        self.is_admin() || self.can_create
    }
    /// Uploading ISO images goes with creating VMs.
    pub fn may_upload(&self) -> bool {
        self.may_create()
    }
    pub fn created(&self) -> String {
        crate::db::date(self.created_at)
    }
}

/// A logged-in session: the user and the token forms must send back.
#[derive(Debug, Clone)]
pub struct Session {
    pub user: User,
    pub csrf: String,
    /// Where the request came from (filled in by the web service).
    pub address: String,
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

pub fn add_user(db: &Connection, username: &str, password: &str, level: Level, can_create: bool) -> Result<()> {
    if !valid_username(username) {
        bail!("user names may use letters, digits and . _ - @ (up to 64)");
    }
    if password.len() < 8 {
        bail!("passwords need at least 8 characters");
    }
    let hash = hash_password(password)?;
    let n = db.execute(
        "INSERT OR IGNORE INTO users (username, password_hash, level, created_at, can_create) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![username, hash, level.as_str(), now(), can_create],
    )?;
    if n == 0 {
        bail!("there is already a user named {username}");
    }
    Ok(())
}

/// What is kept for an account without a password: no hash, so that
/// nothing matches it.
const NO_PASSWORD: &str = "!";

/// Makes a user's account with a password already hashed, or without one:
/// nobody can log in as them until an administrator sets one.
pub fn add_user_hashed(db: &Connection, username: &str, hash: Option<&str>) -> Result<()> {
    if !valid_username(username) {
        bail!("user names may use letters, digits and . _ - @ (up to 64)");
    }
    let n = db.execute(
        "INSERT OR IGNORE INTO users (username, password_hash, level, created_at, can_create) VALUES (?1, ?2, 'user', ?3, 0)",
        params![username, hash.unwrap_or(NO_PASSWORD), now()],
    )?;
    if n == 0 {
        bail!("there is already a user named {username}");
    }
    Ok(())
}

/// Makes an account that logs in with the host's password.
pub fn add_host_user(db: &Connection, username: &str, level: Level, can_create: bool) -> Result<()> {
    let tx = db.unchecked_transaction()?;
    add_user_hashed(&tx, username, None)?;
    set_host_login(&tx, username, true)?;
    set_level(&tx, username, level)?;
    set_can_create(&tx, username, can_create)?;
    tx.commit()?;
    Ok(())
}

/// Gives an account without a password one; one that has a password keeps it.
pub fn give_first_password(db: &Connection, user_id: i64, hash: &str) -> Result<()> {
    db.execute("UPDATE users SET password_hash = ?2 WHERE id = ?1 AND password_hash = ?3 AND host_login = 0", params![user_id, hash, NO_PASSWORD])?;
    Ok(())
}

/// The ids of users who cannot log in: without a password, here or the host's.
pub fn without_password(db: &Connection) -> Result<Vec<i64>> {
    let mut st = db.prepare("SELECT id FROM users WHERE password_hash = ?1 AND host_login = 0")?;
    let out = st.query_map(params![NO_PASSWORD], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    Ok(out)
}

/// A password that is easy to read and type, and hard to guess.
pub fn random_password() -> String {
    const CHARS: &[u8] = b"abcdefghijkmnpqrstuvwxyz23456789";
    let mut b = [0u8; 16];
    rand::rngs::OsRng.fill_bytes(&mut b);
    let s: Vec<String> = b.chunks(4).map(|c| c.iter().map(|x| CHARS[*x as usize % CHARS.len()] as char).collect()).collect();
    s.join("-")
}

pub fn set_password(db: &Connection, username: &str, password: &str) -> Result<()> {
    if password.len() < 8 {
        bail!("passwords need at least 8 characters");
    }
    if find(db, username).is_ok_and(|u| u.host) {
        bail!("{username} logs in with the host's password; change that first");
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

fn find(db: &Connection, username: &str) -> Result<User> {
    let u = db
        .query_row(
            "SELECT id, username, level, can_create, created_at, host_login FROM users WHERE username = ?1",
            params![username],
            row_user,
        )
        .optional()?;
    match u {
        Some(Some(u)) => Ok(u),
        _ => bail!("no user named {username}"),
    }
}

fn row_user(r: &rusqlite::Row) -> rusqlite::Result<Option<User>> {
    let level: String = r.get(2)?;
    Ok(Level::parse(&level).map(|level| User {
        id: r.get(0).unwrap_or_default(),
        username: r.get(1).unwrap_or_default(),
        level,
        can_create: r.get(3).unwrap_or_default(),
        created_at: r.get(4).unwrap_or_default(),
        host: r.get(5).unwrap_or_default(),
    }))
}

/// Whether this is the last administrator who can log in by VMpire alone.
/// There is always one: a directory may be out of reach.
fn is_last_admin(db: &Connection, u: &User) -> Result<bool> {
    let own = "level = 'admin' AND host_login = 0 AND password_hash <> '!'";
    let one: bool = db.query_row(&format!("SELECT EXISTS (SELECT 1 FROM users WHERE id = ?1 AND {own})"), params![u.id], |r| r.get(0))?;
    Ok(one && db.query_row(&format!("SELECT count(*) FROM users WHERE {own}"), [], |r| r.get::<_, i64>(0))? <= 1)
}

/// Sets whether an account logs in with the host's password. Either way it
/// has no VMpire password afterwards, and its sessions end.
pub fn set_host_login(db: &Connection, username: &str, on: bool) -> Result<()> {
    let u = find(db, username)?;
    if u.host == on {
        return Ok(());
    }
    if on && u.username.eq_ignore_ascii_case("root") {
        bail!("root does not log in with the host's password");
    }
    if on && is_last_admin(db, &u)? {
        bail!("{} is the last administrator with a VMpire password, who can log in when the host's login system does not work; make another one first", u.username);
    }
    db.execute("UPDATE users SET host_login = ?2, password_hash = ?3 WHERE id = ?1", params![u.id, on, NO_PASSWORD])?;
    db.execute("DELETE FROM sessions WHERE user_id = ?1", params![u.id])?;
    Ok(())
}

/// Who a name typed at the login is: an account's, or the part before the @
/// of a single account that logs in with the host's password.
pub fn who(db: &Connection, typed: &str) -> Option<User> {
    let typed = typed.trim();
    if let Ok(u) = find(db, typed) {
        return Some(u);
    }
    if typed.is_empty() || typed.contains('@') {
        return None;
    }
    let mut all = list_users(db).ok()?.into_iter().filter(|u| u.host && u.username.split_once('@').is_some_and(|(n, _)| n.eq_ignore_ascii_case(typed)));
    all.next().filter(|_| all.next().is_none())
}

pub fn get_user(db: &Connection, username: &str) -> Result<User> {
    find(db, username)
}

pub fn get_user_by_id(db: &Connection, id: i64) -> Result<User> {
    let u = db
        .query_row("SELECT id, username, level, can_create, created_at, host_login FROM users WHERE id = ?1", params![id], row_user)
        .optional()?;
    match u {
        Some(Some(u)) => Ok(u),
        _ => bail!("no such user"),
    }
}

pub fn remove_user(db: &Connection, username: &str) -> Result<()> {
    let u = find(db, username)?;
    if is_last_admin(db, &u)? {
        bail!("{} is the last administrator; make another one first", u.username);
    }
    db.execute("DELETE FROM users WHERE id = ?1", params![u.id])?;
    Ok(())
}

pub fn set_level(db: &Connection, username: &str, level: Level) -> Result<()> {
    let u = find(db, username)?;
    if level != Level::Admin && is_last_admin(db, &u)? {
        bail!("{} is the last administrator; make another one first", u.username);
    }
    db.execute("UPDATE users SET level = ?1 WHERE id = ?2", params![level.as_str(), u.id])?;
    Ok(())
}

pub fn set_can_create(db: &Connection, username: &str, on: bool) -> Result<()> {
    let u = find(db, username)?;
    db.execute("UPDATE users SET can_create = ?1 WHERE id = ?2", params![on, u.id])?;
    Ok(())
}

/// A user changing their own password: the current one must be right.
/// Their other sessions end; the one in use (`keep`, a cookie token) stays.
pub fn change_own_password(db: &Connection, user_id: i64, current: &str, new: &str, keep: &str) -> Result<()> {
    if new.len() < 8 {
        bail!("passwords need at least 8 characters");
    }
    let hash: String = db.query_row("SELECT password_hash FROM users WHERE id = ?1", params![user_id], |r| r.get(0))?;
    if hash == NO_PASSWORD {
        bail!("you log in with the host's password; change it there");
    }
    if !verify_password(current, &hash) {
        bail!("the current password is wrong");
    }
    db.execute("UPDATE users SET password_hash = ?1 WHERE id = ?2", params![hash_password(new)?, user_id])?;
    db.execute(
        "DELETE FROM sessions WHERE user_id = ?1 AND token_hash != ?2",
        params![user_id, token_hash(keep)],
    )?;
    Ok(())
}

pub fn list_users(db: &Connection) -> Result<Vec<User>> {
    let mut st = db.prepare("SELECT id, username, level, can_create, created_at, host_login FROM users ORDER BY username")?;
    let rows = st.query_map([], row_user)?;
    let mut out = Vec::new();
    for r in rows {
        out.extend(r?);
    }
    Ok(out)
}

pub(crate) fn random_token() -> String {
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
    let Some((id, hash)) = row.filter(|r| r.1 != NO_PASSWORD) else {
        // Spend the same time as a real check, so names can't be probed.
        static DUMMY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        let dummy = DUMMY.get_or_init(|| hash_password("not a real password").unwrap_or_default());
        let _ = verify_password(password, dummy);
        return Ok(None);
    };
    if !verify_password(password, &hash) {
        return Ok(None);
    }
    start_session(db, id).map(Some)
}

/// Logs a user in whose password was right. Returns the cookie's token.
pub fn start_session(db: &Connection, id: i64) -> Result<String> {
    let token = random_token();
    let t = now();
    db.execute(
        "INSERT INTO sessions (token_hash, user_id, csrf, created_at, last_seen) VALUES (?1, ?2, ?3, ?4, ?4)",
        params![token_hash(&token), id, random_token(), t],
    )?;
    Ok(token)
}

/// The session for a cookie token, if it is still valid (and marks it used).
pub fn session(db: &Connection, token: &str) -> Result<Option<Session>> {
    let t = now();
    db.execute("DELETE FROM sessions WHERE last_seen < ?1", params![t - IDLE_LIMIT])?;
    let h = token_hash(token);
    let row = db
        .query_row(
            "SELECT u.id, u.username, u.level, u.can_create, u.created_at, u.host_login, s.csrf
             FROM sessions s JOIN users u ON u.id = s.user_id WHERE s.token_hash = ?1",
            params![h],
            |r| Ok((row_user(r)?, r.get::<_, String>(6)?)),
        )
        .optional()?;
    let Some((Some(user), csrf)) = row else { return Ok(None) };
    db.execute("UPDATE sessions SET last_seen = ?1 WHERE token_hash = ?2", params![t, h])?;
    Ok(Some(Session { user, csrf, address: String::new() }))
}

/// Marks a session used by its user (not only by a page updating itself).
pub fn touch(db: &Connection, token: &str, address: &str) -> Result<()> {
    db.execute("UPDATE sessions SET active_at = ?1, address = ?2 WHERE token_hash = ?3", params![now(), address, token_hash(token)])?;
    Ok(())
}

/// A login to the web pages that has not ended.
#[derive(Debug, Clone)]
pub struct Login {
    /// For ending it: says nothing about the cookie.
    pub id: i64,
    pub username: String,
    pub address: String,
    pub since: i64,
    pub active: i64,
    /// The session with the token asked about.
    pub own: bool,
}

pub fn logins(db: &Connection, own: &str) -> Result<Vec<Login>> {
    let mut st = db.prepare(
        "SELECT s.rowid, u.username, s.address, s.created_at, max(s.active_at, s.created_at), s.token_hash = ?1
         FROM sessions s JOIN users u ON u.id = s.user_id WHERE s.last_seen >= ?2 ORDER BY 5 DESC",
    )?;
    let row = |r: &rusqlite::Row| Ok(Login { id: r.get(0)?, username: r.get(1)?, address: r.get(2)?, since: r.get(3)?, active: r.get(4)?, own: r.get(5)? });
    let out = st.query_map(params![token_hash(own), now() - IDLE_LIMIT], row)?.collect::<rusqlite::Result<_>>()?;
    Ok(out)
}

/// Ends a login; returns whose it was. (`since` makes sure it is the one
/// that was shown.)
pub fn end_login(db: &Connection, id: i64, since: i64) -> Result<String> {
    let name: Option<String> = db
        .query_row("SELECT u.username FROM sessions s JOIN users u ON u.id = s.user_id WHERE s.rowid = ?1 AND s.created_at = ?2", params![id, since], |r| r.get(0))
        .optional()?;
    let Some(name) = name else { bail!("that login has ended already") };
    db.execute("DELETE FROM sessions WHERE rowid = ?1", params![id])?;
    Ok(name)
}

pub fn logout(db: &Connection, token: &str) -> Result<()> {
    db.execute("DELETE FROM sessions WHERE token_hash = ?1", params![token_hash(token)])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hosts_passwords() {
        let db = crate::db::open_memory().unwrap();
        add_user(&db, "alice", "correct horse", Level::Admin, false).unwrap();
        // the last administrator who needs no directory stays so
        assert!(set_host_login(&db, "alice", true).is_err());
        add_host_user(&db, "ann@x.org", Level::Admin, false).unwrap();
        assert!(set_host_login(&db, "alice", true).is_err() && remove_user(&db, "alice").is_err() && set_level(&db, "alice", Level::User).is_err());
        assert!(add_host_user(&db, "root", Level::User, false).is_err());
        assert!(find(&db, "root").is_err(), "nothing is left of it");
        assert!(without_password(&db).unwrap().is_empty());
        // no password opens it here, and none can be set
        assert!(login(&db, "ann@x.org", "!").unwrap().is_none() && login(&db, "ann@x.org", "").unwrap().is_none());
        assert!(set_password(&db, "ann@x.org", "a new password").is_err());
        let ann = who(&db, "ANN").unwrap();
        assert!(ann.host && ann.username == "ann@x.org");
        give_first_password(&db, ann.id, "x").unwrap();
        let t = start_session(&db, ann.id).unwrap();
        assert!(session(&db, &t).unwrap().unwrap().user.host);
        assert!(change_own_password(&db, ann.id, "!", "a new password", &t).is_err());
        // which of two is meant cannot be told; only whole names are looked up
        add_host_user(&db, "ann@y.org", Level::User, false).unwrap();
        add_user(&db, "bob@x.org", "correct horse", Level::User, false).unwrap();
        assert!(who(&db, "ann").is_none() && who(&db, "bob").is_none() && who(&db, "").is_none() && who(&db, "ann@z.org").is_none());
        // back to a VMpire password: logged out, and none until it is set
        set_host_login(&db, "ann@x.org", false).unwrap();
        assert!(session(&db, &t).unwrap().is_none());
        assert_eq!(without_password(&db).unwrap(), vec![ann.id]);
        set_password(&db, "ann@x.org", "a new password").unwrap();
        assert!(login(&db, "ann@x.org", "a new password").unwrap().is_some());
        remove_user(&db, "alice").unwrap();
    }

    #[test]
    fn users_and_sessions() {
        let db = crate::db::open_memory().unwrap();
        add_user(&db, "alice", "correct horse", Level::Admin, false).unwrap();
        assert!(add_user(&db, "ALICE", "another one", Level::Admin, false).is_err());
        assert!(add_user(&db, "bob", "short", Level::Admin, false).is_err());
        assert!(add_user(&db, "bad name", "long enough", Level::Admin, false).is_err());
        assert!(login(&db, "alice", "wrong password").unwrap().is_none());
        assert!(login(&db, "nobody", "whatever1").unwrap().is_none());
        let tok = login(&db, "alice", "correct horse").unwrap().unwrap();
        let s = session(&db, &tok).unwrap().unwrap();
        assert_eq!(s.user.username, "alice");
        assert!(session(&db, "not-a-token").unwrap().is_none());
        touch(&db, &tok, "192.0.2.7").unwrap();
        let l = logins(&db, &tok).unwrap();
        assert_eq!((l.len(), l[0].address.as_str(), l[0].own), (1, "192.0.2.7", true));
        assert!(end_login(&db, l[0].id, l[0].since - 1).is_err(), "another login");
        let other = login(&db, &l[0].username, "PW").unwrap();
        assert!(other.is_none());
        set_password(&db, "alice", "battery staple").unwrap();
        assert!(session(&db, &tok).unwrap().is_none(), "new password ends sessions");
        let tok = login(&db, "alice", "battery staple").unwrap().unwrap();
        logout(&db, &tok).unwrap();
        assert!(session(&db, &tok).unwrap().is_none());
        assert_eq!(list_users(&db).unwrap().len(), 1);
        assert!(remove_user(&db, "alice").is_err(), "the last administrator stays");
    }

    #[test]
    fn levels_and_permissions() {
        let db = crate::db::open_memory().unwrap();
        add_user(&db, "root", "correct horse", Level::Admin, false).unwrap();
        add_user(&db, "carol", "correct horse", Level::User, false).unwrap();
        let carol = get_user(&db, "carol").unwrap();
        assert!(!carol.is_admin() && !carol.may_create());
        set_can_create(&db, "carol", true).unwrap();
        assert!(get_user(&db, "carol").unwrap().may_create());
        assert!(get_user(&db, "root").unwrap().may_create(), "administrators always may");
        assert!(set_level(&db, "root", Level::User).is_err(), "the last administrator stays");
        set_level(&db, "carol", Level::Admin).unwrap();
        set_level(&db, "root", Level::User).unwrap();
        assert!(remove_user(&db, "carol").is_err());
        remove_user(&db, "root").unwrap();
        // changing your own password keeps the session in use, ends the others
        let a = login(&db, "carol", "correct horse").unwrap().unwrap();
        let b = login(&db, "carol", "correct horse").unwrap().unwrap();
        let id = get_user(&db, "carol").unwrap().id;
        assert!(change_own_password(&db, id, "wrong one", "battery staple", &a).is_err());
        change_own_password(&db, id, "correct horse", "battery staple", &a).unwrap();
        assert!(session(&db, &a).unwrap().is_some());
        assert!(session(&db, &b).unwrap().is_none());
    }
}
