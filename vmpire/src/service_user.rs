//! The account vmpired runs as (`vmpire`, made by the packages). Started as
//! root, vmpired and vmpire-admin switch to it, so the database and
//! certificate always belong to the service.

use anyhow::{Result, bail};
use std::ffi::CString;

pub const SERVICE_USER: &str = "vmpire";

/// Becomes the service user when running as root and that user exists.
/// Returns whether it switched.
pub fn become_service_user() -> Result<bool> {
    if unsafe { libc::geteuid() } != 0 {
        return Ok(false);
    }
    let name = CString::new(SERVICE_USER)?;
    let pw = unsafe { libc::getpwnam(name.as_ptr()) };
    if pw.is_null() {
        return Ok(false);
    }
    let (uid, gid) = unsafe { ((*pw).pw_uid, (*pw).pw_gid) };
    unsafe {
        if libc::initgroups(name.as_ptr(), gid) != 0 || libc::setgid(gid) != 0 || libc::setuid(uid) != 0 {
            bail!("cannot become the {SERVICE_USER} user: {}", std::io::Error::last_os_error());
        }
        if libc::setuid(0) == 0 {
            bail!("still root after switching to {SERVICE_USER}");
        }
    }
    Ok(true)
}
