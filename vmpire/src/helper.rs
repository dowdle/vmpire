//! The helper service: what needs rights to the VMs' disks, which the web
//! service does not have. It is a separate program (vmpire-helper) that
//! systemd starts as root when the web service connects to its socket, and
//! that ends when it has nothing to do.
//!
//! It takes only requests from the list below, naming images by libvirt
//! pool and volume: never a path, a command or a script. The tools it runs
//! (virt-sysprep) open disks whose contents a VM's user decides, so they
//! run as an account of their own without rights, vmpire-tools, which owns
//! just the images being worked on for as long as that takes.

use crate::cloudinit;
use crate::customize::{self, Settings};
use crate::export::{self, Format};
use crate::grow;
use crate::images::{self, Info};
use crate::hv::{Hypervisor, err, summary};
use crate::storage::{is_images_pool, is_templates_pool};
use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use virt::sys;

pub const SOCKET: &str = "/run/vmpire-helper.sock";
/// The account the tools run as.
const TOOLS_USER: &str = "vmpire-tools";
const SYSPREP: &str = "/usr/bin/virt-sysprep";
const CUSTOMIZE: &str = "/usr/bin/virt-customize";
const QEMU_IMG: &str = "/usr/bin/qemu-img";
const SPARSIFY: &str = "/usr/bin/virt-sparsify";
const GUESTFISH: &str = "/usr/bin/guestfish";
/// What the tools' small VM is made from: lists of packages of the host's.
const APPLIANCE: &str = "/usr/lib64/guestfs/supermin.d";
/// A tool that takes longer than this is stopped.
const LIMIT: Duration = Duration::from_secs(30 * 60);
/// The same for what must rather not be stopped halfway: a file system
/// being checked and grown. (Less than `ask` waits.)
const LONG_LIMIT: Duration = Duration::from_secs(75 * 60);
/// The service ends after this long without a request.
const IDLE: Duration = Duration::from_secs(120);
/// The longest request, in bytes.
const REQUEST: u64 = 512 * 1024;

/// An image in a libvirt storage pool.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Image {
    pub pool: String,
    pub volume: String,
}

/// What generalizing leaves alone, if asked to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Keep {
    /// Users' .ssh folders.
    Ssh,
    /// NetworkManager's stored connections.
    Network,
    /// Users' cron and at jobs.
    Jobs,
}

impl Keep {
    pub const ALL: [Keep; 3] = [Keep::Ssh, Keep::Network, Keep::Jobs];

    /// The form's field.
    pub fn slug(self) -> &'static str {
        match self {
            Keep::Ssh => "keep_ssh",
            Keep::Network => "keep_network",
            Keep::Jobs => "keep_jobs",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Keep::Ssh => "users' .ssh folders",
            Keep::Network => "network connections",
            Keep::Jobs => "users' cron jobs",
        }
    }
    /// virt-sysprep's name for removing it.
    fn operation(self) -> &'static str {
        match self {
            Keep::Ssh => "ssh-userdir",
            Keep::Network => "net-nmconn",
            Keep::Jobs => "cron-spool",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub enum Request {
    /// Clears a new template's identity. Its images, in the order of the
    /// VM's disks: complete ones, which nothing uses yet.
    Generalize { images: Vec<Image>, keep: Vec<Keep> },
    /// Puts settings on the disks of a shut-off VM. `first`: it has never
    /// started (it is new, or was reset): a VM made from a cloud image then
    /// gets its cloud-init seed.
    Customize {
        vm: String,
        settings: Box<Settings>,
        password: Option<Secret>,
        #[serde(default)]
        person: Option<customize::Person>,
        #[serde(default)]
        first: bool,
    },
    /// Says what a staged image (in the ISO folder) is: images::Info.
    Inspect { staged: String },
    /// Converts a staged image into a new template's image, which is empty;
    /// with `cloud_init`, tells cloud-init in it where its settings are.
    Import { staged: String, into: Image, cloud_init: bool },
    /// Gives what the guest has freed on a disk (such as vda) of a shut-off
    /// VM back to the host.
    Compact { vm: String, disk: String },
    /// Makes the last partition of a shut-off VM's disk, and its file
    /// system, fill the disk. The answer says what grew.
    GrowPartition { vm: String, disk: String },
    /// Whether cloud-init in a shut-off VM's guest makes the partition and
    /// file system fill the disk at every start. The answer is "none" for a
    /// guest without cloud-init.
    SelfGrow { vm: String, on: bool },
    /// Converts a shut-off VM's disk into the empty file made for it, in
    /// this folder in the ISO folder. Tells how far it is, as "12%".
    Export { vm: String, disk: String, into: String, format: Format },
    /// Points every disk that is on a template's image to a copy of it,
    /// after making sure that it is one. Tells how far that is, as "12%".
    Repoint { from: Image, to: Image },
}

impl Request {
    /// For the journal: not what may be secret.
    fn label(&self) -> String {
        match self {
            Request::Generalize { images, keep } => format!("generalize {images:?}, keep {keep:?}"),
            Request::Customize { vm, settings, person, first, .. } => {
                let own = person.as_ref().map(|p| format!("; the user {}{}", p.name, if p.sudo { ", with sudo" } else { "" })).unwrap_or_default();
                format!("customize the VM {vm}{}: {}{own}", if *first { " (first start)" } else { "" }, settings.label())
            }
            Request::Compact { vm, disk } => format!("compact {disk} of the VM {vm}"),
            Request::GrowPartition { vm, disk } => format!("grow the last partition on {disk} of the VM {vm}"),
            Request::SelfGrow { vm, on } => format!("switch the guest's own growing {} in the VM {vm}", if *on { "on" } else { "off" }),
            Request::Export { vm, disk, into, format } => format!("export {disk} of the VM {vm} as {} into {into}", format.label()),
            Request::Repoint { from, to } => format!("point the disks on {from:?} to its copy {to:?}"),
            Request::Inspect { staged } => format!("look at the image {staged}"),
            Request::Import { staged, into, cloud_init } => format!("import the image {staged} as {into:?}{}", if *cloud_init { ", with cloud-init" } else { "" }),
        }
    }
}

/// A password: never shown, not even by {:?}.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Secret(pub String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("(secret)")
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Reply {
    Step(String),
    Done(String),
    Error(String),
}

// ---- the web service's side ----

/// How the web service reaches the helper.
#[derive(Debug, Clone)]
pub struct Helper {
    pub socket: PathBuf,
}

impl Helper {
    /// Why guests cannot be prepared on this host; None if they can.
    pub fn missing(&self) -> Option<&'static str> {
        if !Path::new(SYSPREP).exists() || !Path::new(CUSTOMIZE).exists() {
            return Some("install guestfs-tools on the host to have VMpire do it");
        }
        (!self.socket.exists()).then_some("VMpire's helper service is not running on the host: systemctl enable --now vmpire-helper.socket")
    }

    /// Has a request done, telling each step. Takes as long as it takes.
    pub fn ask(&self, r: &Request, mut step: impl FnMut(&str)) -> Result<String> {
        let mut s = UnixStream::connect(&self.socket).context("cannot reach VMpire's helper service (vmpire-helper.socket)")?;
        s.set_read_timeout(Some(LIMIT * 3))?;
        let mut line = serde_json::to_string(r)?;
        line.push('\n');
        s.write_all(line.as_bytes())?;
        for line in BufReader::new(s).lines() {
            match serde_json::from_str(&line.context("the helper service does not answer")?)? {
                Reply::Step(t) => step(&t),
                Reply::Done(t) => return Ok(t),
                Reply::Error(e) => bail!(e),
            }
        }
        bail!("the helper service stopped before it was done; see: journalctl -u vmpire-helper")
    }
}

// ---- the helper's side ----

