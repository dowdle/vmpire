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
    // version 10: averages of what the host and VMs use (mem: bytes in use,
    // also of a storage location; secs: how long it ran), and who is where
    "CREATE TABLE metrics (
        series TEXT NOT NULL,
        step INTEGER NOT NULL,
        at INTEGER NOT NULL,
        cpu REAL NOT NULL,
        mem REAL NOT NULL,
        net_in REAL NOT NULL,
        net_out REAL NOT NULL,
        disk_read REAL NOT NULL,
        disk_written REAL NOT NULL,
        secs INTEGER NOT NULL,
        PRIMARY KEY (series, step, at)
    ) WITHOUT ROWID;
    ALTER TABLE sessions ADD COLUMN address TEXT NOT NULL DEFAULT '';
    ALTER TABLE sessions ADD COLUMN active_at INTEGER NOT NULL DEFAULT 0;",
    // version 11: monthly reports (month: YYYY-MM; whole: made after it)
    "CREATE TABLE reports (
        month TEXT PRIMARY KEY,
        made_at INTEGER NOT NULL,
        whole INTEGER NOT NULL,
        text TEXT NOT NULL,
        sent_at INTEGER,
        tried_at INTEGER,
        error TEXT
    );",
    // version 12: settings for the guests in VMs (customize.rs), as JSON
    "CREATE TABLE guest_settings (
        vm_uuid TEXT PRIMARY KEY,
        settings TEXT NOT NULL
    );
    ALTER TABLE pools ADD COLUMN guest_settings TEXT;
    -- how its VMs use the host's memory (NULL: as the template has it)
    ALTER TABLE pools ADD COLUMN give_back INTEGER;
    ALTER TABLE pools ADD COLUMN never_share INTEGER;",
    // version 13: pools whose VMs have no CD drive
    "ALTER TABLE pools ADD COLUMN no_cd INTEGER NOT NULL DEFAULT 0;",
    // version 14: users' profiles and notes, and VMs' notes (notes_rev
    // counts changes, so that a save over someone else's newer one is
    // refused)
    "CREATE TABLE profiles (
        user_id INTEGER PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
        full_name TEXT NOT NULL DEFAULT '',
        email TEXT NOT NULL DEFAULT '',
        about TEXT NOT NULL DEFAULT '',
        picture BLOB,
        picture_type TEXT,
        picture_at INTEGER NOT NULL DEFAULT 0,
        notes TEXT NOT NULL DEFAULT '',
        notes_by TEXT NOT NULL DEFAULT '',
        notes_at INTEGER NOT NULL DEFAULT 0,
        notes_rev INTEGER NOT NULL DEFAULT 0
    );
    CREATE TABLE vm_notes (
        vm_uuid TEXT PRIMARY KEY,
        notes TEXT NOT NULL DEFAULT '',
        notes_by TEXT NOT NULL DEFAULT '',
        notes_at INTEGER NOT NULL DEFAULT 0,
        notes_rev INTEGER NOT NULL DEFAULT 0
    );",
    // version 15: which distribution a VM (vm:UUID) or template
    // (template:NAME) runs (distro.rs); source: guest (the agent said) or
    // origin
    "CREATE TABLE distros (
        key TEXT PRIMARY KEY,
        distro TEXT NOT NULL,
        source TEXT NOT NULL,
        at INTEGER NOT NULL
    );",
    // version 16: a pool's first number, and the fixed address of the VM
    // with that number (the others' follow; NULL: automatic)
    "ALTER TABLE pools ADD COLUMN first_number INTEGER NOT NULL DEFAULT 1;
    ALTER TABLE pools ADD COLUMN first_address TEXT;",
    // version 17: pools whose VMs each belong to one person (owner);
    // used_by: the last person who had the VM since it was made or reset
    "ALTER TABLE pools ADD COLUMN assigned INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE pool_vms ADD COLUMN owner INTEGER REFERENCES users(id) ON DELETE SET NULL;
    ALTER TABLE pool_vms ADD COLUMN used_by TEXT;
    CREATE UNIQUE INDEX pool_vms_owner ON pool_vms (pool_id, owner) WHERE owner IS NOT NULL;",
    // version 18: accounts that log in with the host's password (host.rs)
    "ALTER TABLE users ADD COLUMN host_login INTEGER NOT NULL DEFAULT 0;",
    // version 19: templates being moved, until that is settled (relink.rs)
    "CREATE TABLE template_moves (
        template_id INTEGER PRIMARY KEY,
        from_files TEXT NOT NULL,
        to_files TEXT NOT NULL
    );",
    // version 20: what to know about a template (NULL: what the list of
    // cloud images says of the image it was made from)
    "ALTER TABLE templates ADD COLUMN note TEXT;",
    // version 21: CPUs and memory of a pool's VMs (NULL: the template's)
    "ALTER TABLE pools ADD COLUMN vcpus INTEGER;
    ALTER TABLE pools ADD COLUMN memory_mib INTEGER;",
    // version 22: distributions that were only guessed are looked for again
    "DELETE FROM distros WHERE source = 'type';",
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

/// A day as YYYY-MM-DD, where the host is.
pub fn date(t: i64) -> String {
    crate::log::local(t, c"%Y-%m-%d")
}

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
