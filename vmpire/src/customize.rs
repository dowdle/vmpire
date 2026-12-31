//! Settings for the guest inside a VM (Linux), put on its disks before it
//! starts: host name, time zone, a password, SSH keys, packages, a script.
//! They go into the VM's own disks, never a template's, and are kept, so
//! that they can be applied again after a reset. Passwords are not kept.

use crate::helper::{Helper, Request, Secret};
use crate::hv::Hypervisor;
use anyhow::{Result, bail};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

const MAX_SCRIPT: usize = 32 * 1024;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    /// None: left as it is. (A pool's settings never have one: its VMs get
    /// their own names.)
    pub hostname: Option<String>,
    pub timezone: Option<String>,
    /// Whose password and SSH keys are set; there must be such a user.
    pub user: String,
    /// A password is set, which is asked for each time.
    pub set_password: bool,
    pub ssh_keys: Vec<String>,
    /// The guest's SSH server takes passwords. Not set: left as it is
    /// (cloud images take only keys).
    pub ssh_passwords: bool,
    /// Installed, and run, when the guest starts first, on its own network.
    pub packages: Vec<String>,
    pub script: Option<String>,
}

/// Someone who gets a user of their own in a VM, made once: it is not among
/// the settings that are kept, so a reset later ends it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Person {
    pub name: String,
    pub full_name: String,
    pub password: Secret,
    /// Is put in the group that may use sudo.
    pub sudo: bool,
}

pub(crate) fn valid_user(u: &str) -> bool {
    u.len() <= 32 && u.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') && u.chars().all(|c| c.is_ascii_alphanumeric() || "_-.".contains(c))
}

/// Someone's user name in their VM, from that of their account: a
/// directory's domain goes, and Linux has them in lower case.
pub fn guest_name(account: &str) -> Result<String> {
    let u = account.split('@').next().unwrap_or_default().to_lowercase();
    if !valid_user(&u) {
        bail!("{account} cannot be a user's name in a VM: those have letters, digits and _ - . (up to 32, starting with a letter or _)");
    }
    if u == "root" {
        bail!("root is there in every VM already, and cannot be a person's own user");
    }
    Ok(u)
}

impl Person {
    pub fn new(account: &str, full_name: &str, password: Secret, sudo: bool) -> Result<Person> {
        let full_name = full_name.chars().map(|c| if c.is_control() || c == ':' { ' ' } else { c }).take(100).collect::<String>().trim().to_string();
        Ok(Person { name: guest_name(account)?, full_name, password, sudo })
    }

    pub fn check(&self) -> Result<()> {
        if guest_name(&self.name)? != self.name || self.full_name.len() > 400 || self.full_name.chars().any(|c| c.is_control() || c == ':') {
            bail!("that is not a user's name");
        }
        check_password(&self.password.0)
    }

    /// Run in the guest's system first, as `checks`.
    pub fn checks(&self, s: &Settings) -> String {
        let u = &self.name;
        // A user of the system itself is not to become a person's.
        let mut t = format!(
            "#!/bin/sh\n\
             id=$(awk -F: '$1 == \"{u}\" {{ print $3 }}' /etc/passwd)\n\
             if [ -n \"$id\" ] && [ \"$id\" -lt 1000 ]; then echo '{MARK}{u} is a user of the system in the guest, and cannot be a person' >&2; exit 1; fi\n\
             command -v useradd >/dev/null || {{ echo '{MARK}the guest has no useradd to make the user {u} with' >&2; exit 1; }}\n"
        );
        if self.sudo {
            t += SUDO_GROUP;
            // (installed at the first start: its rules are not there yet)
            let none = if s.packages.iter().any(|p| p == "sudo") { "$h" } else { "$g" };
            t += &format!("[ -n \"{none}\" ] || {{ echo '{MARK}sudo is not ready in the guest: the template needs sudo, with a rule for the group wheel or sudo' >&2; exit 1; }}\n");
        }
        t + "exit 0\n"
    }

