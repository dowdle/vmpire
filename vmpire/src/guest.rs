//! What the guest itself reports, through the QEMU guest agent (libvirt's
//! guest-info and interface-address calls), or libvirt's DHCP leases
//! when there is no agent.

use crate::hv::{Hypervisor, err};
use anyhow::{Result, anyhow};
use std::ffi::CStr;
use virt::domain::Domain;
use virt::sys;

#[derive(Debug, Clone, Default)]
pub struct GuestInfo {
    pub running: bool,
    /// Why the agent gave nothing (not installed, not running...).
    pub agent_error: Option<String>,
    pub os: Option<String>,
    pub kernel: Option<String>,
    pub hostname: Option<String>,
    pub timezone: Option<String>,
    pub users: Vec<String>,
    pub interfaces: Vec<GuestNic>,
    /// The addresses came from DHCP leases, not the agent.
    pub from_leases: bool,
    /// The VM's OS kind is Windows (for the install hint).
    pub windows: bool,
    /// It has a user-mode (passt) network card: its addresses mirror the
    /// host's and cannot be reached from the host.
    pub user_net: bool,
}

#[derive(Debug, Clone)]
pub struct GuestNic {
    pub name: String,
    pub mac: String,
    /// "address/prefix"
    pub addrs: Vec<String>,
}

impl GuestInfo {
    pub fn agent(&self) -> bool {
        self.agent_error.is_none()
    }
    /// IPv4 and global IPv6 addresses, without loopback and link-local.
    pub fn addresses(&self) -> Vec<String> {
        self.interfaces.iter().flat_map(|n| n.addrs.iter().map(|a| a.split('/').next().unwrap_or(a).to_string())).collect()
    }
}

/// Typed parameters from libvirt as (name, text) pairs.
fn typed_params(d: &Domain, types: u32) -> Result<Vec<(String, String)>> {
    let mut params: sys::virTypedParameterPtr = std::ptr::null_mut();
    let mut n: std::os::raw::c_int = 0;
    // SAFETY: libvirt fills params with n entries that we read and free.
    unsafe {
        if sys::virDomainGetGuestInfo(d.as_ptr(), types, &mut params, &mut n, 0) < 0 {
            return Err(err(virt::error::Error::last_error()));
        }
        let mut out = Vec::with_capacity(n as usize);
        for p in std::slice::from_raw_parts(params, n as usize) {
            let field = CStr::from_ptr(p.field.as_ptr()).to_string_lossy().into_owned();
            let value = match p.type_ as u32 {
                sys::VIR_TYPED_PARAM_STRING if !p.value.s.is_null() => CStr::from_ptr(p.value.s).to_string_lossy().into_owned(),
                sys::VIR_TYPED_PARAM_INT => p.value.i.to_string(),
                sys::VIR_TYPED_PARAM_UINT => p.value.ui.to_string(),
                sys::VIR_TYPED_PARAM_LLONG => p.value.l.to_string(),
                sys::VIR_TYPED_PARAM_ULLONG => p.value.ul.to_string(),
                sys::VIR_TYPED_PARAM_BOOLEAN => (p.value.b != 0).to_string(),
                _ => continue,
            };
            out.push((field, value));
        }
        sys::virTypedParamsFree(params, n);
        Ok(out)
    }
}

/// Builds the guest information from libvirt's typed parameters.
pub fn from_params(params: &[(String, String)]) -> GuestInfo {
    let get = |k: &str| params.iter().find(|p| p.0 == k).map(|p| p.1.trim().to_string()).filter(|v| !v.is_empty());
    let os = get("os.pretty-name").or_else(|| match (get("os.name"), get("os.version")) {
        (Some(n), Some(v)) => Some(format!("{n} {v}")),
        (n, _) => n,
    });
    let kernel = get("os.kernel-release");
    let timezone = get("timezone.name").map(|z| match get("timezone.offset").and_then(|o| o.parse::<i64>().ok()) {
        Some(o) => format!("{z} (UTC{}{:02}:{:02})", if o < 0 { '-' } else { '+' }, o.abs() / 3600, o.abs() % 3600 / 60),
        None => z,
    });
    let count = get("user.count").and_then(|c| c.parse::<usize>().ok()).unwrap_or(0);
    let mut users: Vec<String> = (0..count)
        .filter_map(|i| {
            let name = get(&format!("user.{i}.name"))?;
            Some(match get(&format!("user.{i}.domain")) {
                Some(dom) => format!("{dom}\\{name}"),
                None => name,
            })
        })
        .collect();
    users.sort();
    users.dedup();
    GuestInfo { os, kernel, hostname: get("hostname"), timezone, users, ..Default::default() }
}

