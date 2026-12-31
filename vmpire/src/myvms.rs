//! "my-vms": someone logged in to the host, such as over SSH, lists their
//! own VMs with the way in to each. The command asks vmpired on a socket
//! that everyone on the host may use. Who is asking, vmpired learns from the
//! kernel, not from the command. The answer has no passwords, and is only
//! ever about the VMpire account that belongs to that user of the host: one
//! that logs in with the host's password. (An account of the same name with
//! a VMpire password may be another person's.)

use crate::accounts::{self, Level, User};
use crate::hv::{Hypervisor, VmState};
use crate::{access, customize, host, pools};
use anyhow::{Context, Result};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

pub const SOCKET: &str = "/run/vmpire/my-vms.sock";
/// The longest question, in bytes.
const REQUEST: u64 = 1024;
const LIMIT: Duration = Duration::from_secs(5);
/// How long guest agents are asked for addresses, all together.
const AGENTS: Duration = Duration::from_secs(6);
/// Questions at a time: of everyone, and of one user.
const AT_ONCE: usize = 32;
const EACH: usize = 4;

/// Whom the ssh commands log in as.
#[derive(Debug, Clone, PartialEq)]
pub enum LoginAs {
    /// The person's own name.
    Own,
    User(String),
}

impl LoginAs {
    pub fn parse(s: &str) -> Option<LoginAs> {
        match s {
            "own" => Some(LoginAs::Own),
            s if customize::valid_user(s) => Some(LoginAs::User(s.into())),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Question {
    /// Another user of the host, to see what they see: only root may ask.
    pub user: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Vm {
    pub name: String,
    pub state: String,
    pub running: bool,
    pub address: Option<String>,
    /// Whom to log in as, if that is known.
    pub user: Option<String>,
    pub windows: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Answer {
    /// The VMs, and the administrator's line of text.
    Vms(Vec<Vm>, Option<String>),
    /// This user of the host has no VMpire account that belongs to them.
    NoAccount(String),
    Failed(String),
}

/// What the service needs to answer.
pub struct Desk {
    pub db: Arc<Mutex<Connection>>,
    pub hv: Arc<Hypervisor>,
    pub text: Option<String>,
    pub login_as: Option<LoginAs>,
}

/// The account of the host's user with this name and number.
fn account(db: &Mutex<Connection>, name: &str, uid: u32) -> Option<User> {
    // (Samba's winbind writes them DOMAIN\name)
    let names = [Some(name), name.split_once('\\').map(|n| n.1)];
    names.into_iter().flatten().find_map(|n| {
        let u = accounts::who(&db.lock().unwrap_or_else(|p| p.into_inner()), n)?;
        // the host has the last word on whose account that is
        (u.host && uid != 0 && host::uid(&u.username) == Some(uid)).then_some(u)
    })
}

impl Desk {
    fn answer(&self, uid: u32, q: &Question) -> Answer {
        self.find(uid, q).unwrap_or_else(|e| {
            eprintln!("vmpired: my-vms: {e:#}");
            Answer::Failed("VMpire could not find out; its administrator can see why with: journalctl -u vmpired".into())
        })
    }

    fn find(&self, uid: u32, q: &Question) -> Result<Answer> {
        let (name, uid) = match &q.user {
            None => (host::name(uid), Some(uid)),
            Some(_) if uid != 0 => return Ok(Answer::Failed("only root may ask about someone else".into())),
            Some(n) => (Some(n.clone()), host::uid(n)),
        };
        let (Some(name), Some(uid)) = (name, uid) else { return Ok(Answer::Failed("this host has no such user".into())) };
        match account(&self.db, &name, uid) {
            Some(u) => Ok(Answer::Vms(self.vms(u)?, self.text.clone())),
            None => Ok(Answer::NoAccount(name)),
        }
    }

    fn vms(&self, mut user: User) -> Result<Vec<Vm>> {
        // (administrators have a role on every VM: only what is theirs by name)
        user.level = Level::User;
        let own = customize::guest_name(&user.username).ok();
        let all = self.hv.list()?;
        let mine: Vec<_> = {
            let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
            let login = |uuid: &str| match &self.login_as {
                Some(LoginAs::Own) => own.clone(),
                Some(LoginAs::User(u)) => Some(u.clone()),
                None => {
                    let pool = || Some(pools::get(&db, &pools::of_vm(&db, uuid).ok()??.0).ok()?.id);
                    let s = customize::of_vm(&db, uuid).ok().flatten().or_else(|| customize::of_pool(&db, pool()?).ok()?);
                    s.filter(|s| s.needs_user()).map(|s| s.user)
                }
            };
            all.into_iter().filter(|v| access::role(&db, &user, &v.uuid).is_some()).map(|v| (login(&v.uuid), v)).collect()
        };
        let until = Instant::now() + AGENTS;
        let vms = mine.into_iter().map(|(user, v)| {
            let running = v.state == VmState::Running;
            Vm {
                address: running.then(|| self.hv.address(&v.uuid, Instant::now() < until).ok().flatten()).flatten().map(|a| a.to_string()),
                windows: self.hv.os_kind(&v.uuid).is_ok_and(|k| k.starts_with("windows")),
                state: v.state.label().into(),
                name: v.name,
                running,
                user,
            }
        });
        Ok(vms.collect())
    }

    async fn serve(self: Arc<Self>, mut s: UnixStream, uid: u32) -> Result<()> {
        let mut line = String::new();
        let (r, mut w) = s.split();
        tokio::time::timeout(LIMIT, BufReader::new(r.take(REQUEST)).read_line(&mut line)).await??;
        let a = match serde_json::from_str::<Question>(&line) {
            Ok(q) => tokio::task::spawn_blocking(move || self.answer(uid, &q)).await?,
            Err(_) => Answer::Failed("vmpired does not know this question; are my-vms and vmpired of the same version?".into()),
        };
        tokio::time::timeout(LIMIT, w.write_all((serde_json::to_string(&a)? + "\n").as_bytes())).await??;
        Ok(())
    }

    /// Answers on the socket, from now on. Everyone on the host may ask.
    pub fn listen(self, path: &Path) -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        // (left by a vmpired that was killed)
        let _ = std::fs::remove_file(path);
        let l = UnixListener::bind(path).with_context(|| format!("cannot listen on {}", path.display()))?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o666))?;
        let desk = Arc::new(self);
        let asking: Arc<Mutex<HashMap<u32, usize>>> = Default::default();
        tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = l.accept().await else {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    continue;
                };
                let Ok(uid) = s.peer_cred().map(|c| c.uid()) else { continue };
                let free = {
                    let mut a = asking.lock().unwrap_or_else(|p| p.into_inner());
                    let free = a.values().sum::<usize>() < AT_ONCE && a.get(&uid).is_none_or(|n| *n < EACH);
                    if free {
                        *a.entry(uid).or_default() += 1;
                    }
                    free
                };
                if !free {
                    let a = serde_json::to_string(&Answer::Failed("VMpire is busy; try again in a moment".into())).unwrap_or_default();
                    let _ = s.try_write((a + "\n").as_bytes());
                    let _ = s.shutdown().await;
                    continue;
                }
                let (desk, asking) = (desk.clone(), asking.clone());
                tokio::spawn(async move {
                    // (someone who hangs up early is no news)
                    let _ = desk.serve(s, uid).await;
                    let mut a = asking.lock().unwrap_or_else(|p| p.into_inner());
                    if let Some(n) = a.get_mut(&uid) {
                        *n -= 1;
                        if *n == 0 {
                            a.remove(&uid);
                        }
                    }
                });
            }
        });
        Ok(())
    }
}

