//! VMpire's own data in SQLite. libvirt stays the record of the VMs
//! themselves; this holds accounts and sessions (and later assignments,
//! templates and pools).

use anyhow::{Context, Result};
use rusqlite::Connection;
use std::path::Path;

const SCHEMA: &[&str] = &[
    // version 1
    "CREATE TABLE users (
        id INTEGER PRIMARY KEY,
        username TEXT NOT NULL UNIQUE COLLATE NOCASE,
        password_hash TEXT NOT NULL,
        level TEXT NOT NULL,
        created_at INTEGER NOT NULL
    );
    CREATE TABLE sessions (
        token_hash TEXT PRIMARY KEY,
        user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        csrf TEXT NOT NULL,
        created_at INTEGER NOT NULL,
        last_seen INTEGER NOT NULL
    );",
    // version 2: users may be given the right to create VMs
    "ALTER TABLE users ADD COLUMN can_create INTEGER NOT NULL DEFAULT 0;",
    // version 3: who may use or manage each VM (by libvirt UUID)
    "CREATE TABLE vm_access (
        vm_uuid TEXT NOT NULL,
        user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        role TEXT NOT NULL,
        granted_at INTEGER NOT NULL,
        PRIMARY KEY (vm_uuid, user_id)
    );
    CREATE INDEX vm_access_user ON vm_access(user_id);",
    // version 4: groups of users, and their roles on VMs
    "CREATE TABLE groups (
        id INTEGER PRIMARY KEY,
        name TEXT NOT NULL UNIQUE COLLATE NOCASE,
        created_at INTEGER NOT NULL
    );
    CREATE TABLE group_members (
        group_id INTEGER NOT NULL REFERENCES groups(id) ON DELETE CASCADE,
        user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        PRIMARY KEY (group_id, user_id)
    );
    CREATE INDEX group_members_user ON group_members(user_id);
    CREATE TABLE vm_group_access (
        vm_uuid TEXT NOT NULL,
        group_id INTEGER NOT NULL REFERENCES groups(id) ON DELETE CASCADE,
        role TEXT NOT NULL,
        granted_at INTEGER NOT NULL,
        PRIMARY KEY (vm_uuid, group_id)
    );",
    // version 5: templates (their hardware and read-only base images)
    "CREATE TABLE templates (
        id INTEGER PRIMARY KEY,
        name TEXT NOT NULL UNIQUE COLLATE NOCASE,
        os TEXT NOT NULL,
        domain_xml TEXT NOT NULL,
        disks TEXT NOT NULL,
        source_vm TEXT NOT NULL,
        created_by INTEGER REFERENCES users(id) ON DELETE SET NULL,
        created_at INTEGER NOT NULL
    );",
    // version 6: pools (numbered VMs from one template, assigned together)
    "CREATE TABLE pools (
        id INTEGER PRIMARY KEY,
        name TEXT NOT NULL UNIQUE COLLATE NOCASE,
        template_id INTEGER NOT NULL REFERENCES templates(id),
        created_by INTEGER REFERENCES users(id) ON DELETE SET NULL,
        created_at INTEGER NOT NULL
    );
    CREATE TABLE pool_vms (
        pool_id INTEGER NOT NULL REFERENCES pools(id) ON DELETE CASCADE,
        number INTEGER NOT NULL,
        vm_uuid TEXT NOT NULL UNIQUE,
        PRIMARY KEY (pool_id, number)
    );
    CREATE TABLE pool_access (
        pool_id INTEGER NOT NULL REFERENCES pools(id) ON DELETE CASCADE,
        user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        role TEXT NOT NULL,
        PRIMARY KEY (pool_id, user_id)
    );
    CREATE TABLE pool_group_access (
        pool_id INTEGER NOT NULL REFERENCES pools(id) ON DELETE CASCADE,
        group_id INTEGER NOT NULL REFERENCES groups(id) ON DELETE CASCADE,
        role TEXT NOT NULL,
        PRIMARY KEY (pool_id, group_id)
    );",
    // version 7: each VM's port on the host for its desktop
    "CREATE TABLE desktop_ports (
        port INTEGER PRIMARY KEY,
        vm_uuid TEXT NOT NULL UNIQUE
    );",
    // version 8: storage locations (folders for disks and templates)
    "CREATE TABLE storage_locations (
        id INTEGER PRIMARY KEY,
        name TEXT NOT NULL UNIQUE COLLATE NOCASE,
        images_pool TEXT NOT NULL UNIQUE,
        templates_pool TEXT NOT NULL UNIQUE,
        folder TEXT NOT NULL,
        mount TEXT,
        is_default INTEGER NOT NULL,
        for_users INTEGER NOT NULL,
        created_at INTEGER NOT NULL
    );
    INSERT INTO storage_locations VALUES (1, 'main', 'vmpire-images', 'vmpire-templates', '', NULL, 1, 1, strftime('%s', 'now'));
    CREATE TABLE disk_moves (
        vm_uuid TEXT NOT NULL,
        target TEXT NOT NULL,
        from_file TEXT NOT NULL,
        from_ours INTEGER NOT NULL,
        to_file TEXT NOT NULL UNIQUE
    );
    ALTER TABLE pools ADD COLUMN location_id INTEGER REFERENCES storage_locations(id) ON DELETE SET NULL;",
    // version 9: the activity log (names, not references: entries outlive
    // the users and VMs they are about)
    "CREATE TABLE activity (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        at INTEGER NOT NULL,
        user TEXT NOT NULL,
        address TEXT NOT NULL,
        kind TEXT NOT NULL,
        what TEXT NOT NULL,
        vm_uuid TEXT,
        object TEXT NOT NULL,
        detail TEXT NOT NULL,
        ok INTEGER NOT NULL,
        times INTEGER NOT NULL DEFAULT 1
    );
    CREATE INDEX activity_at ON activity (at);
    CREATE INDEX activity_vm ON activity (vm_uuid);",
];

/// Opens (creating if needed) the database and brings its schema up to date.
pub fn open(path: &Path) -> Result<Connection> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    }
    let mut c = Connection::open(path).with_context(|| format!("cannot open {}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    setup(&mut c)?;
    Ok(c)
}

#[cfg(test)]
#[test]
fn dates() {
    assert_eq!(date(0), "1970-01-01");
    assert_eq!(date(1_797_206_400), "2026-12-14");
    assert_eq!(date(951_782_400), "2000-02-29");
}

pub fn open_memory() -> Result<Connection> {
    let mut c = Connection::open_in_memory()?;
    setup(&mut c)?;
    Ok(c)
}

fn setup(c: &mut Connection) -> Result<()> {
    c.pragma_update(None, "foreign_keys", true)?;
    c.pragma_update(None, "journal_mode", "WAL")?;
    let have: usize = c.pragma_query_value(None, "user_version", |r| r.get(0))?;
    for (i, sql) in SCHEMA.iter().enumerate().skip(have) {
        let tx = c.transaction()?;
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", i + 1)?;
        tx.commit()?;
    }
    Ok(())
}

/// A day as YYYY-MM-DD (UTC) for a Unix time.
pub fn date(t: i64) -> String {
    // days since 1970-01-01 to a civil date (Howard Hinnant's algorithm)
    let z = t.div_euclid(86400) + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
