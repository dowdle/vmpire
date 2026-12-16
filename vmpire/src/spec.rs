//! What the New VM form asks for, and the libvirt domain XML made from it.

use anyhow::{Result, bail};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OsKind {
    /// Modern Linux: virtio everywhere.
    Linux,
    /// Windows 11 / Server 2025: UEFI with Secure Boot and a TPM.
    Windows11,
    /// Windows 10 and older Windows Server.
    Windows,
    /// Anything else: conservative emulated hardware.
    Other,
}

impl OsKind {
    pub const ALL: [OsKind; 4] = [OsKind::Linux, OsKind::Windows11, OsKind::Windows, OsKind::Other];

    pub fn slug(self) -> &'static str {
        match self {
            OsKind::Linux => "linux",
            OsKind::Windows11 => "windows11",
            OsKind::Windows => "windows",
            OsKind::Other => "other",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            OsKind::Linux => "Linux",
            OsKind::Windows11 => "Windows 11 / Server 2025",
            OsKind::Windows => "Windows 10 / older Windows Server",
            OsKind::Other => "Other",
        }
    }

    pub fn parse(s: &str) -> Option<OsKind> {
        OsKind::ALL.into_iter().find(|o| o.slug() == s)
    }

    fn windows(self) -> bool {
        matches!(self, OsKind::Windows11 | OsKind::Windows)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Firmware {
    Uefi,
    UefiSecureBoot,
    Bios,
}

impl Firmware {
    pub const ALL: [Firmware; 3] = [Firmware::Uefi, Firmware::UefiSecureBoot, Firmware::Bios];

    pub fn slug(self) -> &'static str {
        match self {
            Firmware::Uefi => "uefi",
            Firmware::UefiSecureBoot => "uefi-secure",
            Firmware::Bios => "bios",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Firmware::Uefi => "UEFI",
            Firmware::UefiSecureBoot => "UEFI with Secure Boot",
            Firmware::Bios => "BIOS (legacy)",
        }
    }

    pub fn parse(s: &str) -> Option<Firmware> {
        Firmware::ALL.into_iter().find(|f| f.slug() == s)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Net {
    None,
    /// A libvirt virtual network (such as "default").
    Network(String),
    /// A bridge of the host (such as "br0"), which puts the VM on its network.
    Bridge(String),
    /// User-mode networking through passt: outgoing access, no setup.
    User,
}

#[derive(Debug, Clone)]
pub struct VmSpec {
    pub name: String,
    pub os: OsKind,
    pub firmware: Firmware,
    pub vcpus: u32,
    pub cpu: crate::cpu::CpuType,
    pub memory_mib: u64,
    pub disk_gib: u64,
    pub net: Net,
    /// Path of the installation ISO, if any.
    pub iso: Option<String>,
    pub tpm: bool,
    /// Its memory is never merged with other VMs' (KSM).
    pub never_share: bool,
    /// It gives memory it has freed back to the host.
    pub give_back: bool,
}

pub fn valid_vm_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.starts_with(['.', '-'])
        && name.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

impl VmSpec {
    /// Windows 11 needs Secure Boot and a TPM: the form's choices are
    /// adjusted rather than refused.
    pub fn normalized(mut self) -> VmSpec {
        if self.os == OsKind::Windows11 {
            self.firmware = Firmware::UefiSecureBoot;
            self.tpm = true;
        }
        self
    }

    pub fn check(&self) -> Result<()> {
        if !valid_vm_name(&self.name) {
            bail!("VM names may use letters, digits and . _ - (up to 64, not starting with . or -)");
        }
        if !(1..=256).contains(&self.vcpus) {
            bail!("CPUs must be between 1 and 256");
        }
        if !(128..=4 * 1024 * 1024).contains(&self.memory_mib) {
            bail!("memory must be between 128 MiB and 4 TiB");
        }
        if !(1..=64 * 1024).contains(&self.disk_gib) {
            bail!("the disk must be between 1 GiB and 64 TiB");
        }
        Ok(())
    }

    /// The domain XML, with the VM's disk at `disk_path`.
    pub fn domain_xml(&self, disk_path: &str) -> String {
        let win = self.os.windows();
        let virtio = self.os == OsKind::Linux;
        let mut x = String::new();
        x += "<domain type='kvm'>\n";
        x += &format!("  <name>{}</name>\n", esc(&self.name));
        x += "  <metadata><vmpire:vm xmlns:vmpire='https://github.com/dowdle/vmpire'>";
        x += &format!("<vmpire:os>{}</vmpire:os></vmpire:vm></metadata>\n", self.os.slug());
        x += &format!("  <memory unit='MiB'>{}</memory>\n", self.memory_mib);
        if self.never_share {
            x += "  <memoryBacking><nosharepages/></memoryBacking>\n";
        }
        x += &format!("  <vcpu>{}</vcpu>\n", self.vcpus);
        // os
        match self.firmware {
            Firmware::Bios => x += "  <os>\n",
            _ => x += "  <os firmware='efi'>\n",
        }
        x += "    <type arch='x86_64' machine='q35'>hvm</type>\n";
        match self.firmware {
            Firmware::Uefi => {
                x += "    <firmware><feature enabled='no' name='secure-boot'/></firmware>\n";
            }
            Firmware::UefiSecureBoot => {
                x += "    <firmware><feature enabled='yes' name='enrolled-keys'/><feature enabled='yes' name='secure-boot'/></firmware>\n";
            }
            Firmware::Bios => {}
        }
        x += "  </os>\n";
        // features
        x += "  <features><acpi/><apic/>";
        if self.firmware == Firmware::UefiSecureBoot {
            x += "<smm state='on'/>";
        }
        if win {
            x += "\n    <hyperv mode='custom'><relaxed state='on'/><vapic state='on'/><spinlocks state='on' retries='8191'/>\
                  <vpindex state='on'/><runtime state='on'/><synic state='on'/><stimer state='on'/>\
                  <frequencies state='on'/><tlbflush state='on'/><ipi state='on'/></hyperv>\n  ";
        }
        x += "</features>\n";
        x += &format!("  {}\n", self.cpu.xml(""));
        if win {
            x += "  <clock offset='localtime'><timer name='rtc' tickpolicy='catchup'/><timer name='pit' tickpolicy='delay'/>\
                  <timer name='hpet' present='no'/><timer name='hypervclock' present='yes'/></clock>\n";
        } else {
            x += "  <clock offset='utc'><timer name='rtc' tickpolicy='catchup'/><timer name='pit' tickpolicy='delay'/>\
                  <timer name='hpet' present='no'/></clock>\n";
        }
        x += "  <pm><suspend-to-mem enabled='no'/><suspend-to-disk enabled='no'/></pm>\n";
        x += "  <devices>\n";
        // the main disk boots first; an empty disk falls through to the CD
        let (disk_dev, disk_bus, cd_dev) = if virtio { ("vda", "virtio", "sda") } else { ("sda", "sata", "sdb") };
        x += &format!(
            "    <disk type='file' device='disk'><driver name='qemu' type='qcow2' discard='unmap'/>\
             <source file='{}'/><target dev='{disk_dev}' bus='{disk_bus}'/><boot order='1'/></disk>\n",
            esc(disk_path)
        );
        x += "    <disk type='file' device='cdrom'><driver name='qemu' type='raw'/>";
        if let Some(iso) = &self.iso {
            x += &format!("<source file='{}'/>", esc(iso));
        }
        x += &format!("<target dev='{cd_dev}' bus='sata'/><readonly/><boot order='2'/></disk>\n");
        // network
        let nic = if virtio { "virtio" } else { "e1000e" };
        match &self.net {
            Net::None => {}
            Net::Network(n) => {
                x += &format!("    <interface type='network'><source network='{}'/><model type='{nic}'/></interface>\n", esc(n));
            }
            Net::Bridge(b) => {
                x += &format!("    <interface type='bridge'><source bridge='{}'/><model type='{nic}'/></interface>\n", esc(b));
            }
            Net::User => {
                x += &format!("    <interface type='user'><backend type='passt'/><model type='{nic}'/></interface>\n");
            }
        }
        // display: VNC with no listening socket; the console reaches it through libvirt
        x += "    <graphics type='vnc'><listen type='none'/></graphics>\n";
        x += &format!("    <video><model type='{}'/></video>\n", if virtio { "virtio" } else { "vga" });
        x += "    <controller type='usb' model='qemu-xhci'/>\n";
        x += "    <input type='tablet' bus='usb'/>\n";
        x += "    <channel type='unix'><target type='virtio' name='org.qemu.guest_agent.0'/></channel>\n";
        if self.tpm {
            x += "    <tpm model='tpm-crb'><backend type='emulator' version='2.0'/></tpm>\n";
        }
        if virtio {
            x += "    <rng model='virtio'><backend model='random'>/dev/urandom</backend></rng>\n";
        }
        x += if self.give_back { "    <memballoon model='virtio' freePageReporting='on'/>\n" } else { "    <memballoon model='virtio'/>\n" };
        x += "  </devices>\n</domain>\n";
        x
    }
}

/// Escapes text for XML attributes and content.
pub fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o += "&amp;",
            '<' => o += "&lt;",
            '>' => o += "&gt;",
            '\'' => o += "&apos;",
            '"' => o += "&quot;",
            c => o.push(c),
        }
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(os: OsKind) -> VmSpec {
        VmSpec {
            name: "web-1".into(),
            os,
            firmware: Firmware::Uefi,
            vcpus: 2,
            cpu: Default::default(),
            memory_mib: 2048,
            disk_gib: 20,
            net: Net::Network("default".into()),
            iso: Some("/isos/a&b.iso".into()),
            tpm: false,
            never_share: false,
            give_back: true,
        }
    }

    #[test]
    fn xml() {
        let l = spec(OsKind::Linux).domain_xml("/img/web-1.qcow2");
        assert!(l.contains("bus='virtio'") && l.contains("<model type='virtio'/>"));
        assert!(l.contains("/isos/a&amp;b.iso"));
        assert!(l.contains("<listen type='none'/>"));
        assert!(roxmltree::Document::parse(&l).is_ok());
        assert!(l.contains("freePageReporting='on'") && !l.contains("nosharepages"));
        let mut b = spec(OsKind::Linux);
        b.never_share = true;
        b.net = Net::Bridge("br0".into());
        let b = b.domain_xml("/img/web-1.qcow2");
        assert!(b.contains("<interface type='bridge'><source bridge='br0'/><model type='virtio'/>"));
        assert!(b.contains("<nosharepages/>"));
        assert!(roxmltree::Document::parse(&b).is_ok());
        let w = spec(OsKind::Windows11).normalized();
        assert_eq!(w.firmware, Firmware::UefiSecureBoot);
        let w = w.domain_xml("/img/w.qcow2");
        assert!(w.contains("<tpm") && w.contains("secure-boot") && w.contains("<hyperv") && w.contains("bus='sata'"));
        assert!(roxmltree::Document::parse(&w).is_ok());
        assert!(!valid_vm_name("bad name") && !valid_vm_name("-x") && valid_vm_name("ok.vm_1"));
    }
}