/// The command's side: asks, and waits for the answer.
pub fn ask(socket: &Path, q: &Question) -> Result<Answer> {
    use std::io::{BufRead, Read, Write};
    let mut s = std::os::unix::net::UnixStream::connect(socket).context("VMpire is not running on this host, or does not offer this")?;
    s.set_read_timeout(Some(Duration::from_secs(30)))?;
    s.write_all((serde_json::to_string(q)? + "\n").as_bytes())?;
    let mut line = String::new();
    std::io::BufReader::new(s.take(4 << 20)).read_line(&mut line).context("VMpire does not answer")?;
    serde_json::from_str(&line).context("VMpire stopped without an answer")
}

/// What the command prints for these VMs. `known` has the names that this
/// host finds the VMs by.
pub fn show(vms: &[Vm], text: Option<&str>, known: &[String]) -> String {
    // (nothing in a name is to reach a terminal as a command)
    let plain = |s: &str| s.chars().filter(|c| !c.is_control()).collect::<String>();
    let mut rows = vec![["VM".to_string(), "STATE".into(), "ADDRESS".into(), "CONNECT WITH".into()]];
    for v in vms {
        let address = v.address.as_deref().map(plain);
        let ssh = address.as_ref().filter(|_| !v.windows).map(|a| {
            let at = if known.contains(&v.name) { plain(&v.name) } else { a.clone() };
            format!("ssh {}{at}", v.user.as_ref().map(|u| format!("{}@", plain(u))).unwrap_or_default())
        });
        rows.push([plain(&v.name), plain(&v.state), address.unwrap_or_else(|| if v.running { "not known" } else { "-" }.into()), ssh.unwrap_or_default()]);
    }
    let width = |i: usize| rows.iter().map(|r| r[i].chars().count()).max().unwrap_or(0);
    let (a, b, c) = (width(0), width(1), width(2));
    let mut out = String::new();
    if vms.is_empty() {
        out += "You have no VMs on this host.\n";
    } else {
        for r in &rows {
            out += format!("{:a$}  {:b$}  {:c$}  {}", r[0], r[1], r[2], r[3]).trim_end();
            out.push('\n');
        }
    }
    if let Some(t) = text {
        out += &format!("\n{}\n", plain(t));
    }
    out
}

