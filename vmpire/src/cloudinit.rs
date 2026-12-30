//! cloud-init, for VMs made from cloud images.
//!
//! A cloud image is a disk with an installed system that sets itself up
//! the first time it starts: its cloud-init service reads settings (who
//! may log in, packages, a script) from a "data source". VMpire uses the
//! NoCloud data source's seed folder, which is read from the VM's own disk:
//! when it makes (or resets) such a VM, the helper service writes
//! `meta-data` and `user-data` into /var/lib/cloud/seed/nocloud on the
//! VM's overlay, before the VM ever starts. The template's own image is
//! told to look there (and nowhere else) when it is imported.
//!
//! The host name and time zone are set by VMpire as for any Linux VM, so
//! user-data asks cloud-init to leave the host name alone.

use crate::customize::Settings;
use anyhow::{Result, bail};

/// Where cloud-init's NoCloud data source looks on the VM's own disk.
pub const SEED: &str = "/var/lib/cloud/seed/nocloud";

/// Put into a template's image when it is imported.
pub const DATASOURCE_FILE: &str = "/etc/cloud/cloud.cfg.d/90-vmpire.cfg";

pub const DATASOURCE: &str = "\
# Written by VMpire when this image was imported as a template.
# cloud-init reads this VM's settings from the files VMpire puts in
# /var/lib/cloud/seed/nocloud (the NoCloud data source), and looks
# nowhere else: there is no cloud here to ask.
datasource_list: [ NoCloud, None ]

# VMpire sets the host name itself (here, not in user-data: cloud-init
# sets it early, before it has read user-data).
preserve_hostname: true
";

/// In a guest that is not to grow its file system by itself. cloud-init does
/// that at every start, so growing just the disk needs this.
pub const NO_GROW_FILE: &str = "/etc/cloud/cloud.cfg.d/91-vmpire-no-grow.cfg";

/// Run in the guest's system: nothing in it grows the root partition or its
/// file system. Debian's and others' images also do that before cloud-init
/// starts, with cloud-utils' "growroot", which has a switch of its own.
/// Others, such as Fedora Server's, have systemd-repart grow the partition
/// at every start: its definitions are put aside (those of /etc renamed,
/// those of /usr/lib masked, with a list of the masks).
pub const NO_GROW: &str = "\
#!/bin/sh
set -e
umask 022
if [ -d /etc/cloud/cloud.cfg.d ]; then cat > /etc/cloud/cloud.cfg.d/91-vmpire-no-grow.cfg << 'END'
# Written by VMpire when this VM's disk was grown without its partition:
# cloud-init leaves the partition and the file system as they are. VMpire
# removes this file, and /etc/growroot-disabled, when the disk is next grown
# with its partition; without them the partition and file system are made to
# fill the disk at the next start.
growpart:
  mode: \"off\"
resize_rootfs: false
END
fi
if [ -d /etc/cloud/cloud.cfg.d ] && [ ! -e /etc/growroot-disabled ]; then
  echo 'Written by VMpire; see /etc/cloud/cloud.cfg.d/91-vmpire-no-grow.cfg' > /etc/growroot-disabled