    /// Makes the user, if there is none. The password comes after it.
    pub fn make(&self) -> String {
        let u = &self.name;
        let mut t = format!(
            "#!/bin/sh\n\
             if ! awk -F: '$1 == \"{u}\" {{ f = 1 }} END {{ exit !f }}' /etc/passwd; then\n\
             \x20 sh=/bin/bash; [ -x $sh ] || sh=/bin/sh\n\
             \x20 useradd -m -s $sh '{u}' || {{ echo '{MARK}the user {u} could not be made' >&2; exit 1; }}\n\
             fi\n"
        );
        if !self.full_name.is_empty() {
            // (only a name: without it, all the same)
            t += &format!("usermod -c '{}' '{u}' || :\n", self.full_name.replace('\'', "'\\''"));
        }
        if self.sudo {
            t += SUDO_GROUP;
            t += &format!("usermod -aG \"${{g:-$h}}\" '{u}' || {{ echo '{MARK}the user {u} could not be put in the group for sudo' >&2; exit 1; }}\n");
        }
        t + "exit 0\n"
    }
}

/// $g: the group whose members may use sudo by the guest's own rules; $h:
/// one that is there for it, whatever the rules say.
const SUDO_GROUP: &str = r#"g=; h=
for x in wheel sudo; do
  grep -q "^$x:" /etc/group || continue
  [ -n "$h" ] || h=$x
  if [ -z "$g" ] && command -v sudo >/dev/null && cat /etc/sudoers /etc/sudoers.d/* /usr/etc/sudoers /usr/etc/sudoers.d/* 2>/dev/null | grep -q "^[[:space:]]*%$x[[:space:]].*ALL"; then g=$x; fi
done
"#;

fn valid_hostname(h: &str) -> bool {
    h.len() <= 64
        && h.split('.').all(|l| (1..=63).contains(&l.len()) && !l.starts_with('-') && !l.ends_with('-') && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
}

/// The host name for a VM's name, which may have characters that host
/// names may not.
pub fn hostname_for(vm: &str) -> String {
    let labels: Vec<String> = vm
        .split('.')
        .map(|l| l.replace('_', "-").chars().take(63).collect::<String>().trim_matches('-').to_string())
        .filter(|l| !l.is_empty())
        .collect();
    if labels.is_empty() { "vm".into() } else { labels.join(".") }
}

fn valid_key(k: &str) -> bool {
    let mut w = k.split(' ').filter(|w| !w.is_empty());
    let kind = w.next().unwrap_or_default();
    let data = w.next().unwrap_or_default();
    (kind.starts_with("ssh-") || kind.starts_with("ecdsa-sha2-") || kind.starts_with("sk-"))
        && kind.chars().all(|c| c.is_ascii_alphanumeric() || "-@.".contains(c))
        && data.len() >= 40
        && data.chars().all(|c| c.is_ascii_alphanumeric() || "+/=".contains(c))
        && k.len() <= 8192
        && !k.chars().any(char::is_control)
}

impl Settings {
    /// Nothing would be changed.
    pub fn is_empty(&self) -> bool {
        self.hostname.is_none() && self.timezone.is_none() && !self.set_password && self.ssh_keys.is_empty() && !self.ssh_passwords && self.packages.is_empty() && self.script.is_none()
    }

    pub fn needs_user(&self) -> bool {
        self.set_password || !self.ssh_keys.is_empty()
    }

    pub fn at_first_start(&self) -> bool {
        !self.packages.is_empty() || self.script.is_some()
    }

    /// Refuses what the tools or the guest's scripts could take for
    /// something else. Checked by both the web service and the helper.
    pub fn check(&self) -> Result<()> {
        if let Some(h) = &self.hostname && !valid_hostname(h) {
            bail!("host names may use letters, digits, hyphens and dots (up to 64; hyphens not at the ends)");
        }
        if let Some(z) = &self.timezone {
            let ok = z.len() <= 64 && z.split('/').all(|p| p.starts_with(|c: char| c.is_ascii_alphabetic()) && p.chars().all(|c| c.is_ascii_alphanumeric() || "_+-".contains(c)));
            if !ok {
                bail!("time zones look like Europe/London or UTC");
            }
        }
        if self.needs_user() {
            if !valid_user(&self.user) {
                bail!("user names may use letters, digits and _ - . (up to 32, starting with a letter or _)");
            }
        }
        if self.ssh_keys.len() > 50 {
            bail!("too many SSH keys (the most is 50)");
        }
        if let Some(k) = self.ssh_keys.iter().find(|k| !valid_key(k)) {
            let some: String = k.chars().take(24).collect();
            bail!("\"{some}…\" is not an SSH public key; they look like \"ssh-ed25519 AAAA… name\", one on a line");
        }
        if self.packages.len() > 200 {
            bail!("too many packages (the most is 200)");
        }
        for p in &self.packages {
            if p.len() > 100 || !p.starts_with(|c: char| c.is_ascii_alphanumeric()) || !p.chars().all(|c| c.is_ascii_alphanumeric() || "+._:-".contains(c)) {
                bail!("{p} is not a package name");
            }
        }
        if let Some(s) = &self.script && (s.len() > MAX_SCRIPT || s.contains('\0')) {
            bail!("the script may be up to {} KiB of text", MAX_SCRIPT / 1024);
        }
        Ok(())
    }

    /// What is left to do for a guest that was given `before`: packages are
    /// not installed, and a script does not run, a second time.
    pub fn since(&self, before: &Settings) -> Settings {
        let mut s = self.clone();
        s.packages.retain(|p| !before.packages.contains(p));
        if s.script == before.script {
            s.script = None;
        }
        s
    }

    /// For the activity log: which settings, not what they are.
    pub fn label(&self) -> String {
        let mut w = Vec::new();
        for (on, what) in [
            (self.hostname.is_some(), "host name"),
            (self.timezone.is_some(), "time zone"),
            (self.set_password, "password"),
            (!self.ssh_keys.is_empty(), "SSH keys"),
            (self.ssh_passwords, "SSH password logins"),
            (!self.packages.is_empty(), "packages"),
            (self.script.is_some(), "script"),
        ] {
            if on {
                w.push(what);
            }
        }
        w.join(", ")
    }

    /// The same for one VM of a pool.
    pub fn named(&self, vm: &str) -> Settings {
        Settings { hostname: Some(hostname_for(vm)), ..self.clone() }
    }
}

pub fn check_password(p: &str) -> Result<()> {
    if p.is_empty() || p.len() > 256 || p.chars().any(char::is_control) {
        bail!("passwords in the guest may be up to 256 characters, on one line");
    }
    Ok(())
}

/// The time zones the host knows, to choose from.
pub fn timezones() -> &'static [String] {
    static Z: OnceLock<Vec<String>> = OnceLock::new();
    Z.get_or_init(|| {
        let t = ["zone1970.tab", "zone.tab"].iter().find_map(|f| std::fs::read_to_string(format!("/usr/share/zoneinfo/{f}")).ok()).unwrap_or_default();
        let mut z: Vec<String> = t.lines().filter(|l| !l.starts_with('#')).filter_map(|l| l.split('\t').nth(2)).map(String::from).collect();
        z.push("UTC".into());
        z.sort();
        z
    })
}

// ---- what is kept ----

fn read(t: Option<String>) -> Result<Option<Settings>> {
    Ok(t.map(|t| serde_json::from_str(&t)).transpose()?)
}

fn key(uuid: &str) -> String {
    uuid.trim().to_ascii_lowercase()
}

/// What a VM was given, on its own.
pub fn of_vm(db: &Connection, uuid: &str) -> Result<Option<Settings>> {
    read(db.query_row("SELECT settings FROM guest_settings WHERE vm_uuid = ?1", params![key(uuid)], |r| r.get(0)).optional()?)
}

/// What every VM of a pool is given.
pub fn of_pool(db: &Connection, pool: i64) -> Result<Option<Settings>> {
    read(db.query_row("SELECT guest_settings FROM pools WHERE id = ?1", params![pool], |r| r.get(0)).optional()?.flatten())
}

/// None, or nothing to change: forgotten.
pub fn keep_for_vm(db: &Connection, uuid: &str, s: Option<&Settings>) -> Result<()> {
    match s.filter(|s| !s.is_empty()) {
        Some(s) => db.execute("INSERT OR REPLACE INTO guest_settings (vm_uuid, settings) VALUES (?1, ?2)", params![key(uuid), serde_json::to_string(s)?])?,
        None => db.execute("DELETE FROM guest_settings WHERE vm_uuid = ?1", params![key(uuid)])?,
    };
    Ok(())
}

pub fn keep_for_pool(db: &Connection, pool: i64, s: Option<&Settings>) -> Result<()> {
    let t = s.map(serde_json::to_string).transpose()?;
    db.execute("UPDATE pools SET guest_settings = ?2 WHERE id = ?1", params![pool, t])?;
    Ok(())
}

/// What to give a VM after a reset: its pool's settings, or its own.
pub fn after_reset(db: &Connection, uuid: &str, vm_name: &str) -> Result<Option<Settings>> {
    if let Some((pool, _)) = crate::pools::of_vm(db, uuid)? {
        let p = crate::pools::get(db, &pool)?;
        return Ok(of_pool(db, p.id)?.map(|s| s.named(vm_name)));
    }
    of_vm(db, uuid)
}

// ---- having it done ----

impl Hypervisor {
    /// Puts settings on a shut-off VM's disks. Without a password, one that
    /// the settings speak of is left as it is.
    /// `first`: the VM has never started (it is new, or was just reset).
    /// `person`: gets a user of their own.
    pub fn customize(&self, uuid: &str, helper: &Helper, s: &Settings, password: Option<Secret>, person: Option<crate::customize::Person>, first: bool) -> Result<()> {
        if let Some(why) = helper.missing() {
            bail!("{why}");
        }
        let mut s = s.clone();
        s.set_password = password.is_some();
        s.check()?;
        if s.is_empty() && person.is_none() {
            return Ok(());
        }
        let _busy = self.claim(uuid, "setting up the guest")?;
        helper.ask(&Request::Customize { vm: uuid.into(), settings: Box::new(s), password, person, first }, |_| {})?;
        Ok(())
    }
}

// ---- in the guest ----

/// Run in the guest's system first: says why it cannot be done, after MARK.
pub const MARK: &str = "VMpire: ";

pub fn checks(s: &Settings) -> String {
    let mut t = String::from("#!/bin/sh\n");
    if s.needs_user() {
        let u = &s.user;
        t += &format!("cut -d: -f1 /etc/passwd | grep -qxF '{u}' || {{ echo '{MARK}there is no user {u} in the guest' >&2; exit 1; }}\n");
    }
    if s.at_first_start() {
        t += &format!("[ -d /etc/systemd/system ] || {{ echo '{MARK}packages and scripts need a guest with systemd' >&2; exit 1; }}\n");
    }
    t += "exit 0\n";
    t
}

const SSH_PASSWORDS: &str = "PasswordAuthentication yes";

/// Run in the guest's system last.
pub fn finish(s: &Settings) -> String {
    // virt-customize writes a machine ID where there is none. Emptied again:
    // the guest then takes its VM's UUID, the same one after every reset.
    let mut t = String::from(
        "#!/bin/sh\n\
         if [ -s /etc/machine-id ] && [ ! -L /etc/machine-id ]; then\n\
         \x20 age=$(($(date +%s) - $(stat -c %Y /etc/machine-id))); up=$(cut -d. -f1 /proc/uptime)\n\
         \x20 if [ \"$age\" -ge 0 ] && [ \"$age\" -le \"$up\" ]; then : > /etc/machine-id; fi\n\
         fi\n",
    );
    if let Some(h) = &s.hostname {
        let short = h.split('.').next().unwrap_or(h);
        let both = if short == h { h.clone() } else { format!("{h} {short}") };
        t += &format!("[ ! -f /etc/hosts ] || sed -i 's/^127\\.0\\.1\\.1[[:space:]].*/127.0.1.1\\t{both}/' /etc/hosts\n");
        // The guest is to find itself by its name. Most do without a line
        // here (nss-myhostname, which gives the address others see: a line
        // would come before that). Ubuntu's cloud image has only
        // systemd-resolved for it, so there the line helps when that is off.
        t += &format!(
            "if [ -f /etc/hosts ] && ! awk '{{ sub(/#.*/, \"\"); for (i = 2; i <= NF; i++) if (tolower($i) == tolower(\"{h}\")) f = 1 }} END {{ exit !f }}' /etc/hosts \\\n\
             \x20 && ! grep -qs '^hosts:.*myhostname' /etc/nsswitch.conf; then\n\
             \x20 [ -z \"$(tail -c 1 /etc/hosts)\" ] || echo >> /etc/hosts\n\
             \x20 printf '127.0.1.1\\t%s\\n' '{both}' >> /etc/hosts\n\
             fi\n"
        );
    }
    if !s.ssh_keys.is_empty() {
        // (the same key again adds nothing)
        t += &format!(
            "f=$(awk -F: '$1 == \"{}\" {{ print $6 }}' /etc/passwd)/.ssh/authorized_keys\n\
             if [ -f \"$f\" ]; then k=$(awk '/^(#|$)/ || !seen[$0]++' \"$f\") && printf '%s\\n' \"$k\" > \"$f\"; fi\n",
            s.user
        );
    }
    if s.ssh_passwords {
        // sshd takes the first value it reads, and files in order of their
        // names: before cloud-init's 50-cloud-init.conf. Without such a
        // folder in use, the line goes first in sshd_config itself.
        t += &format!(
            "d=/etc/ssh/sshd_config.d; m=/etc/ssh/sshd_config\n\
             if [ -f $m ] && ! grep -qi '^[[:space:]]*Include[[:space:]].*sshd_config\\.d/' $m; then\n\
             \x20 [ \"$(head -n 1 $m)\" = '{SSH_PASSWORDS}' ] || sed -i '1i {SSH_PASSWORDS}' $m || exit 1\n\
             else\n\
             \x20 mkdir -p $d && printf '%s\\n' '# Written by VMpire (guest settings).' '{SSH_PASSWORDS}' > $d/00-vmpire.conf && chmod 600 $d/00-vmpire.conf || exit 1\n\
             fi\n"
        );
    }
    if s.at_first_start() {
        // (what an earlier time left still waits, if the VM has not started)
        t += "cd /var/lib/vmpire && touch new-packages && cat new-packages >> packages && rm -f new-packages installed && cd / || exit 1\n\
              chown -R 0:0 /var/lib/vmpire && chmod 700 /var/lib/vmpire && chmod 700 /var/lib/vmpire/* || exit 1\n\
              mkdir -p /etc/systemd/system/multi-user.target.wants || exit 1\n\
              mv /var/lib/vmpire/unit /etc/systemd/system/vmpire-first-start.service && chmod 644 /etc/systemd/system/vmpire-first-start.service || exit 1\n\
              ln -sf ../vmpire-first-start.service /etc/systemd/system/multi-user.target.wants/vmpire-first-start.service || exit 1\n";
    }
    t += "exit 0\n";
    t
}