/// What the helper works with.
pub struct Service {
    hv: Hypervisor,
    /// The account of the tools; None: this one (a development copy).
    tools: Option<(u32, u32)>,
    /// Who may ask, besides root.
    client: u32,
    /// One thing at a time: the tools take memory.
    turn: Mutex<()>,
    /// Exports and comparing images take long and little memory: they have a
    /// turn of their own.
    export_turn: Mutex<()>,
}

/// An account's user and group.
pub fn account(name: &str) -> Result<(u32, u32)> {
    let c = std::ffi::CString::new(name)?;
    // SAFETY: called before there are threads; the result is copied at once.
    let pw = unsafe { libc::getpwnam(c.as_ptr()) };
    if pw.is_null() {
        bail!("there is no {name} account");
    }
    Ok(unsafe { ((*pw).pw_uid, (*pw).pw_gid) })
}

impl Service {
    pub fn new(uri: &str) -> Result<Service> {
        let me = unsafe { libc::geteuid() };
        let (tools, client) = if me == 0 { (Some(account(TOOLS_USER)?), account(crate::service_user::SERVICE_USER)?.0) } else { (None, me) };
        if tools.is_some_and(|t| t.0 == 0 || t.0 == client) {
            bail!("the {TOOLS_USER} account must be one of its own");
        }
        // (what a helper that was killed left: systemd runs one at a time)
        if let Some(c) = std::env::var_os("CACHE_DIRECTORY") {
            for e in std::fs::read_dir(c).into_iter().flatten().flatten() {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
        Ok(Service { hv: Hypervisor::new(uri), tools, client, turn: Mutex::new(()), export_turn: Mutex::new(()) })
    }

    /// Serves until there has been nothing to do for a while.
    pub fn serve(self, listener: UnixListener, forever: bool) -> Result<()> {
        let me = std::sync::Arc::new(self);
        loop {
            let mut p = libc::pollfd { fd: listener.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            let wait = if forever { -1 } else { IDLE.as_millis() as i32 };
            let n = unsafe { libc::poll(&mut p, 1, wait) };
            if n < 0 {
                let e = std::io::Error::last_os_error();
                if e.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(e).context("waiting for requests");
            }
            // An upgrade replaced this program: what was asked is done, and
            // what is asked now waits for the new one, which systemd starts
            // as soon as this one is gone.
            if n > 0 && replaced() {
                while std::sync::Arc::strong_count(&me) > 1 {
                    std::thread::sleep(Duration::from_millis(200));
                }
                eprintln!("vmpire-helper: a new version was installed; it takes over");
                return Ok(());
            }
            if n == 0 {
                // (a request being served holds another reference)
                if std::sync::Arc::strong_count(&me) == 1 {
                    return Ok(());
                }
                continue;
            }
            let (s, _) = listener.accept()?;
            s.set_nonblocking(false)?;
            let me = me.clone();
            std::thread::spawn(move || me.answer(s));
        }
    }

    fn answer(&self, mut s: UnixStream) {
        let out = Mutex::new(s.try_clone().ok());
        // (the web service may have gone: the work is finished all the same)
        let tell = |r: &Reply| {
            if let (Some(o), Ok(t)) = (out.lock().unwrap_or_else(|p| p.into_inner()).as_mut(), serde_json::to_string(r)) {
                let _ = writeln!(o, "{t}");
            }
        };
        let r = self.request(&mut s).and_then(|r| {
            eprintln!("vmpire-helper: {}", r.label());
            self.run(&r, &|t| tell(&Reply::Step(t.into())))
        });
        tell(&match r {
            Ok(t) => {
                eprintln!("vmpire-helper: done: {t}");
                Reply::Done(t)
            }
            Err(e) => {
                eprintln!("vmpire-helper: failed: {e:#}");
                Reply::Error(format!("{e:#}"))
            }
        });
    }

    fn request(&self, s: &mut UnixStream) -> Result<Request> {
        let who = peer(s)?;
        if who != 0 && who != self.client {
            bail!("user {who} may not ask the helper service for anything");
        }
        s.set_read_timeout(Some(Duration::from_secs(10)))?;
        let mut line = String::new();
        BufReader::new(s.take(REQUEST)).read_line(&mut line).context("no request")?;
        serde_json::from_str(&line).context("not a request VMpire's helper knows")
    }

    fn run(&self, r: &Request, step: &dyn Fn(&str)) -> Result<String> {
        let turn = if matches!(r, Request::Export { .. } | Request::Repoint { .. }) { &self.export_turn } else { &self.turn };
        let _turn = turn.try_lock().or_else(|_| {
            step("waiting for other work to finish");
            turn.lock()
        }).unwrap_or_else(|p| p.into_inner());
        match r {
            Request::Generalize { images, keep } => self.generalize(images, keep, step),
            Request::Customize { vm, settings, password, person, first } => self.customize(vm, settings, password.as_ref(), person.as_ref(), *first, step),
            Request::Compact { vm, disk } => self.compact(vm, disk, step),
            Request::GrowPartition { vm, disk } => self.grow_partition(vm, disk, step),
            Request::SelfGrow { vm, on } => self.self_grow(vm, *on, step),
            Request::Export { vm, disk, into, format } => self.export(vm, disk, into, *format, step),
            Request::Repoint { from, to } => self.repoint(from, to, step),
            Request::Inspect { staged } => self.inspect(staged).and_then(|i| Ok(serde_json::to_string(&i)?)),
            Request::Import { staged, into, cloud_init } => self.import(staged, into, *cloud_init, step),
        }
    }

    fn generalize(&self, images: &[Image], keep: &[Keep], step: &dyn Fn(&str)) -> Result<String> {
        let paths = self.new_template_images(images)?;
        let work = Work::new(self.tools)?;
        let _lent = paths.iter().map(|p| Lent::new(p, self.tools)).collect::<Result<Vec<_>>>()?;
        let disks = |c: &mut Command| {
            for p in &paths {
                c.arg("-a").arg(p);
            }
        };
        // First what is added, then what is cleared: each tool would write
        // an identity of its own (a machine ID) into what it customizes.
        step("looking at the guest");
        let mut c = work.tool(CUSTOMIZE);
        c.args(["--no-selinux-relabel", "--format", "qcow2"]);
        disks(&mut c);
        c.args(["--run-command", NEW_SSH_KEYS]);
        // (VMs made from it may get larger disks, to be filled)
        c.arg("--run").arg(work.file("grow-again", cloudinit::GROW_AGAIN)?);
        if !keep.contains(&Keep::Network) {
            c.arg("--run").arg(work.file("dhcp", DHCP)?);
        }
        work.run(c, step)?;
        step("clearing its identity");
        let mut c = work.tool(SYSPREP);
        c.args(["--operations", &operations(keep), "--format", "qcow2"]);
        disks(&mut c);
        work.run(c, step)?;
        Ok("generalized".into())
    }

    fn customize(&self, vm: &str, s: &Settings, password: Option<&Secret>, person: Option<&customize::Person>, first: bool, step: &dyn Fn(&str)) -> Result<String> {
        s.check()?;
        if let Some(p) = password {
            customize::check_password(&p.0)?;
        }
        if let Some(p) = person {
            p.check()?;
        }
        if s.set_password != password.is_some() || (s.is_empty() && person.is_none()) {
            bail!("the settings are not complete");
        }
        let Images { paths, cloud_init, .. } = self.vm_images(vm, true)?;
        let seed = cloud_init && first;
        if seed {
            cloudinit::check(s, password.is_some())?;
            if person.is_some() {
                bail!("cloud-init makes the users in this VM; a user for each person needs a template without it");
            }
        }
        let work = Work::new(self.tools)?;
        let _lent = paths.iter().map(|p| Lent::new(p, self.tools)).collect::<Result<Vec<_>>>()?;
        step("setting up the guest");
        let mut c = work.tool(CUSTOMIZE);
        c.args(["--no-logfile", "--format", "qcow2"]);
        for p in &paths {
            c.arg("-a").arg(p);
        }
        // (a cloud image's user is made by cloud-init, later)
        if !seed {
            c.arg("--run").arg(work.file("check", &customize::checks(s))?);
        }
        if let Some(p) = person {
            c.arg("--run").arg(work.file("check-person", &p.checks(s))?);
            c.arg("--run").arg(work.file("make-person", &p.make())?);
        }
        if let Some(h) = &s.hostname {
            c.args(["--hostname", h]);
        }
        if let Some(z) = &s.timezone {
            c.args(["--timezone", z]);
        }
        let file = |name: &str, text: &str| -> Result<String> { Ok(work.file(name, text)?.display().to_string()) };
        let put = |c: &mut Command, name: &str, text: &str, to: &str, mode: &str| -> Result<()> {
            c.arg("--upload").arg(format!("{}:{to}", file(name, text)?));
            c.arg("--chown").arg(format!("0:0:{to}"));
            c.arg("--chmod").arg(format!("{mode}:{to}"));
            Ok(())
        };
        if cloud_init && (seed || s.hostname.is_some()) {
            // (cloud-init keeps /etc/hosts with meta-data's host name)
            c.args(["--mkdir", cloudinit::SEED]);
            put(&mut c, "meta-data", &cloudinit::meta_data(vm, s.hostname.as_deref()), &format!("{}/meta-data", cloudinit::SEED), "0644")?;
        }
        if seed {
            // (a new system fills its disk, whatever its template did)
            c.arg("--run").arg(work.file("grow-again", cloudinit::GROW_AGAIN)?);
            let hash = password.map(|p| cloudinit::hash(&p.0)).transpose()?;
            put(&mut c, "user-data", &cloudinit::user_data(s, hash.as_deref()), &format!("{}/user-data", cloudinit::SEED), "0600")?;
            c.arg("--run").arg(work.file("finish", &customize::finish(&Settings { hostname: s.hostname.clone(), ..Default::default() }))?);
            work.run(c, step)?;
            return Ok("set up; cloud-init does the rest at the first start".into());
        }
        if !s.ssh_keys.is_empty() {
            c.arg("--ssh-inject").arg(format!("{}:file:{}", s.user, file("keys", &(s.ssh_keys.join("\n") + "\n"))?));
        }
        if s.at_first_start() {
            c.args(["--mkdir", "/var/lib/vmpire"]);
            let mut put = |name: &str, text: &str| -> Result<()> {
                c.arg("--upload").arg(format!("{}:/var/lib/vmpire/{name}", file(name, text)?));
                Ok(())
            };
            put("unit", customize::FIRST_START_UNIT)?;
            put("first-start", customize::FIRST_START)?;
            if !s.packages.is_empty() {
                put("new-packages", &(s.packages.join("\n") + "\n"))?;
            }
            if let Some(t) = &s.script {
                put("script", &customize::script_text(t))?;
            }
        }
        c.arg("--run").arg(work.file("finish", &customize::finish(s))?);
        if let Some(p) = password {
            // (in a file: command lines can be seen by others)
            c.arg("--password").arg(format!("{}:file:{}", s.user, file("password", &format!("{}\n", p.0))?));
        }
        if let Some(p) = person {
            c.arg("--password").arg(format!("{}:file:{}", p.name, file("person-password", &format!("{}\n", p.password.0))?));
        }
        work.run(c, step)?;
        Ok("set up".into())
    }

    /// One disk of a shut-off VM, by its device name: which it is, and all.
    fn vm_disk(&self, vm: &str, disk: &str, linux: bool) -> Result<(usize, Images)> {
        let i = self.vm_images(vm, linux)?;
        if i.snapshots {
            bail!("the VM has snapshots; delete them first");
        }
        let n = i.targets.iter().position(|t| t == disk).ok_or_else(|| anyhow!("the VM has no disk {disk}"))?;
        Ok((n, i))
    }

    fn compact(&self, vm: &str, disk: &str, step: &dyn Fn(&str)) -> Result<String> {
        let (n, Images { paths, .. }) = self.vm_disk(vm, disk, false)?;
        let work = Work::new(self.tools)?;
        let _lent = Lent::new(&paths[n], self.tools)?;
        step("giving freed space back");
        // (in place: no copy is made, and a linked clone stays linked)
        let mut c = work.command(SPARSIFY);
        c.args(["--in-place", "--format", "qcow2", "--"]).arg(&paths[n]);
        work.run_for(LONG_LIMIT, c, step)?;
        Ok("compacted".into())
    }

    fn grow_partition(&self, vm: &str, disk: &str, step: &dyn Fn(&str)) -> Result<String> {
        let (n, Images { paths, .. }) = self.vm_disk(vm, disk, true)?;
        let work = Work::new(self.tools)?;
        let _lent = paths.iter().map(|p| Lent::new(p, self.tools)).collect::<Result<Vec<_>>>()?;
        // (all its disks: LVM may use several together)
        let fish = |mode: &str, steps: &grow::Steps| {
            let mut c = work.command(GUESTFISH);
            c.args([mode, "--format=qcow2"]);
            for p in &paths {
                c.arg("-a").arg(p);
            }
            c.arg("--").args(grow::arguments(steps));
            c
        };
        let device = grow::device(n)?;
        step("looking at the disk");
        let plan = grow::Layout::parse(&device, &work.capture(fish("--ro", &grow::look(&device)))?)?.plan()?;
        if let Some(b) = &plan.btrfs {
            let on = work.capture(fish("--ro", &vec![vec!["run".into()], vec!["btrfs-filesystem-show".into(), b.clone()]]))?;
            if on.lines().filter(|l| !l.trim().is_empty()).count() != 1 {
                bail!("its Btrfs file system is on more than one disk or partition");
            }
        }
        step("growing the partition");
        work.run_for(LONG_LIMIT, fish("--rw", &plan.steps), step)?;
        Ok(plan.what)
    }

    fn self_grow(&self, vm: &str, on: bool, step: &dyn Fn(&str)) -> Result<String> {
        let i = self.vm_images(vm, true)?;
        if i.snapshots {
            bail!("the VM has snapshots; delete them first");
        }
        let work = Work::new(self.tools)?;
        let _lent = i.paths.iter().map(|p| Lent::new(p, self.tools)).collect::<Result<Vec<_>>>()?;
        step("looking at the guest");
        let mut c = work.command(GUESTFISH);
        c.args(["--ro", "--format=qcow2"]);
        for p in &i.paths {
            c.arg("-a").arg(p);
        }
        c.args(["-i", "--", "is-dir", "/etc/cloud/cloud.cfg.d", ":", "is-file", cloudinit::NO_GROW_FILE, ":", "is-file", cloudinit::NO_REPART_FILE]);
        c.args([":", "glob-expand", "/etc/repart.d/*.conf", ":", "glob-expand", "/usr/lib/repart.d/*.conf"]);
        let said = work.capture(c)?;
        match growers(&said) {
            None => return Ok("none".into()),
            Some((grows, off)) if (on && !off) || (!on && !grows) => return Ok(if on { "on" } else { "off" }.into()),
            _ => {}
        }
        step("setting up the guest");
        let mut c = work.tool(CUSTOMIZE);
        c.args(["--no-logfile", "--format", "qcow2"]);
        for p in &i.paths {
            c.arg("-a").arg(p);
        }
        c.arg("--run").arg(work.file("grow", if on { cloudinit::GROW_AGAIN } else { cloudinit::NO_GROW })?);
        c.arg("--run").arg(work.file("finish", &customize::finish(&Settings::default()))?);
        work.run(c, step)?;
        Ok(if on { "on" } else { "off" }.into())
    }

    fn export(&self, vm: &str, disk: &str, into: &str, format: Format, step: &dyn Fn(&str)) -> Result<String> {
        if !export::valid_folder(into) {
            bail!("{into} is not a folder VMpire made for an export");
        }
        let (n, i) = self.vm_disk(vm, disk, false)?;
        let folder = self.isos()?.join(into);
        if !std::fs::symlink_metadata(&folder).is_ok_and(|m| m.is_dir()) {
            bail!("the folder for the export is gone");
        }
        let (from, to) = (&i.paths[n], folder.join(export::file_name(&i.name, disk, format)));
        let work = Work::new(self.tools)?;
        let _lent = (Lent::new(from, self.tools)?, Lent::new(&to, self.tools)?);
        step("measuring it");
        let mut c = work.command(QEMU_IMG);
        c.args(["measure", "--output=json", "-f", "qcow2", "-O", "qcow2", "-o", format.measured_as(), "--"]).arg(from);
        let (needs, free) = (images::measured(&work.capture(c)?)?, images::free_space(&folder)?);
        if needs + images::SPARE > free {
            bail!("it may take {}, and the ISO folder, where it is made, has {} free", crate::hv::size_label(needs), crate::hv::size_label(free));
        }
        let mut c = work.command(QEMU_IMG);
        c.args(["convert", "-p", "-f", "qcow2", "-O", format.slug()]);
        if let Some(o) = format.options() {
            c.args(["-o", o]);
        }
        c.arg("--").arg(from).arg(&to);
        work.run_for(LONG_LIMIT, c, step)?;
        Ok("exported".into())
    }

    fn repoint(&self, from: &Image, to: &Image, step: &dyn Fn(&str)) -> Result<String> {
        let (old, new) = self.hv.with(|c| {
            let look = |i: &Image| {
                if !is_templates_pool(&i.pool) {
                    bail!("{} is not one of VMpire's template stores", i.pool);
                }
                let v = c.lookup_storage_pool_by_name(&i.pool).and_then(|p| p.lookup_storage_vol_by_name(&i.volume)).map_err(|_| anyhow!("there is no template image {}", i.volume))?;
                let path = v.path().map_err(err)?;
                alone(&v.xml_desc(0).map_err(err)?).with_context(|| path.clone())?;
                Ok((path, v.info().map_err(err)?.capacity))
            };
            Ok((look(from)?, look(to)?))
        })?;
        let find = || self.hv.with(|c| crate::relink::linked(c, std::slice::from_ref(&old.0)));
        if find()?.disks.is_empty() {
            return Ok("nothing is linked to it".into());
        }
        if old.0 == new.0 || old.1 != new.1 {
            bail!("{} is not a copy of {}", new.0, old.0);
        }
        let work = Work::new(self.tools)?;
        step("comparing the images");
        let mut c = work.command(QEMU_IMG);
        c.args(["compare", "-p", "-f", "qcow2", "-F", "qcow2", "--", &old.0, &new.0]);
        work.run_for(LONG_LIMIT, c, step).with_context(|| format!("cannot make sure that {} is a copy of {}", new.0, old.0))?;
        // (the old one will be deleted: the copy must survive a power cut)
        std::fs::File::open(&new.0)?.sync_all()?;
        // Looked at again, as that took a while, and with no other tool at
        // work on the disks.
        let _turn = self.turn.lock().unwrap_or_else(|p| p.into_inner());
        let disks = find()?.disks;
        step("pointing the disks to the copy");
        for d in &disks {
            let lent = Lent::new(d, self.tools)?;
            let mut c = work.command(QEMU_IMG);
            c.args(["rebase", "-u", "-f", "qcow2", "-F", "qcow2", "-b", &new.0, "--"]).arg(d);
            work.run(c, step).with_context(|| format!("cannot change {}", d.display()))?;
            lent.file.sync_all()?;
        }
        // (libvirt remembers what they were on)
        self.hv.with(|c| {
            for p in crate::storage::known_pools(c)?.iter().filter(|p| p.active && is_images_pool(&p.name)) {
                p.pool.refresh(0).map_err(err)?;
            }
            Ok(())
        })?;
        Ok(format!("pointed {} disks to the copy", disks.len()))
    }

    /// A staged image: a plain file in the ISO folder, by the name VMpire
    /// gives them.
    fn staged(&self, name: &str) -> Result<PathBuf> {
        if !images::valid_staged(name) {
            bail!("{name} is not an image VMpire has been given");
        }
        Ok(self.isos()?.join(name))
    }

    /// The ISO folder.
    fn isos(&self) -> Result<PathBuf> {
        self.hv.with(|c| {
            let x = c.lookup_storage_pool_by_name(crate::hv::ISO_POOL).and_then(|p| p.xml_desc(0)).map_err(err)?;
            let d = roxmltree::Document::parse(&x)?;
            d.descendants()
                .find(|n| n.has_tag_name("target"))
                .and_then(|t| t.children().find(|n| n.has_tag_name("path")))
                .and_then(|p| p.text())
                .map(PathBuf::from)
                .ok_or_else(|| anyhow!("the ISO folder has no path"))
        })
    }

    /// What a staged image is, checked: see images::check_info.
    fn look(&self, work: &Work, file: &Path) -> Result<Info> {
        let f = file.to_str().ok_or_else(|| anyhow!("unusable file name"))?;
        let mut c = work.command(QEMU_IMG);
        c.args(["info", "--output=json", "--", f]);
        let (format, virtual_size) = images::check_info(&work.capture(c)?, f)?;
        if format == "raw" {
            let mut head = Vec::new();
            std::fs::File::open(file)?.take(0x8010).read_to_end(&mut head)?;
            if let Some(what) = images::not_a_disk(&head) {
                bail!("it is not a disk image but {what}");
            }
        }
        let mut c = work.command(QEMU_IMG);
        c.args(["measure", "--output=json", "-f", &format, "-O", "qcow2", "--", f]);
        let required = images::measured(&work.capture(c)?)?;
        Ok(Info { format, virtual_size, required })
    }

    fn inspect(&self, staged: &str) -> Result<Info> {
        let file = self.staged(staged)?;
        let work = Work::new(self.tools)?;
        let _lent = Lent::new(&file, self.tools)?;
        self.look(&work, &file)
    }

    fn import(&self, staged: &str, into: &Image, cloud_init: bool, step: &dyn Fn(&str)) -> Result<String> {
        let file = self.staged(staged)?;
        let target = self.new_template_images(std::slice::from_ref(into))?.remove(0);
        let work = Work::new(self.tools)?;
        let _lent = (Lent::new(&file, self.tools)?, Lent::new(&target, self.tools)?);
        // (looked at again: what was looked at before may have changed)
        let info = self.look(&work, &file)?;
        step("converting the image");
        let mut c = work.command(QEMU_IMG);
        c.args(["convert", "-n", "--target-is-zero", "-f", &info.format, "-O", "qcow2", "--"]).arg(&file).arg(&target);
        work.run(c, step)?;
        if cloud_init {
            step("telling cloud-init where its settings are");
            let mut c = work.tool(CUSTOMIZE);
            c.args(["--no-logfile", "--format", "qcow2", "-a"]).arg(&target);
            c.arg("--run").arg(work.file("check", CLOUD_INIT_CHECK)?);
            c.args(["--mkdir", "/etc/cloud/cloud.cfg.d"]);
            c.arg("--upload").arg(format!("{}:{}", work.file("datasource", cloudinit::DATASOURCE)?.display(), cloudinit::DATASOURCE_FILE));
            c.arg("--chown").arg(format!("0:0:{}", cloudinit::DATASOURCE_FILE));
            c.arg("--chmod").arg(format!("0644:{}", cloudinit::DATASOURCE_FILE));
            c.arg("--run").arg(work.file("finish", &customize::finish(&Settings::default()))?);
            work.run(c, step)?;
        }
        Ok("imported".into())
    }

    /// The disks of a shut-off VM: qcow2 images in VMpire's storage, alone
    /// or on a template's, that no other VM has. With `linux`, not those of a
    /// Windows VM.
    fn vm_images(&self, uuid: &str, linux: bool) -> Result<Images> {
        self.hv.with(|c| {
            let d = c.lookup_domain_by_uuid_string(uuid).map_err(|_| anyhow!("no such VM"))?;
            let sum = summary(&d)?;
            crate::diskops::at_rest(&d)?;
            let xml = d.xml_desc(sys::VIR_DOMAIN_XML_INACTIVE).map_err(err)?;
            if linux && crate::templates::os_kind(&xml).starts_with("windows") {
                bail!("only Linux guests can be set up this way");
            }
            let pool_of = |v: &virt::storage_vol::StorageVol| v.lookup_storage_pool().and_then(|p| p.name());
            let (mut targets, mut paths) = (Vec::new(), Vec::new());
            for (target, file) in crate::templates::vm_disks(&xml)? {
                let v = c.lookup_storage_vol_by_path(&file).map_err(|_| anyhow!("the disk {target} is not in VMpire's storage"))?;
                if !pool_of(&v).is_ok_and(|p| is_images_pool(&p)) {
                    bail!("the disk {target} is not in VMpire's storage");
                }
                let vx = v.xml_desc(0).map_err(err)?;
                if let Some(b) = crate::templates::backing_path(&vx) {
                    let base = c.lookup_storage_vol_by_path(&b).map_err(|_| anyhow!("the image {target} is based on is missing"))?;
                    if !pool_of(&base).is_ok_and(|p| is_templates_pool(&p)) {
                        bail!("the disk {target} is based on an image that is not a template's");
                    }
                    alone(&base.xml_desc(0).map_err(err)?)?;
                } else {
                    alone(&vx).with_context(|| format!("the disk {target}"))?;
                }
                targets.push(target);
                paths.push(PathBuf::from(file));
            }
            let me = d.uuid_string().map_err(err)?;
            for o in c.list_all_domains(0).map_err(err)? {
                if o.uuid_string().is_ok_and(|u| u == me) {
                    continue;
                }
                let has = |x: &str| paths.iter().any(|p| names(x, &p.to_string_lossy()));
                if o.xml_desc(sys::VIR_DOMAIN_XML_INACTIVE).is_ok_and(|x| has(&x)) || o.xml_desc(0).is_ok_and(|x| has(&x)) {
                    bail!("a disk of {} is also the VM {}'s", sum.name, o.name().unwrap_or_default());
                }
            }
            let snapshots = !d.list_all_snapshots(0).map_err(err)?.is_empty();
            Ok(Images { name: sum.name, targets, paths, cloud_init: crate::images::uses_cloud_init(&xml), snapshots })
        })
    }

    /// The files of images that are a new template's: in a template pool,
    /// qcow2, standing alone, and used by no VM.
    fn new_template_images(&self, images: &[Image]) -> Result<Vec<PathBuf>> {
        if images.is_empty() || images.len() > 64 {
            bail!("there are no images to work on");
        }
        self.hv.with(|c| {
            let mut paths = Vec::new();
            for i in images {
                if !is_templates_pool(&i.pool) {
                    bail!("{} is not one of VMpire's template stores", i.pool);
                }
                let pool = c.lookup_storage_pool_by_name(&i.pool).map_err(err)?;
                let vol = pool.lookup_storage_vol_by_name(&i.volume).map_err(|_| anyhow!("there is no template image {}", i.volume))?;
                let xml = vol.xml_desc(0).map_err(err)?;
                let path = vol.path().map_err(err)?;
                alone(&xml).with_context(|| format!("{path} is not a new template's image"))?;
                if paths.contains(&PathBuf::from(&path)) {
                    bail!("{path} is named twice");
                }
                paths.push(PathBuf::from(path));
            }
            for p in &paths {
                let p = p.to_str().ok_or_else(|| anyhow!("unusable file name"))?;
                for pool in crate::storage::known_pools(c)?.iter().filter(|p| p.active) {
                    for v in pool.pool.list_all_volumes(0).map_err(err)? {
                        if v.xml_desc(0).is_ok_and(|x| names(&x, p)) && v.path().is_ok_and(|v| v != p) {
                            bail!("{p} is in use: {} is made from it", v.name().unwrap_or_default());
                        }
                    }
                }
                for d in c.list_all_domains(0).map_err(err)? {
                    if d.xml_desc(sys::VIR_DOMAIN_XML_INACTIVE).is_ok_and(|x| names(&x, p)) || d.xml_desc(0).is_ok_and(|x| names(&x, p)) {
                        bail!("{p} is in use by the VM {}", d.name().unwrap_or_default());
                    }
                }
            }
            Ok(paths)
        })
    }
}

/// A shut-off VM's disks.
struct Images {
    /// The VM's name.
    name: String,
    /// Their device names, such as vda, in the order of `paths`.
    targets: Vec<String>,
    paths: Vec<PathBuf>,
    /// Whether cloud-init sets the guest up.
    cloud_init: bool,
    snapshots: bool,
}

/// Whether this program's file is gone, as when a package upgrade puts a
/// new one in its place.
fn replaced() -> bool {
    std::fs::read_link("/proc/self/exe").is_ok_and(|p| p.to_string_lossy().ends_with(" (deleted)"))
}

/// Whether a definition of a VM or volume names a file.
pub(crate) fn names(xml: &str, file: &str) -> bool {
    let Ok(d) = roxmltree::Document::parse(xml) else { return true };
    d.descendants().any(|n| n.attribute("file") == Some(file) || n.text().is_some_and(|t| t.trim() == file))
}

/// What `self_grow` asked of a guest: whether something in it grows its
/// partitions at the start, and whether VMpire has switched something of
/// that off. None: neither cloud-init nor systemd-repart does it there.
fn growers(said: &str) -> Option<(bool, bool)> {
    let lines: Vec<&str> = said.lines().map(str::trim).collect();
    let is = |n: usize| lines.get(n) == Some(&"true");
    let (cloud, cloud_off, repart_off) = (is(0), is(1), is(2));
    let repart = !repart_off && lines.iter().any(|l| l.ends_with(".conf"));
    if !cloud && !repart && !repart_off {
        return None;
    }
    Some(((cloud && !cloud_off) || repart, cloud_off || repart_off))
}

/// A volume that is a qcow2 image without a backing file.
fn alone(vol_xml: &str) -> Result<()> {
    let d = roxmltree::Document::parse(vol_xml)?;
    let format = d.descendants().find(|n| n.has_tag_name("target")).and_then(|t| t.children().find(|n| n.has_tag_name("format"))).and_then(|f| f.attribute("type"));
    if format != Some("qcow2") {
        bail!("it is not a qcow2 image");
    }
    if d.descendants().any(|n| n.has_tag_name("backingStore") && n.has_children()) {
        bail!("it is based on another image");
    }
    Ok(())
}

/// Debian and Ubuntu make SSH host keys when the server is installed, not
/// when it starts without: a unit of VMpire's does it there. (The command
/// runs in the guest's own system, in the tool's small VM.)
const NEW_SSH_KEYS: &str = "if [ -e /etc/debian_version ] && [ -x /usr/bin/ssh-keygen ] && [ -d /etc/systemd/system ]; then \
printf '[Unit]\\nDescription=Make new SSH host keys (VMpire)\\nBefore=ssh.service ssh.socket\\n\
ConditionPathExistsGlob=!/etc/ssh/ssh_host_*_key\\n\\n[Service]\\nType=oneshot\\nExecStart=/usr/bin/ssh-keygen -A\\n\\n\
[Install]\\nWantedBy=multi-user.target\\n' > /etc/systemd/system/vmpire-ssh-host-keys.service && \
mkdir -p /etc/systemd/system/multi-user.target.wants && \
ln -sf ../vmpire-ssh-host-keys.service /etc/systemd/system/multi-user.target.wants/vmpire-ssh-host-keys.service; fi; true";

/// Run in a template that loses its stored connections (Keep::Network): a
/// plain one, or the cards of guests with NetworkManager-config-server, such
/// as servers, stay without any. IPv6 stays off if it was. The name has no
/// `.nmconnection`, which virt-sysprep looks for; NetworkManager needs none
/// in /etc. Every other connection for a card goes before it.
const DHCP: &str = "\
#!/bin/sh
d=/etc/NetworkManager/system-connections
[ -d $d ] || exit 0
umask 077
v6=auto
for f in $d/*; do
  [ -f \"$f\" ] || continue
  m=$(sed -n '/^\\[ipv6\\]/,/^\\[/s/^method=//p' \"$f\")
  case $m in disabled|ignore) v6=$m;; esac
done
cat > $d/vmpire-dhcp <<END
[connection]
id=DHCP (VMpire)
uuid=6f1d0f5e-3c0b-4b57-9d0a-7a8c5b1e2d43
type=ethernet
autoconnect-priority=-900
multi-connect=3

[ipv4]
method=auto

[ipv6]
method=$v6
END
chmod 600 $d/vmpire-dhcp
chcon --reference=$d $d/vmpire-dhcp 2>/dev/null
exit 0
";

/// Run in an imported image's system: is cloud-init there?
const CLOUD_INIT_CHECK: &str = "#!/bin/sh\n\
[ -d /etc/cloud ] && { [ -x /usr/bin/cloud-init ] || [ -x /bin/cloud-init ]; } || \
{ echo 'VMpire: there is no cloud-init in this image; import it without cloud-init' >&2; exit 1; }\n";

/// virt-sysprep's usual operations, less what is kept. Not "customize": it
/// writes a machine ID, which every copy would share.
fn operations(keep: &[Keep]) -> String {
    let mut o = "defaults,-customize".to_string();
    for k in Keep::ALL.iter().filter(|k| keep.contains(k)) {
        o += ",-";
        o += k.operation();
    }
    o
}

fn peer(s: &UnixStream) -> Result<u32> {
    peer_of(s.as_raw_fd())
}

/// The user at the other end of a connection, by its descriptor.
pub fn peer_of(fd: i32) -> Result<u32> {
    let mut c = libc::ucred { pid: 0, uid: u32::MAX, gid: u32::MAX };
    let mut len = size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: c is as large as len says.
    let r = unsafe { libc::getsockopt(fd, libc::SOL_SOCKET, libc::SO_PEERCRED, (&raw mut c).cast(), &mut len) };
    if r != 0 {
        bail!("cannot tell who is asking: {}", std::io::Error::last_os_error());
    }
    Ok(c.uid)
}

/// An image that belongs to the tools' account until this is dropped.
struct Lent {
    file: std::fs::File,
    was: Option<(u32, u32, u32)>,
}

impl Lent {
    fn new(path: &Path, to: Option<(u32, u32)>) -> Result<Lent> {
        // (the file itself, never what a link leads to)
        let file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path).with_context(|| format!("cannot open {}", path.display()))?;
        let m = file.metadata()?;
        if !m.is_file() || m.nlink() != 1 {
            bail!("{} is not a plain file", path.display());
        }
        let was = to.map(|_| (m.uid(), m.gid(), m.mode() & 0o7777));
        let lent = Lent { file, was };
        if let Some((u, g)) = to {
            std::os::unix::fs::fchown(&lent.file, Some(u), Some(g)).with_context(|| format!("cannot lend {} to the tools", path.display()))?;
            lent.file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
        Ok(lent)
    }
}

impl Drop for Lent {
    fn drop(&mut self) {
        if let Some((u, g, mode)) = self.was {
            let r = std::os::unix::fs::fchown(&self.file, Some(u), Some(g)).and_then(|()| self.file.set_permissions(std::fs::Permissions::from_mode(mode)));
            if let Err(e) = r {
                eprintln!("vmpire-helper: an image could not be given back: {e}");
            }
        }
    }
}

/// A folder for one request's tools, gone afterwards: what they leave
/// (the small VM's system) is not used for another VM's disks.
struct Work {
    dir: PathBuf,
    tools: Option<(u32, u32)>,
    /// Another place to make the tools' small VM from than the usual.
    appliance: Option<PathBuf>,
}

impl Work {
    fn new(tools: Option<(u32, u32)>) -> Result<Work> {
        let base = std::env::var_os("CACHE_DIRECTORY").map(PathBuf::from).unwrap_or_else(|| "/var/tmp".into());
        let dir = base.join(format!("vmpire-{}-{:08x}", std::process::id(), rand::random::<u32>()));
        std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o700).create(&dir).with_context(|| format!("cannot make {}", dir.display()))?;
        let mut w = Work { dir, tools, appliance: None };
        if let Some((u, g)) = tools {
            std::os::unix::fs::chown(&w.dir, Some(u), Some(g))?;
        }
        if ["/usr/sbin/btrfs", "/usr/bin/btrfs"].iter().any(|p| Path::new(p).exists()) {
            w.appliance = with_btrfs(Path::new(APPLIANCE), &w.dir).context("cannot prepare the tools")?;
        }
        Ok(w)
    }

    /// A guestfs tool, with nothing of this process but its work folder.
    fn tool(&self, program: &str) -> Command {
        let mut c = self.command(program);
        c.arg("--no-network");
        c
    }

    /// A program, with nothing of this process but its work folder.
    fn command(&self, program: &str) -> Command {
        let mut c = Command::new(program);
        c.env_clear()
            .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
            .env("LC_ALL", "C.UTF-8")
            .env("HOME", &self.dir)
            .env("TMPDIR", &self.dir)
            .env("XDG_RUNTIME_DIR", &self.dir)
            .env("LIBGUESTFS_CACHEDIR", &self.dir)
            .env("LIBGUESTFS_BACKEND", "direct")
            .current_dir(&self.dir)
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(a) = &self.appliance {
            c.env("LIBGUESTFS_PATH", a);
        }
        if let Some((u, g)) = self.tools {
            // (as root, this drops the supplementary groups too)
            c.uid(u).gid(g);
        }
        c
    }

    /// What a quick program says; it is stopped after a few minutes.
    fn capture(&self, mut c: Command) -> Result<String> {
        let name = Path::new(c.get_program()).file_name().unwrap_or_default().to_string_lossy().into_owned();
        let child = c.spawn().with_context(|| format!("cannot run {name}"))?;
        let pid = child.id() as i32;
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(child.wait_with_output());
        });
        let o = match rx.recv_timeout(Duration::from_secs(300)) {
            Ok(o) => o?,
            Err(_) => {
                // SAFETY: the group is the program's own.
                unsafe { libc::kill(-pid, libc::SIGKILL) };
                bail!("{name} took too long and was stopped");
            }
        };
        if !o.status.success() {
            let e = String::from_utf8_lossy(&o.stderr);
            let e = e.trim().lines().last().unwrap_or("").trim_start_matches("qemu-img: ").to_string();
            bail!("{name} cannot read it: {}", if e.is_empty() { "it did not say why".into() } else { e });
        }
        Ok(String::from_utf8_lossy(&o.stdout).into_owned())
    }

    /// A file for a tool to read, which nobody else can.
    fn file(&self, name: &str, text: &str) -> Result<PathBuf> {
        let p = self.dir.join(name);
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&p)?;
        f.write_all(text.as_bytes())?;
        if let Some((u, g)) = self.tools {
            std::os::unix::fs::fchown(&f, Some(u), Some(g))?;
        }
        Ok(p)
    }

    fn run(&self, c: Command, step: &dyn Fn(&str)) -> Result<()> {
        self.run_for(LIMIT, c, step)
    }

    fn run_for(&self, limit: Duration, mut c: Command, step: &dyn Fn(&str)) -> Result<()> {
        let name = Path::new(c.get_program()).file_name().unwrap_or_default().to_string_lossy().into_owned();
        let mut child = c.spawn().with_context(|| format!("cannot run {name} (install guestfs-tools)"))?;
        let pid = child.id() as i32;
        let errors = child.stderr.take().map(|e| std::thread::spawn(move || last_lines(e, |_| {})));
        let done = std::sync::Arc::new(Mutex::new(false));
        let (d, begun) = (done.clone(), Instant::now());
        let watch = std::thread::spawn(move || {
            while !*d.lock().unwrap_or_else(|p| p.into_inner()) {
                if begun.elapsed() > limit {
                    // SAFETY: the group is the tool's own; it is not waited for yet.
                    unsafe { libc::kill(-pid, libc::SIGKILL) };
                    return true;
                }
                std::thread::sleep(Duration::from_millis(200));
            }
            false
        });
        let mut errors_out = Vec::new();
        if let Some(o) = child.stdout.take() {
            let mut percent = None;
            let said = last_lines(o, |l| {
                if let Some(s) = performing(l) {
                    step(s);
                }
                if let Some(p) = percent_done(l).filter(|p| Some(*p) != percent) {
                    percent = Some(p);
                    step(&format!("{p}%"));
                }
            });
            errors_out.extend(said.into_iter().filter(|l| l.starts_with(customize::MARK)));
        }
        errors_out.extend(errors.and_then(|t| t.join().ok()).unwrap_or_default());
        let errors = errors_out;
        *done.lock().unwrap_or_else(|p| p.into_inner()) = true;
        let stopped = watch.join().unwrap_or(false);
        let status = child.wait()?;
        if stopped {
            bail!("{name} took longer than {} minutes and was stopped", limit.as_secs() / 60);
        }
        if !status.success() {
            for l in &errors {
                eprintln!("{name}: {l}");
            }
            bail!("{}", explain(&name, &errors));
        }
        Ok(())
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_dir_all(&self.dir) {
            eprintln!("vmpire-helper: cannot remove {}: {e}", self.dir.display());
        }
    }
}

/// Enterprise Linux's libguestfs leaves btrfs-progs out of the small VM, as
/// RHEL has no Btrfs; AlmaLinux does. Makes a copy of its lists, in `work`,
/// with btrfs-progs on them; None if it is on them already.
fn with_btrfs(lists: &Path, work: &Path) -> Result<Option<PathBuf>> {
    let mut names = Vec::new();
    for e in std::fs::read_dir(lists).into_iter().flatten().flatten() {
        let listed = e.file_name().to_string_lossy().contains("packages")
            && std::fs::read_to_string(e.path()).is_ok_and(|t| t.lines().any(|l| l.trim() == "btrfs-progs"));
        if listed {
            return Ok(None);
        }
        names.push(e.file_name());
    }
    if names.is_empty() {
        return Ok(None);
    }
    let (top, d) = (work.join("guestfs"), work.join("guestfs/supermin.d"));
    std::fs::create_dir_all(&d)?;
    for n in names {
        std::os::unix::fs::symlink(lists.join(&n), d.join(&n))?;
    }
    let list = d.join("zz-packages-btrfs");
    std::fs::write(&list, "btrfs-progs\n")?;
    // (the tools' account reads them; they stay this one's)
    for p in [&top, &d] {
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755))?;
    }
    std::fs::set_permissions(&list, std::fs::Permissions::from_mode(0o644))?;
    Ok(Some(top))
}

/// `[   2.4] Performing "machine-id" ...`: machine-id.
fn performing(line: &str) -> Option<&str> {
    line.split_once("Performing \"")?.1.split_once('"').map(|x| x.0)
}

/// qemu-img's `    (12.34/100%)`: 12.
fn percent_done(line: &str) -> Option<u8> {
    line.trim().strip_prefix('(')?.strip_suffix("/100%)")?.split('.').next()?.parse().ok().filter(|p| *p <= 100)
}

/// Reads up to the end of a line, which a carriage return ends too, or
/// `max` bytes. False at the end of the output.
fn read_line(r: &mut impl BufRead, line: &mut Vec<u8>, max: usize) -> bool {
    loop {
        let buf = match r.fill_buf() {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return false,
        };
        if buf.is_empty() {
            return !line.is_empty();
        }
        let room = &buf[..buf.len().min(max - line.len())];
        let end = room.iter().position(|b| matches!(b, b'\n' | b'\r'));
        let n = end.map_or(room.len(), |e| e + 1);
        line.extend_from_slice(&room[..n]);
        r.consume(n);
        if end.is_some() || line.len() >= max {
            return true;
        }
    }
}

/// Reads a tool's output to its end, keeping the last few lines.
fn last_lines(r: impl Read, mut each: impl FnMut(&str)) -> Vec<String> {
    let mut keep = std::collections::VecDeque::new();
    let mut r = BufReader::new(r);
    let mut line = Vec::new();
    // (a line without an end must not fill the memory)
    while read_line(&mut r, &mut line, 8192) {
        let l: String = String::from_utf8_lossy(&line).chars().filter(|c| !c.is_control()).collect();
        each(&l);
        if !l.trim().is_empty() {
            keep.push_back(l.trim().to_string());
        }
        if keep.len() > 12 {
            keep.pop_front();
        }
        line.clear();
    }
    keep.into()
}

/// A tool's failure, in a sentence.
fn explain(name: &str, errors: &[String]) -> String {
    let all = errors.join(" ");
    if let Some(l) = errors.iter().find_map(|l| l.strip_prefix(customize::MARK)) {
        return l.into();
    }
    if all.contains("no operating systems were found") {
        return "no operating system was found on its disks (is one installed, or are they encrypted?)".into();
    }
    if let Some(fs) = all.split_once("unknown filesystem type '").and_then(|(_, r)| r.split_once('\'')).map(|x| x.0) {
        return format!("this host's kernel cannot read the guest's file system ({fs})");
    }
    if all.contains("execvp: btrfs:") {
        return "the guest's file system is Btrfs: install btrfs-progs on the host".into();
    }
    // the first line that says what is wrong; the rest is how to report it
    let prefix = format!("{name}: error: ");
    let line = errors.iter().find_map(|l| l.strip_prefix(&prefix)).or(errors.last().map(String::as_str)).unwrap_or("it did not say why");
    format!("{name}: {line}")
}

/// The socket systemd opened for this process, if it did.
pub fn from_systemd() -> Option<UnixListener> {
    let var = |v: &str| std::env::var(v).ok()?.parse::<u32>().ok();
    if var("LISTEN_PID")? != std::process::id() || var("LISTEN_FDS")? != 1 {
        return None;
    }
    // SAFETY: systemd passes the socket as descriptor 3, which nothing else uses.
    unsafe {
        libc::fcntl(3, libc::F_SETFD, libc::FD_CLOEXEC);
        Some(UnixListener::from_raw_fd(3))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_get_a_dhcp_connection() {
        // run for real, in a folder that stands for the guest
        let dir = std::env::temp_dir().join(format!("vmpire-dhcp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let run = || {
            let t = DHCP.replace("/etc/", &format!("{}/", dir.display()));
            assert!(std::process::Command::new("sh").arg("-c").arg(t).status().unwrap().success());
        };
        let d = dir.join("NetworkManager/system-connections");
        run();
        assert!(!dir.exists());
        std::fs::create_dir_all(&d).unwrap();
        let made = || std::fs::read_to_string(d.join("vmpire-dhcp")).unwrap();
        run();
        assert!(made().ends_with("[ipv4]\nmethod=auto\n\n[ipv6]\nmethod=auto\n"), "{}", made());
        std::fs::write(d.join("my card.nmconnection"), "[ipv4]\nmethod=disabled\n\n[ipv6]\naddr-gen-mode=default\nmethod=auto\n\n[proxy]\n").unwrap();
        run();
        assert!(made().ends_with("[ipv6]\nmethod=auto\n"));
        std::fs::write(d.join("my card.nmconnection"), "[ipv4]\nmethod=manual\n\n[ipv6]\naddr-gen-mode=default\nmethod=disabled\n\n[proxy]\n").unwrap();
        run();
        // (and it stays off in a template made from a copy)
        std::fs::remove_file(d.join("my card.nmconnection")).unwrap();
        run();
        assert!(made().ends_with("[ipv4]\nmethod=auto\n\n[ipv6]\nmethod=disabled\n"), "{}", made());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn what_grows_a_guest() {
        assert_eq!(growers("false\nfalse\nfalse\n"), None);
        assert_eq!(growers("true\nfalse\nfalse\n"), Some((true, false)));
        assert_eq!(growers("true\ntrue\nfalse\n"), Some((false, true)));
        assert_eq!(growers("false\nfalse\nfalse\n/etc/repart.d/50-root.conf\n"), Some((true, false)));
        assert_eq!(growers("false\nfalse\ntrue\n/usr/lib/repart.d/50-root.conf\n"), Some((false, true)));
        // switched off by a version that knew only cloud-init
        assert_eq!(growers("true\ntrue\nfalse\n/etc/repart.d/50-root.conf\n"), Some((true, true)));
    }

    #[test]
    fn requests() {
        let r = Request::Generalize { images: vec![Image { pool: "vmpire-templates".into(), volume: "a-vda.qcow2".into() }], keep: vec![Keep::Ssh] };
        let t = serde_json::to_string(&r).unwrap();
        assert_eq!(t, r#"{"generalize":{"images":[{"pool":"vmpire-templates","volume":"a-vda.qcow2"}],"keep":["ssh"]}}"#);
        assert_eq!(serde_json::from_str::<Request>(&t).unwrap(), r);
        let r = Request::Import { staged: ".image-0123456789abcdef".into(), into: Image { pool: "vmpire-templates".into(), volume: "f-vda.qcow2".into() }, cloud_init: true };
        let t = serde_json::to_string(&r).unwrap();
        assert_eq!(serde_json::from_str::<Request>(&t).unwrap(), r);
        // (a web service from before 0.7.0 does not say whether it is the first time)
        let old = r#"{"customize":{"vm":"u","settings":{"user":"root"},"password":null}}"#;
        assert!(matches!(serde_json::from_str::<Request>(old).unwrap(), Request::Customize { first: false, .. }));
        for bad in [r#"{"generalize":{"images":[],"keep":["--script"]}}"#, r#"{"run":"x"}"#, r#"{"generalize":{"images":[],"keep":[],"path":"/x"}}"#, "x"] {
            assert!(serde_json::from_str::<Request>(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn passwords_are_not_shown() {
        let settings = Settings { user: "ann".into(), set_password: true, script: Some("token=abc".into()), ..Default::default() };
        let r = Request::Customize { vm: "u".into(), settings: Box::new(settings), password: Some(Secret("hunter2".into())), person: Some(customize::Person { name: "bob".into(), full_name: String::new(), password: Secret("hunter2".into()), sudo: true }), first: false };
        assert!(!format!("{r:?}").contains("hunter2"));
        assert_eq!(r.label(), "customize the VM u: password, script; the user bob, with sudo");
        let t = serde_json::to_string(&r).unwrap();
        assert!(t.contains("hunter2") && !t.contains('\n'));
        assert_eq!(serde_json::from_str::<Request>(&t).unwrap(), r);
        let said: Vec<String> = vec!["VMpire: there is no user ann in the guest".into(), "virt-customize: error: check: command exited with an error".into()];
        assert_eq!(explain("virt-customize", &said), "there is no user ann in the guest");
    }

    #[test]
    fn not_replaced() {
        assert!(!replaced());
    }

    #[test]
    fn what_is_cleared() {
        assert_eq!(operations(&[]), "defaults,-customize");
        assert_eq!(operations(&[Keep::Jobs, Keep::Ssh]), "defaults,-customize,-ssh-userdir,-cron-spool");
        assert_eq!(performing("[   2.4] Performing \"machine-id\" ..."), Some("machine-id"));
        assert_eq!(performing("[   2.4] SELinux relabelling"), None);
    }

    #[test]
    fn only_images_alone() {
        let v = |inner: &str| format!("<volume type='file'><name>a</name><target><path>/t/a</path><format type='qcow2'/></target>{inner}</volume>");
        assert!(alone(&v("")).is_ok() && alone(&v("<backingStore/>")).is_ok());
        assert!(alone(&v("<backingStore><path>/t/b</path></backingStore>")).is_err());
        assert!(alone(&v("").replace("qcow2", "raw")).is_err());
        assert!(names(&v("<backingStore><path>/t/b</path></backingStore>"), "/t/b") && !names(&v(""), "/t/b"));
        assert!(names("<domain><disk><source file='/t/b'/></disk></domain>", "/t/b"));
    }

    #[test]
    fn btrfs_is_added_where_it_is_missing() {
        let t = std::env::temp_dir().join(format!("vmpire-btrfs-{}", std::process::id()));
        let (lists, work) = (t.join("lists"), t.join("work"));
        std::fs::create_dir_all(&lists).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        assert_eq!(with_btrfs(&lists, &work).unwrap(), None);
        std::fs::write(lists.join("packages"), "bash\ne2fsprogs\n").unwrap();
        let top = with_btrfs(&lists, &work).unwrap().unwrap();
        assert_eq!(std::fs::read_to_string(top.join("supermin.d/packages")).unwrap(), "bash\ne2fsprogs\n");
        assert_eq!(std::fs::read_to_string(top.join("supermin.d/zz-packages-btrfs")).unwrap(), "btrfs-progs\n");
        std::fs::write(lists.join("packages"), "bash\nbtrfs-progs\n").unwrap();
        assert_eq!(with_btrfs(&lists, &t.join("other")).unwrap(), None);
        std::fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn failures() {
        let l = |s: &str| s.lines().map(String::from).collect::<Vec<_>>();
        assert!(explain("virt-sysprep", &l("virt-sysprep: error: no operating systems were found in the guest image")).contains("no operating system was found"));
        assert_eq!(explain("virt-sysprep", &l("x\nvirt-sysprep: error: disk broke\nIf reporting bugs, run")), "virt-sysprep: disk broke");
        assert!(explain("virt-customize", &l("virt-customize: error: libguestfs error: mount: /tmp/x: unknown filesystem type 'btrfs'.")).ends_with("the guest's file system (btrfs)"));
        assert!(explain("virt-customize", &l("virt-customize: error: libguestfs error: inspect_os: execvp: btrfs: No such file or directory")).contains("install btrfs-progs"));
        let mut seen = Vec::new();
        last_lines("    (0.00/100%)\r    (12.50/100%)\r    (100.00/100%)\r\n".as_bytes(), |l| seen.extend(percent_done(l)));
        assert_eq!(seen, [0, 12, 100]);
        assert_eq!(percent_done("(x/100%)"), None);
        assert_eq!(last_lines("x".repeat(20000).as_bytes(), |_| {}).iter().map(String::len).collect::<Vec<_>>(), [8192, 8192, 3616]);
        assert_eq!(last_lines("a\n\nb\x1b[0m\n".as_bytes(), |_| {}), ["a", "b[0m"]);
    }

    #[test]
    fn strangers_and_nonsense_are_refused() {
        let (mut a, b) = UnixStream::pair().unwrap();
        let me = unsafe { libc::geteuid() };
        let s = |client| Service { hv: Hypervisor::new("test:///default"), tools: None, client, turn: Mutex::new(()), export_turn: Mutex::new(()) };
        if me != 0 {
            s(me + 1).answer(b);
            let mut t = String::new();
            a.read_to_string(&mut t).unwrap();
            assert!(t.contains("may not ask"), "{t}");
        }
        let (mut a, b) = UnixStream::pair().unwrap();
        a.write_all(b"{\"generalize\":{\"images\":[{\"pool\":\"default\",\"volume\":\"x\"}],\"keep\":[]}}\n").unwrap();
        s(me).answer(b);
        let mut t = String::new();
        a.read_to_string(&mut t).unwrap();
        assert!(t.contains("not one of VMpire's template stores"), "{t}");
    }
}
