//! Who is logged in: inside the VMs, as their guest agents tell, and on
//! the host, as systemd-logind does. Asking every guest takes a while, so it
//! is done at most once a minute, and only while someone is looking.

use crate::db::now;
use crate::hv::{Hypervisor, VmState};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct GuestUsers {
    pub uuid: String,
    pub vm: String,
    pub users: Vec<String>,
}

/// One user's logins on the host from one place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostLogin {
    pub user: String,
    pub how: String,
    pub since: i64,
    pub times: usize,
}

#[derive(Debug, Clone, Default)]
pub struct Seen {
    /// 0: not asked yet.
    pub at: i64,
    pub guests: Vec<GuestUsers>,
    pub host: Vec<HostLogin>,
}

/// What was seen, and when someone last looked.
#[derive(Default)]
pub struct People(Mutex<(Seen, i64)>);

const KEPT: i64 = 60;

impl People {
    /// What was last seen; has it looked at again, if it is old.
    pub fn look(&self) -> Seen {
        let mut g = self.0.lock().unwrap_or_else(|p| p.into_inner());
        g.1 = now();
        g.0.clone()
    }
}

pub fn start(p: Arc<People>, uri: String) {
    std::thread::spawn(move || {
        let hv = Hypervisor::new(&uri);
        loop {
            std::thread::sleep(Duration::from_secs(1));
            let wanted = {
                let g = p.0.lock().unwrap_or_else(|p| p.into_inner());
                now() - g.1 < 30 && now() - g.0.at >= KEPT
            };
            if wanted {
                let seen = Seen { guests: guests(&hv), host: host(), at: now() };
                p.0.lock().unwrap_or_else(|p| p.into_inner()).0 = seen;
            }
        }
    });
}

fn guests(hv: &Hypervisor) -> Vec<GuestUsers> {
    let running = hv.list().unwrap_or_default().into_iter().filter(|v| v.state == VmState::Running);
    running
        .filter_map(|v| {
            let users = hv.guest(&v.uuid).ok()?.users;
            (!users.is_empty()).then_some(GuestUsers { uuid: v.uuid, vm: v.name, users })
        })
        .collect()
}

fn loginctl(args: &[&str]) -> String {
    let out = Command::new("loginctl").args(args).output();
    out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
}

fn host() -> Vec<HostLogin> {
    let up = std::fs::read_to_string("/proc/uptime").ok().and_then(|u| u.split('.').next()?.parse::<i64>().ok()).unwrap_or(0);
    let booted = now() - up;
    let list = loginctl(&["list-sessions", "--no-legend", "--no-pager"]);
    let ids = list.lines().filter_map(|l| l.split_whitespace().next()).take(100);
    // (one at a time: a session that has just ended would hide the rest)
    let each = ids.map(|id| {
        loginctl(&["show-session", id, "-p", "Name", "-p", "Class", "-p", "Type", "-p", "TTY", "-p", "Service", "-p", "RemoteHost", "-p", "TimestampMonotonic"])
    });
    fold(each.filter_map(|s| login(&s, booted)))
}

/// A person's session, from loginctl's properties.
fn login(s: &str, booted: i64) -> Option<HostLogin> {
    let get = |k: &str| s.lines().find_map(|l| l.strip_prefix(k)?.strip_prefix('=')).unwrap_or("");
    // (not login screens, or the managers systemd runs for each user)
    if get("Class") != "user" {
        return None;
    }
    let how = match (get("Service"), get("RemoteHost"), get("Type")) {
        ("sshd", "", _) => "SSH".into(),
        ("sshd", from, _) => format!("SSH from {from}"),
        (_, from, _) if !from.is_empty() => format!("from {from}"),
        (_, _, "x11" | "wayland" | "mir") => "desktop".into(),
        (_, _, "tty") => format!("text console {}", get("TTY")),
        (service, _, _) => service.to_string(),
    };
    let since = booted + get("TimestampMonotonic").parse::<i64>().unwrap_or(0) / 1_000_000;
    Some(HostLogin { user: get("Name").into(), how, since, times: 1 })
}

fn fold(all: impl Iterator<Item = HostLogin>) -> Vec<HostLogin> {
    let mut out: Vec<HostLogin> = Vec::new();
    for l in all {
        match out.iter_mut().find(|o| o.user == l.user && o.how == l.how) {
            Some(o) => {
                o.times += 1;
                o.since = o.since.min(l.since);
            }
            None => out.push(l),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_logins() {
        let s = "Name=scott\nTimestampMonotonic=15662997\nTTY=pts/0\nRemoteHost=192.0.2.3\nService=sshd\nType=tty\nClass=user\n";
        let a = login(s, 1000).unwrap();
        assert_eq!((a.how.as_str(), a.since), ("SSH from 192.0.2.3", 1015));
        assert!(login(&s.replace("Class=user", "Class=greeter"), 0).is_none());
        let b = login(&s.replace("15662997", "99000000"), 1000).unwrap();
        assert_eq!(fold([b, a].into_iter()), [HostLogin { user: "scott".into(), how: "SSH from 192.0.2.3".into(), since: 1015, times: 2 }]);
        assert_eq!(login("Name=a\nType=wayland\nService=sddm\nClass=user", 0).unwrap().how, "desktop");
    }
}
