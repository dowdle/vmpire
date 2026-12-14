//! Who may do what with a VM. Administrators manage every VM; users have
//! the role they are given on each VM (stage 2 part 2), if any.

use crate::accounts::User;
use rusqlite::Connection;

/// A user's role on one VM.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    /// See it, open its console, start, stop, reboot, pause it.
    Use,
    /// All of that, plus change its hardware, delete it, choose its users.
    Manage,
}

impl Role {
    pub fn manages(self) -> bool {
        self == Role::Manage
    }
}

/// The user's role on the VM with this UUID, if they have one.
pub fn role(_db: &Connection, user: &User, _uuid: &str) -> Option<Role> {
    if user.is_admin() { Some(Role::Manage) } else { None }
}