pub const FIRST_START_UNIT: &str = "[Unit]
Description=Set up this VM at its first start (VMpire)
Wants=network-online.target
After=network-online.target
ConditionPathExists=/var/lib/vmpire/first-start

[Service]
Type=oneshot
ExecStart=/bin/sh /var/lib/vmpire/first-start
Environment=HOME=/root DEBIAN_FRONTEND=noninteractive
TimeoutStartSec=infinity

[Install]
WantedBy=multi-user.target
";

/// Installs the packages, then runs the script, once each. The network may
/// take a while; what could not be installed is tried at the next start.
pub const FIRST_START: &str = "#!/bin/sh
# Made by VMpire; gone when it is done.
d=/var/lib/vmpire
if [ -s $d/packages ] && [ ! -e $d/installed ]; then
  p=$(sort -u $d/packages | tr '\\n' ' ')
  add() {
    if command -v apt-get; then apt-get -o DPkg::Lock::Timeout=300 update && apt-get -o DPkg::Lock::Timeout=300 -y install $p
    elif command -v dnf; then dnf -y install $p
    elif command -v yum; then yum -y install $p
    elif command -v zypper; then zypper --non-interactive install $p
    elif command -v pacman; then pacman -Sy --noconfirm --needed $p
    else echo 'VMpire: no package manager it knows'; return 1; fi
  }
  n=1
  until add; do
    [ $n -lt 5 ] || { echo 'VMpire: the packages could not be installed; it tries again at the next start'; exit 1; }
    n=$((n + 1)); sleep 30
  done
  : > $d/installed
