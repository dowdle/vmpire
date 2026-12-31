//! Host logins: people log in to VMpire with the account and password they
//! have on the host, such as a directory's (Active Directory, FreeIPA,
//! LDAP) or one of its own. VMpire asks the host's login system, PAM, and
//! knows nothing of directories.
//!
//! The web service has no right to check passwords. It asks vmpire-login, a
//! small program that systemd starts as root for each question, and that
//! answers only whether this is the right password for an account that may
//! log in now. It never opens a session, and no password is kept.

use crate::helper::Secret;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const SOCKET: &str = "/run/vmpire-login.sock";
/// VMpire's own PAM service: /etc/pam.d/vmpire.
pub const SERVICE: &str = "vmpire";
const LIMIT: Duration = Duration::from_secs(60);
/// The longest question, in bytes.
const REQUEST: u64 = 16 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Question {
    pub user: String,
    pub password: Secret,
    /// Where they log in from, for the host's own records.
    pub from: String,
}

impl Question {
    pub fn read(from: impl Read) -> Result<Question> {
        let mut line = String::new();
        BufReader::new(from.take(REQUEST)).read_line(&mut line).context("no question")?;
        // (the error could have parts of it)
        serde_json::from_str(&line).map_err(|_| anyhow::anyhow!("not a question vmpire-login knows"))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Answer {
    /// The right password, and the account may log in.
    Yes,
    /// Wrong, or no such user.
    Wrong,
    /// The right password, but the host does not let this account in now.
    Refused,
    /// The right password, but it must be changed first.
    Expired,
    /// It could not be found out.
    Failed(String),
}

impl Answer {
    /// What to tell someone who cannot log in.
    pub fn message(&self) -> &str {
        match self {
            Answer::Yes => "",
            Answer::Wrong => "Wrong user name or password.",
            Answer::Refused => "The host does not let this account log in. Ask its administrator.",
            Answer::Expired => "This password has expired. Change it first where you normally do, then log in here.",
            Answer::Failed(_) => "The host's login system does not answer. Try again in a while.",
        }
    }
}

/// How the web service asks.
#[derive(Debug, Clone)]
pub struct HostLogins {
    /// They are turned on.
    pub on: bool,
    pub socket: PathBuf,
}

impl HostLogins {
    pub fn ask(&self, user: &str, password: &str, from: &str) -> Answer {
        if !self.on {
            return Answer::Failed("host logins are turned off".into());
        }
        let r = (|| {
            let mut s = UnixStream::connect(&self.socket).context("cannot reach vmpire-login (systemctl enable --now vmpire-login.socket)")?;
            s.set_read_timeout(Some(LIMIT))?;
            let mut line = serde_json::to_string(&Question { user: user.into(), password: Secret(password.into()), from: from.into() })?;
            line.push('\n');
            s.write_all(line.as_bytes())?;
            let mut line = String::new();
            BufReader::new(s.take(REQUEST)).read_line(&mut line).context("vmpire-login does not answer")?;
            serde_json::from_str(&line).context("vmpire-login stopped without an answer; see: journalctl -t vmpire-login")
        })();
        r.unwrap_or_else(|e: anyhow::Error| Answer::Failed(format!("{e:#}")))
    }
}

/// The name of a PAM service, which is a file in /etc/pam.d.
pub fn valid_service(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.starts_with(|c: char| c.is_ascii_alphanumeric()) && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_".contains(c))
}

/// PAM falls back to rules of its own for a service it has no file for.
pub fn check_service(s: &str) -> Result<()> {
    if !valid_service(s) || !["/etc/pam.d", "/usr/lib/pam.d"].iter().any(|d| Path::new(d).join(s).is_file()) {
        bail!("there is no PAM service {s} (/etc/pam.d/{s})");
    }
    Ok(())
}

/// The host's user of that name: their numeric id; None if it has none.
pub fn uid(name: &str) -> Option<u32> {
    let name = std::ffi::CString::new(name).ok()?;
    let mut buf = vec![0 as std::ffi::c_char; 64 * 1024];
    // SAFETY: all pointers are to local values that outlive the call, and
    // only the number is read, which is in pw itself.
    unsafe {
        let mut pw: libc::passwd = std::mem::zeroed();
        let mut found = std::ptr::null_mut();
        let r = libc::getpwnam_r(name.as_ptr(), &mut pw, buf.as_mut_ptr(), buf.len(), &mut found);
        (r == 0 && !found.is_null()).then_some(pw.pw_uid)
    }
}

/// The name of the host's user with that number.
pub fn name(uid: u32) -> Option<String> {
    let mut buf = vec![0 as std::ffi::c_char; 64 * 1024];
    // SAFETY: as in uid(); the name is in buf, and copied before that goes.
    unsafe {
        let mut pw: libc::passwd = std::mem::zeroed();
        let mut found = std::ptr::null_mut();
        let r = libc::getpwuid_r(uid, &mut pw, buf.as_mut_ptr(), buf.len(), &mut found);
        (r == 0 && !found.is_null() && !pw.pw_name.is_null()).then(|| std::ffi::CStr::from_ptr(pw.pw_name).to_string_lossy().into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn questions() {
        let q = Question { user: "a12b345@student.example.org".into(), password: Secret("pass\"word\n".into()), from: "10.0.0.1".into() };
        let t = serde_json::to_string(&q).unwrap() + "\n";
        assert_eq!(t.lines().count(), 1);
        assert_eq!(Question::read(t.as_bytes()).unwrap(), q);
        assert!(!format!("{q:?}").contains("pass\\"), "not shown");
        let e = Question::read(&b"{\"user\":\"x\",\"password\":\"hunter2\"}\n"[..]).unwrap_err();
        assert!(!format!("{e:#}").contains("hunter2"));
        assert!(valid_service("vmpire") && valid_service("password-auth"));
        for s in ["", "../shadow", "a/b", "-x", "a b"] {
            assert!(check_service(s).is_err(), "{s}");
        }
        assert_eq!((uid("root"), uid("no such user here")), (Some(0), None));
        assert_eq!((name(0).as_deref(), name(u32::MAX - 7)), (Some("root"), None));
        let off = HostLogins { on: false, socket: "/nonexistent".into() };
        assert!(matches!(off.ask("a", "b", "c"), Answer::Failed(_)));
        assert!(matches!(HostLogins { on: true, ..off }.ask("a", "b", "c"), Answer::Failed(_)));
    }

    /// The other side stops without an answer, or answers.
    #[test]
    fn answers() {
        let dir = std::env::temp_dir().join(format!("vmpire-login-test-{}", std::process::id()));
        let l = std::os::unix::net::UnixListener::bind(&dir).unwrap();
        let t = std::thread::spawn(move || {
            for a in [None, Some("\"expired\"\n"), Some("{\"failed\":\"x\"}\n")] {
                let (mut s, _) = l.accept().unwrap();
                assert_eq!(Question::read(&s).unwrap().password.0, "pw");
                if let Some(a) = a {
                    s.write_all(a.as_bytes()).unwrap();
                }
            }
        });
        let h = HostLogins { on: true, socket: dir.clone() };
        assert!(matches!(h.ask("u", "pw", "c"), Answer::Failed(_)));
        assert_eq!(h.ask("u", "pw", "c"), Answer::Expired);
        assert_eq!(h.ask("u", "pw", "c"), Answer::Failed("x".into()));
        t.join().unwrap();
        std::fs::remove_file(dir).unwrap();
    }
}