fn useful(addr: &str) -> bool {
    !(addr.starts_with("127.") || addr == "::1" || addr.to_ascii_lowercase().starts_with("fe80:"))
}

impl Hypervisor {
    /// What the guest reports. Never fails for a missing agent: that is
    /// `agent_error`.
    pub fn guest(&self, uuid: &str) -> Result<GuestInfo> {
        self.with(|c| {
            let d = c.lookup_domain_by_uuid_string(uuid).map_err(|_| anyhow!("no such VM"))?;
            let running = crate::hv::summary(&d)?.state == crate::hv::VmState::Running;
            let xml = d.xml_desc(sys::VIR_DOMAIN_XML_INACTIVE).unwrap_or_default();
            let windows = xml.contains(">windows") && xml.contains("vmpire:os");
            let user_net = xml.contains("<interface type='user'") || xml.contains("<interface type=\"user\"");
            if !running {
                return Ok(GuestInfo { running: false, windows, user_net, ..Default::default() });
            }
            let types = sys::VIR_DOMAIN_GUEST_INFO_OS
                | sys::VIR_DOMAIN_GUEST_INFO_HOSTNAME
                | sys::VIR_DOMAIN_GUEST_INFO_TIMEZONE
                | sys::VIR_DOMAIN_GUEST_INFO_USERS;
            let mut info = match typed_params(&d, types) {
                Ok(p) => from_params(&p),
                Err(e) => GuestInfo { agent_error: Some(agent_reason(&format!("{e:#}"))), ..Default::default() },
            };
            info.running = true;
            info.windows = windows;
            info.user_net = user_net;
            let nics = if info.agent() {
                d.interface_addresses(sys::VIR_DOMAIN_INTERFACE_ADDRESSES_SRC_AGENT, 0).ok()
            } else {
                None
            };
            let nics = match nics {
                Some(n) => n,
                None => {
                    info.from_leases = true;
                    d.interface_addresses(sys::VIR_DOMAIN_INTERFACE_ADDRESSES_SRC_LEASE, 0).unwrap_or_default()
                }
            };
            info.interfaces = nics
                .into_iter()
                .filter(|n| n.name != "lo" && !n.name.to_ascii_lowercase().contains("loopback"))
                .map(|n| GuestNic {
                    name: n.name,
                    mac: n.hwaddr.unwrap_or_default(),
                    addrs: n.addrs.into_iter().filter(|a| useful(&a.addr)).map(|a| format!("{}/{}", a.addr, a.prefix)).collect(),
                })
                .filter(|n| !n.addrs.is_empty() || !info.from_leases)
                .collect();
            Ok(info)
        })
    }
}

/// libvirt's agent errors, said plainly.
fn agent_reason(e: &str) -> String {
    if e.contains("not connected") || e.contains("not configured") {
        "The guest agent is not running in this VM.".into()
    } else if e.contains("not responding") || e.contains("timeout") || e.contains("timed out") {
        "The guest agent did not answer in time.".into()
    } else if e.contains("unsupported") || e.contains("not supported") {
        "This VM's guest agent or libvirt is too old to report guest information.".into()
    } else {
        format!("The guest agent gave no information ({e}).")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guest_params() {
        let p: Vec<(String, String)> = [
            ("hostname", "web1"),
            ("os.id", "fedora"),
            ("os.name", "Fedora Linux"),
            ("os.pretty-name", "Fedora Linux 45 (Workstation Edition)"),
            ("os.kernel-release", "7.3.8-300.fc45.x86_64"),
            ("timezone.name", "MST"),
            ("timezone.offset", "-25200"),
            ("user.count", "3"),
            ("user.0.name", "alice"),
            ("user.1.name", "bob"),
            ("user.1.domain", "LAB"),
            ("user.2.name", "alice"),
        ]
        .iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect();
        let g = from_params(&p);
        assert_eq!(g.os.as_deref(), Some("Fedora Linux 45 (Workstation Edition)"));
        assert_eq!(g.hostname.as_deref(), Some("web1"));
        assert_eq!(g.timezone.as_deref(), Some("MST (UTC-07:00)"));
        assert_eq!(g.users, vec!["LAB\\bob".to_string(), "alice".to_string()]);
        assert!(useful("192.168.122.5") && !useful("fe80::1") && !useful("127.0.0.1"));
        assert!(agent_reason("Guest agent is not responding: QEMU guest agent is not connected").contains("not running"));
    }
}