/// The names of these VMs that this host finds them by, as it does with
/// libvirt's module for it (libvirt-nss). Nobody waits long for a name
/// server that does not answer.
pub fn known_names(vms: &[Vm]) -> Vec<String> {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut n = 0;
    for v in vms.iter().filter(|v| !v.windows) {
        let Some(Ok(a)) = v.address.as_ref().map(|a| a.parse::<std::net::IpAddr>()) else { continue };
        // (as a name for ssh, not one of its options)
        if v.name.starts_with('-') || !v.name.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c)) {
            continue;
        }
        let (tx, name) = (tx.clone(), v.name.clone());
        n += 1;
        std::thread::spawn(move || {
            use std::net::ToSocketAddrs;
            let found = (name.as_str(), 22).to_socket_addrs().is_ok_and(|mut f| f.any(|f| f.ip() == a));
            let _ = tx.send(found.then_some(name));
        });
    }
    let until = Instant::now() + Duration::from_secs(2);
    let answers = (0..n).map_while(|_| rx.recv_timeout(until.saturating_duration_since(Instant::now())).ok());
    answers.flatten().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vm(name: &str, address: Option<&str>) -> Vm {
        Vm { name: name.into(), state: "running".into(), running: true, address: address.map(Into::into), user: Some("root".into()), windows: false }
    }

    #[test]
    fn shown() {
        let off = Vm { running: false, state: "shut off".into(), ..vm("b", None) };
        let win = Vm { windows: true, ..vm("w", Some("10.0.0.9")) };
        let vms = [vm("kvm-101", Some("10.0.0.5")), off, win, Vm { user: None, ..vm("x\x1b[2J", Some("10.0.0.6")) }, vm("n", None)];
        let t = show(&vms, Some("Ask\x07 in room 3"), &["kvm-101".into()]);
        let l: Vec<_> = t.lines().collect();
        assert_eq!(l[0], "VM       STATE     ADDRESS    CONNECT WITH");
        assert_eq!(l[1], "kvm-101  running   10.0.0.5   ssh root@kvm-101");
        assert_eq!(l[2], "b        shut off  -");
        assert_eq!(l[3], "w        running   10.0.0.9");
        assert_eq!(l[4], "x[2J     running   10.0.0.6   ssh 10.0.0.6");
        assert_eq!(l[5], "n        running   not known");
        assert_eq!(l[7], "Ask in room 3");
        assert!(show(&vms[..1], None, &[]).contains("ssh root@10.0.0.5"));
        assert!(show(&[], None, &[]).starts_with("You have no VMs"));
        assert_eq!(known_names(&[vm("localhost", Some("127.0.0.1")), vm("-x", Some("127.0.0.1")), vm("localhost", None)]), ["localhost"]);
    }

    /// Someone sees their own VMs, by what the host says of who they are.
    #[test]
    fn whose() {
        // SAFETY: only reads the number.
        let me = unsafe { libc::getuid() };
        let db = crate::db::open_memory().unwrap();
        let desk = Desk { db: Arc::new(Mutex::new(db)), hv: Arc::new(Hypervisor::new("test:///default")), text: Some("hi".into()), login_as: Some(LoginAs::User("root".into())) };
        let vm = desk.hv.list().unwrap().remove(0);
        let ask = |uid, user: Option<&str>| desk.answer(uid, &Question { user: user.map(Into::into) });
        // "daemon" is a user of every host, not root
        let daemon = host::uid("daemon").unwrap();
        assert_eq!(ask(daemon, None), Answer::NoAccount("daemon".into()));
        let lock = || desk.db.lock().unwrap();
        // the same name, with a VMpire password: perhaps someone else
        accounts::add_user(&lock(), "daemon", "a long password", Level::User, false).unwrap();
        lock().execute("INSERT INTO vm_access (vm_uuid, user_id, role, granted_at) SELECT lower(?1), id, 'use', 0 FROM users", [&vm.uuid]).unwrap();
        assert_eq!(ask(daemon, None), Answer::NoAccount("daemon".into()));
        accounts::set_host_login(&lock(), "daemon", true).unwrap();
        let Answer::Vms(v, t) = ask(daemon, None) else { panic!("no VMs") };
        assert_eq!((v.len(), v[0].name.as_str(), v[0].user.as_deref(), t.as_deref()), (1, vm.name.as_str(), Some("root"), Some("hi")));
        assert_eq!(ask(0, Some("daemon")), ask(daemon, None));
        // nobody else sees them, or asks for another
        assert!(matches!(ask(daemon, Some("root")), Answer::Failed(_)));
        assert!(matches!(ask(0, None), Answer::NoAccount(_)));
        assert!(matches!(ask(0, Some("no such user here")), Answer::Failed(_)));
        if me != 0 && me != daemon {
            assert!(matches!(ask(me, None), Answer::NoAccount(_)));
        }
        // an administrator: only VMs given to them
        lock().execute("UPDATE users SET level = 'admin'", []).unwrap();
        lock().execute("DELETE FROM vm_access", []).unwrap();
        assert_eq!(ask(daemon, None), Answer::Vms(vec![], Some("hi".into())));
    }

    /// Over the socket: the kernel says who is asking.
    #[tokio::test(flavor = "multi_thread")]
    async fn socket() {
        let path = std::env::temp_dir().join(format!("vmpire-my-vms-test-{}", std::process::id()));
        let db = crate::db::open_memory().unwrap();
        let desk = Desk { db: Arc::new(Mutex::new(db)), hv: Arc::new(Hypervisor::new("test:///default")), text: None, login_as: None };
        desk.listen(&path).unwrap();
        // SAFETY: only reads the number.
        let me = host::name(unsafe { libc::getuid() });
        let p = path.clone();
        let (a, bad) = tokio::task::spawn_blocking(move || {
            use std::io::{Read, Write};
            let a = ask(&p, &Question::default()).unwrap();
            let mut s = std::os::unix::net::UnixStream::connect(&p).unwrap();
            s.write_all(b"{\"uid\":0}\n").unwrap();
            let mut t = String::new();
            s.read_to_string(&mut t).unwrap();
            (a, t)
        })
        .await
        .unwrap();
        match me {
            Some(n) => assert_eq!(a, Answer::NoAccount(n)),
            None => assert!(matches!(a, Answer::Failed(_))),
        }
        assert!(bad.contains("Failed"), "{bad}");
        std::fs::remove_file(path).unwrap();
    }
}