fi
if [ -f $d/script ]; then
  mv $d/script $d/script-run
  $d/script-run || echo \"VMpire: the script ended with the error $?\"
fi
rm -rf $d /etc/systemd/system/vmpire-first-start.service /etc/systemd/system/multi-user.target.wants/vmpire-first-start.service
echo 'VMpire: the first start is done'
";

/// The script as it runs: lines that end as Unix has them, and a shell.
pub fn script_text(s: &str) -> String {
    let s = s.replace("\r\n", "\n");
    let s = if s.starts_with("#!") { s } else { format!("#!/bin/sh\n{s}") };
    if s.ends_with('\n') { s } else { s + "\n" }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIEXAMPLEEXAMPLEEXAMPLEEXAMPLE ann@example";

    fn all() -> Settings {
        Settings {
            hostname: Some("web-1.example.org".into()),
            timezone: Some("America/Argentina/Buenos_Aires".into()),
            user: "ann".into(),
            set_password: true,
            ssh_keys: vec![KEY.into()],
            ssh_passwords: true,
            packages: vec!["g++".into(), "python3.13".into(), "libc6:i386".into()],
            script: Some("echo hi\r\n".into()),
        }
    }

    #[test]
    fn checked() {
        all().check().unwrap();
        Settings::default().check().unwrap();
        assert!(Settings::default().is_empty() && !all().is_empty());
        type Change = fn(&mut Settings);
        let bad: &[Change] = &[
            |s| s.hostname = Some("a_b".into()),
            |s| s.hostname = Some("-a".into()),
            |s| s.hostname = Some("a..b".into()),
            |s| s.hostname = Some("a/&".into()),
            |s| s.timezone = Some("../../etc/passwd".into()),
            |s| s.timezone = Some("/etc".into()),
            |s| s.user = "root:x".into(),
            |s| s.user = "a'b".into(),
            |s| s.user = String::new(),
            |s| s.ssh_keys = vec!["command=\"x\" ssh-ed25519 AAAA".into()],
            |s| s.ssh_keys = vec![format!("{KEY}\nssh-rsa x")],
            |s| s.packages = vec!["--installroot=/x".into()],
            |s| s.packages = vec!["a;reboot".into()],
            |s| s.packages = vec!["a'b".into()],
            |s| s.script = Some("a\0".into()),
            |s| s.script = Some("x".repeat(MAX_SCRIPT + 1)),
        ];
        for (i, f) in bad.iter().enumerate() {
            let mut s = all();
            f(&mut s);
            assert!(s.check().is_err(), "{i}");
        }
        assert!(check_password("two words'\"$").is_ok() && check_password("a\nb").is_err() && check_password("").is_err());
        assert!(timezones().iter().any(|z| z == "UTC"));
    }

    #[test]
    fn own_name_in_hosts() {
        let dir = std::env::temp_dir().join(format!("vmpire-hosts-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let after = |hosts: &str, nss: &str, name: &str| {
            std::fs::write(dir.join("hosts"), hosts).unwrap();
            std::fs::write(dir.join("nsswitch.conf"), nss).unwrap();
            let t = finish(&Settings { hostname: Some(name.into()), ..Default::default() }).replace("/etc/", &format!("{}/", dir.display()));
            for _ in 0..2 {
                assert!(std::process::Command::new("sh").arg("-c").arg(&t).status().unwrap().success());
            }
            std::fs::read_to_string(dir.join("hosts")).unwrap()
        };
        let (plain, own) = ("hosts: files dns\n", "hosts: files dns myhostname\n");
        let local = "127.0.0.1 localhost\n";
        assert_eq!(after(local, plain, "web-1"), "127.0.0.1 localhost\n127.0.1.1\tweb-1\n");
        assert_eq!(after("127.0.0.1 localhost", plain, "web-1.example.org"), "127.0.0.1 localhost\n127.0.1.1\tweb-1.example.org web-1\n");
        // the guest finds itself without it
        assert_eq!(after(local, own, "web-1"), local);
        // there already, or under its old name; a comment or part of a name does not count
        assert_eq!(after("10.0.0.5 Web-1\n", plain, "web-1"), "10.0.0.5 Web-1\n");
        assert_eq!(after("127.0.1.1 old\n", own, "web-1"), "127.0.1.1\tweb-1\n");
        assert_eq!(after("10.0.0.5 web-10 # web-1\n", plain, "web-1"), "10.0.0.5 web-10 # web-1\n127.0.1.1\tweb-1\n");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn ssh_passwords() {
        let s = Settings { ssh_passwords: true, ..Default::default() };
        assert!(!s.is_empty() && !s.needs_user());
        assert_eq!(s.label(), "SSH password logins");
        assert!(finish(&s).contains("sshd_config.d") && !finish(&Settings::default()).contains("sshd"));
        // settings kept by earlier versions do not have it
        let old: Settings = serde_json::from_str(r#"{"user":"ann","set_password":true}"#).unwrap();
        assert!(!old.ssh_passwords);
    }

    #[test]
    fn not_twice() {
        assert_eq!(all().since(&Settings::default()), all());
        let mut s = all();
        s.packages.push("vim".into());
        let left = s.since(&all());
        assert_eq!((left.packages, left.script, left.hostname), (vec!["vim".to_string()], None, s.hostname));
    }

    #[test]
    fn host_names() {
        for (vm, h) in [("lab-01", "lab-01"), ("my_vm", "my-vm"), ("_x_", "x"), ("a.b-.c", "a.b.c"), ("__", "vm")] {
            assert_eq!(hostname_for(vm), h);
        }
        for vm in ["a".repeat(64), "x_".repeat(32), "9.".repeat(32)] {
            assert!(valid_hostname(&hostname_for(&vm)), "{vm}");
        }
    }

    #[test]
    fn kept() {
        let db = crate::db::open_memory().unwrap();
        let id = "0F8A2C1E-1111-2222-3333-444455556666";
        assert_eq!(of_vm(&db, id).unwrap(), None);
        keep_for_vm(&db, id, Some(&all())).unwrap();
        assert_eq!(after_reset(&db, &id.to_lowercase(), "x").unwrap(), Some(all()));
        keep_for_vm(&db, id, Some(&Settings::default())).unwrap();
        assert_eq!(of_vm(&db, id).unwrap(), None);
    }

    #[test]
    fn a_persons_own_user() {
        for (a, u) in [("user1", "user1"), ("Ann", "ann"), ("a12b345@student.example.org", "a12b345")] {
            assert_eq!(guest_name(a).unwrap(), u);
        }
        for a in ["root", "Root@x", "1234567", "@x", "a'b", &"a".repeat(33)] {
            assert!(guest_name(a).is_err(), "{a}");
        }
        let ann = Person::new("Ann@x.org", "Ann: O'Neil", Secret("pw".into()), true).unwrap();
        assert_eq!((ann.name.as_str(), ann.full_name.as_str()), ("ann", "Ann  O'Neil"));
        ann.check().unwrap();
        assert!(Person { name: "a;b".into(), ..ann.clone() }.check().is_err() && Person { password: Secret(String::new()), ..ann.clone() }.check().is_err());
        assert!(ann.make().contains("usermod -aG") && !Person { sudo: false, ..ann }.make().contains("-aG"));
    }

    #[test]
    fn the_guests_scripts_are_shell() {
        let ann = Person::new("ann", "Zoë O'Neil", Secret("pw".into()), true).unwrap();
        for t in [ann.checks(&all()), ann.checks(&Settings::default()), ann.make(), checks(&all()), finish(&all()), FIRST_START.into(), checks(&Settings::default()), finish(&Settings::default()), script_text("echo a\r\necho b")] {
            let mut c = std::process::Command::new("sh").args(["-n", "/dev/stdin"]).stdin(std::process::Stdio::piped()).spawn().unwrap();
            std::io::Write::write_all(c.stdin.as_mut().unwrap(), t.as_bytes()).unwrap();
            drop(c.stdin.take());
            assert!(c.wait().unwrap().success(), "{t}");
        }
        assert_eq!(script_text("#!/usr/bin/python3\nprint(1)\n"), "#!/usr/bin/python3\nprint(1)\n");
        assert_eq!(script_text("a\r\nb"), "#!/bin/sh\na\nb\n");
    }
}