fi
d=/etc/repart.d
for f in $d/*.conf; do
  [ -f \"$f\" ] || continue
  mv \"$f\" \"$f.vmpire-off\"
  touch $d/vmpire-no-grow
done
for f in /usr/lib/repart.d/*.conf; do
  n=$d/${f##*/}
  if [ ! -f \"$f\" ] || [ -e \"$n\" ] || [ -L \"$n\" ]; then continue; fi
  mkdir -p $d
  ln -s /dev/null \"$n\"
  echo \"${f##*/}\" >> $d/vmpire-no-grow
done
";

/// There while VMpire has put systemd-repart's definitions aside.
pub const NO_REPART_FILE: &str = "/etc/repart.d/vmpire-no-grow";

/// The opposite: takes away what NO_GROW wrote (not what others did).
pub const GROW_AGAIN: &str = "\
#!/bin/sh
rm -f /etc/cloud/cloud.cfg.d/91-vmpire-no-grow.cfg
if grep -qs '^Written by VMpire' /etc/growroot-disabled; then rm -f /etc/growroot-disabled; fi
d=/etc/repart.d
if [ -f $d/vmpire-no-grow ]; then
  while read -r n; do [ -L \"$d/$n\" ] && rm -f \"$d/$n\"; done < $d/vmpire-no-grow
  for f in $d/*.conf.vmpire-off; do
    if [ -f \"$f\" ] && [ ! -e \"${f%.vmpire-off}\" ]; then mv \"$f\" \"${f%.vmpire-off}\"; fi
  done
  rm -f $d/vmpire-no-grow
fi
exit 0
";

/// Where user-data's script is put in the guest; cloud-init runs it.
const SCRIPT: &str = "/var/lib/vmpire/script";

/// What a cloud image's guest needs that others do not: someone to log in
/// as. Cloud images have no passwords and no root login.
pub fn check(s: &Settings, password: bool) -> Result<()> {
    let user = s.user.trim();
    if user.is_empty() || user == "root" {
        bail!("cloud images need a user (not root) to create: give one, with a password or an SSH key");
    }
    if !password && s.ssh_keys.is_empty() {
        bail!("give the user {user} a password or an SSH key: a cloud image has neither, so nobody could log in");
    }
    Ok(())
}

/// A password as /etc/shadow keeps it (SHA-512 crypt): the guest never
/// gets the password itself.
pub fn hash(password: &str) -> Result<String> {
    let p = sha_crypt::Sha512Params::new(sha_crypt::ROUNDS_DEFAULT).map_err(|e| anyhow::anyhow!("{e:?}"))?;
    sha_crypt::sha512_simple(password, &p).map_err(|e| anyhow::anyhow!("cannot hash the password: {e:?}"))
}

/// A YAML string (JSON's quoting is YAML's too).
fn q(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

/// The seed's meta-data: which instance this is (cloud-init sets the guest
/// up again when that changes) and its host name.
pub fn meta_data(instance: &str, hostname: Option<&str>) -> String {
    let mut t = format!("instance-id: {}\n", q(instance));
    if let Some(h) = hostname {
        t += &format!("local-hostname: {}\n", q(h));
    }
    t
}

/// The seed's user-data: a #cloud-config document. `hash` is the user's
/// password, hashed; without one the password is locked (SSH keys only).
pub fn user_data(s: &Settings, hash: Option<&str>) -> String {
    let mut t = String::from(
        "#cloud-config\n\
         # Written by VMpire when this VM was made (or reset). cloud-init reads it\n\
         # once, the first time the VM starts. See \"cloud-init\" in VMpire's\n\
         # User's Guide; what cloud-init did is in /var/log/cloud-init.log and\n\
         # /var/log/cloud-init-output.log.\n\
         \n\
         # VMpire sets the host name itself.\n\
         preserve_hostname: true\n",
    );
    let u = s.user.trim();
    t += "\n# The user to log in as. The image's usual user (such as fedora or debian)\n# is not made.\nusers:\n";
    t += &format!("  - name: {}\n    shell: /bin/bash\n", q(u));
    match hash {
        Some(h) => {
            t += "    # sudo asks for the user's password\n    sudo: \"ALL=(ALL) ALL\"\n    lock_passwd: false\n";
            t += &format!("    hashed_passwd: {}\n", q(h));
        }
        None => {
            t += "    # no password: SSH keys only, and sudo asks for none\n    sudo: \"ALL=(ALL) NOPASSWD:ALL\"\n    lock_passwd: true\n";
        }
    }
    if !s.ssh_keys.is_empty() {
        t += "    ssh_authorized_keys:\n";
        for k in &s.ssh_keys {
            t += &format!("      - {}\n", q(k));
        }
    }
    if s.ssh_passwords {
        t += "\n# The SSH server takes passwords too (most images: keys only).\nssh_pwauth: true\n";
    }
    if !s.packages.is_empty() {
        t += "\n# Installed at the first start, from the network.\npackages:\n";
        for p in &s.packages {
            t += &format!("  - {}\n", q(p));
        }
    }
    if let Some(script) = &s.script {
        t += &format!(
            "\n# The script, run once at the end of the first start (after the packages).\n\
             write_files:\n  - path: {SCRIPT}\n    permissions: \"0700\"\n    content: {}\nruncmd:\n  - [{SCRIPT}]\n",
            q(&crate::customize::script_text(script))
        );
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIEXAMPLEEXAMPLEEXAMPLEEXAMPLE ann@example";

    #[test]
    fn needs_someone_to_log_in() {
        let mut s = Settings { user: "root".into(), ..Default::default() };
        assert!(check(&s, true).is_err(), "not root");
        s.user = "ann".into();
        assert!(check(&s, false).is_err(), "a password or a key");
        assert!(check(&s, true).is_ok());
        s.ssh_keys = vec![KEY.into()];
        assert!(check(&s, false).is_ok());
    }

    #[test]
    fn password_hash() {
        let h = hash("cloud test 1").unwrap();
        assert!(h.starts_with("$6$"));
        assert!(sha_crypt::sha512_check("cloud test 1", &h).is_ok());
        assert_ne!(h, hash("cloud test 1").unwrap(), "a new salt each time");
    }

    #[test]
    fn not_growing() {
        assert!(NO_GROW.contains(NO_GROW_FILE) && GROW_AGAIN.contains(NO_GROW_FILE));
        // run for real, in a folder that stands for the guest
        let dir = std::env::temp_dir().join(format!("vmpire-grow-{}", std::process::id()));
        let etc = dir.join("etc");
        std::fs::create_dir_all(etc.join("cloud/cloud.cfg.d")).unwrap();
        let usr = dir.join("lib");
        let run = |t: &str| {
            let t = t.replace("/etc/", &format!("{}/", etc.display())).replace("/usr/lib/", &format!("{}/", usr.display()));
            assert!(std::process::Command::new("sh").arg("-c").arg(t).status().unwrap().success());
        };
        let (cfg, own) = (etc.join("cloud/cloud.cfg.d/91-vmpire-no-grow.cfg"), etc.join("growroot-disabled"));
        run(NO_GROW);
        assert!(std::fs::read_to_string(&cfg).unwrap().ends_with("growpart:\n  mode: \"off\"\nresize_rootfs: false\n") && own.exists());
        run(NO_GROW);
        run(GROW_AGAIN);
        assert!(!cfg.exists() && !own.exists());
        // (somebody else's stays)
        std::fs::write(&own, "").unwrap();
        run(NO_GROW);
        run(GROW_AGAIN);
        assert!(!cfg.exists() && own.exists());
        // systemd-repart's definitions, with no cloud-init there
        std::fs::remove_dir_all(etc.join("cloud")).unwrap();
        std::fs::remove_file(&own).unwrap();
        for d in [&etc, &usr] {
            std::fs::create_dir_all(d.join("repart.d")).unwrap();
        }
        let (a, b, masks) = (etc.join("repart.d/50-root.conf"), usr.join("repart.d/60-home.conf"), etc.join("repart.d/60-home.conf"));
        std::fs::write(&a, "root").unwrap();
        std::fs::write(&b, "home").unwrap();
        for _ in 0..2 {
            run(NO_GROW);
            assert!(!a.exists() && masks.is_symlink() && b.exists() && !own.exists() && !cfg.exists());
            assert_eq!(std::fs::read_to_string(etc.join("repart.d/vmpire-no-grow")).unwrap(), "60-home.conf\n");
        }
        run(GROW_AGAIN);
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "root");
        assert_eq!(std::fs::read_dir(etc.join("repart.d")).unwrap().count(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn seed() {
        let s = Settings {
            user: "ann".into(),
            set_password: true,
            ssh_keys: vec![KEY.into()],
            ssh_passwords: true,
            packages: vec!["tree".into(), "httpd".into()],
            script: Some("echo \"hi: there\"\r\nexit 0".into()),
            ..Default::default()
        };
        let u = user_data(&s, Some("$6$salt$hash"));
        assert!(u.starts_with("#cloud-config\n"));
        assert!(u.contains("  - name: \"ann\"\n") && u.contains("hashed_passwd: \"$6$salt$hash\"") && u.contains("lock_passwd: false"));
        assert!(u.contains(&format!("      - \"{KEY}\"\n")));
        assert!(u.contains("  - \"tree\"\n  - \"httpd\"\n"));
        assert!(u.contains("content: \"#!/bin/sh\\necho \\\"hi: there\\\"\\nexit 0\\n\""), "{u}");
        assert!(u.contains("runcmd:\n  - [/var/lib/vmpire/script]\n"));
        assert!(u.contains("\nssh_pwauth: true\n"));
        let keys_only = user_data(&Settings { set_password: false, ssh_passwords: false, script: None, packages: vec![], ..s }, None);
        assert!(keys_only.contains("lock_passwd: true") && keys_only.contains("NOPASSWD") && !keys_only.contains("hashed_passwd"));
        assert!(!keys_only.contains("runcmd") && !keys_only.contains("packages:") && !keys_only.contains("ssh_pwauth"));
        assert_eq!(meta_data("4a0f", Some("web-01")), "instance-id: \"4a0f\"\nlocal-hostname: \"web-01\"\n");
        assert_eq!(meta_data("4a0f", None), "instance-id: \"4a0f\"\n");
    }
}
