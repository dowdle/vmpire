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
    /// The os-release ID, such as "fedora" ("mswindows" for Windows).
    pub os_id: Option<String>,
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
    /// It has network cards that are not user-mode.
    pub other_net: bool,
    /// Addresses the host might reach the guest at: those of network
    /// cards that are not user-mode, IPv4 first.
    pub reachable: Vec<std::net::IpAddr>,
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
        let out = read_params(params, n);
        sys::virTypedParamsFree(params, n);
        Ok(out)
    }
}

/// libvirt's typed parameters, as text.
///
/// # Safety
/// `params` must point to `n` valid parameters.
pub(crate) unsafe fn read_params(params: sys::virTypedParameterPtr, n: i32) -> Vec<(String, String)> {
    if params.is_null() || n <= 0 {
        return vec![];
    }
    // SAFETY: the caller's promise.
    unsafe {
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
        out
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
    GuestInfo { os, os_id: get("os.id"), kernel, hostname: get("hostname"), timezone, users, ..Default::default() }
}

fn useful(addr: &str) -> bool {
    !(addr.starts_with("127.") || addr == "::1" || addr.to_ascii_lowercase().starts_with("fe80:"))
}

/// Entanglement's server program, the same path in all its packages.
const ENTANGLEMENT_SERVER: &str = "/usr/bin/entanglement-agent";

impl Hypervisor {
    /// Whether Entanglement's server is installed in the running guest. Its
    /// client connects over SSH, so without entanglement-web nothing on the
    /// network tells; the guest agent is asked to open the program for
    /// reading (nothing is read or run). False when the agent cannot say.
    pub fn has_entanglement(&self, uuid: &str) -> Result<bool> {
        self.with(|c| {
            let d = c.lookup_domain_by_uuid_string(uuid).map_err(|_| anyhow!("no such VM"))?;
            let open = serde_json::json!({"execute": "guest-file-open", "arguments": {"path": ENTANGLEMENT_SERVER, "mode": "r"}});
            let Ok(answer) = d.qemu_agent_command(&open.to_string(), AGENT_SECONDS, 0) else { return Ok(false) };
            let Some(handle) = file_handle(&answer) else { return Ok(false) };
            let close = serde_json::json!({"execute": "guest-file-close", "arguments": {"handle": handle}});
            if let Err(e) = d.qemu_agent_command(&close.to_string(), AGENT_SECONDS, 0) {
                eprintln!("vmpired: the guest agent of {uuid} did not close a file: {}", e.message());
            }
            Ok(true)
        })
    }

    /// What the guest reports. Never fails for a missing agent: that is
    /// `agent_error`.
    pub fn guest(&self, uuid: &str) -> Result<GuestInfo> {
        self.with(|c| {
            let d = c.lookup_domain_by_uuid_string(uuid).map_err(|_| anyhow!("no such VM"))?;
            let running = crate::hv::summary(&d)?.state == crate::hv::VmState::Running;
            let xml = d.xml_desc(sys::VIR_DOMAIN_XML_INACTIVE).unwrap_or_default();
            let windows = xml.contains(">windows") && xml.contains("vmpire:os");
            let live = d.xml_desc(0).unwrap_or_default();
            let user_net = xml.contains("<interface type='user'") || xml.contains("<interface type=\"user\"");
            let other_net = roxmltree::Document::parse(&xml)
                .map(|doc| doc.descendants().any(|n| n.has_tag_name("interface") && n.attribute("type") != Some("user")))
                .unwrap_or(false);
            if !running {
                return Ok(GuestInfo { running: false, windows, user_net, other_net, ..Default::default() });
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
            info.other_net = other_net;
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
            info.interfaces = guest_nics(nics, info.from_leases);
            let reachable = reachable(&live, &info.interfaces);
            info.reachable = reachable;
            Ok(info)
        })
    }
}

/// Its network cards and their addresses, as VMpire shows them.
fn guest_nics(nics: Vec<virt::domain::Interface>, from_leases: bool) -> Vec<GuestNic> {
    nics.into_iter()
        .filter(|n| n.name != "lo" && !n.name.to_ascii_lowercase().contains("loopback"))
        .map(|n| GuestNic {
            name: n.name,
            mac: n.hwaddr.unwrap_or_default(),
            addrs: n.addrs.into_iter().filter(|a| useful(&a.addr)).map(|a| format!("{}/{}", a.addr, a.prefix)).collect(),
        })
        .filter(|n| !n.addrs.is_empty() || !from_leases)
        .collect()
}

/// The addresses the host might reach the guest at, IPv4 first. Only those
/// on the subnet the host has on that card's bridge: the guest reports its
/// addresses itself, and must not make VMpire look at other machines.
/// `live` is the running VM's definition.
fn reachable(live: &str, interfaces: &[GuestNic]) -> Vec<std::net::IpAddr> {
    // the host bridge of each card, by MAC address (virtual networks and
    // bridges; not user-mode)
    let bridges: Vec<(String, String)> = roxmltree::Document::parse(live)
        .map(|doc| {
            doc.descendants()
                .filter(|n| n.has_tag_name("interface") && matches!(n.attribute("type"), Some("network") | Some("bridge")))
                .filter_map(|n| {
                    let mac = n.children().find(|c| c.has_tag_name("mac"))?.attribute("address")?.to_ascii_lowercase();
                    let br = n.children().find(|c| c.has_tag_name("source"))?.attribute("bridge")?.to_string();
                    Some((mac, br))
                })
                .collect()
        })
        .unwrap_or_default();
    let host = host_addrs();
    let mut reachable: Vec<std::net::IpAddr> = interfaces
        .iter()
        .filter_map(|n| bridges.iter().find(|b| b.0 == n.mac.to_ascii_lowercase()).map(|b| (n, &b.1)))
        .flat_map(|(n, br)| {
            let nets: Vec<_> = host.iter().filter(|h| &h.0 == br).map(|h| (h.1, h.2)).collect();
            n.addrs
                .iter()
                .filter_map(|a| a.split('/').next()?.parse().ok())
                .filter(move |a| nets.iter().any(|(net, len)| a != net && same_subnet(*a, *net, *len)))
                .collect::<Vec<_>>()
        })
        .collect();
    reachable.sort_by_key(|a: &std::net::IpAddr| a.is_ipv6());
    reachable.dedup();
    reachable.truncate(6);
    reachable
}

impl Hypervisor {
    /// The address the host reaches a running VM at: from libvirt's DHCP
    /// server, which answers at once, or else, if it may be asked, from the
    /// guest agent, which can take seconds.
    pub fn address(&self, uuid: &str, ask_agent: bool) -> Result<Option<std::net::IpAddr>> {
        self.with(|c| {
            let d = c.lookup_domain_by_uuid_string(uuid).map_err(|_| anyhow!("no such VM"))?;
            let live = d.xml_desc(0).map_err(err)?;
            let from = |source| {
                let nics = d.interface_addresses(source, 0).unwrap_or_default();
                reachable(&live, &guest_nics(nics, true)).first().copied()
            };
            let a = from(sys::VIR_DOMAIN_INTERFACE_ADDRESSES_SRC_LEASE);
            Ok(a.or_else(|| ask_agent.then(|| from(sys::VIR_DOMAIN_INTERFACE_ADDRESSES_SRC_AGENT)).flatten()))
        })
    }
}

/// Whether `a` is on the `len`-bit network of `net`.
pub fn same_subnet(a: std::net::IpAddr, net: std::net::IpAddr, len: u8) -> bool {
    use std::net::IpAddr::{V4, V6};
    match (a, net) {
        (V4(a), V4(n)) if len <= 32 => {
            let mask = if len == 0 { 0 } else { u32::MAX << (32 - len) };
            u32::from(a) & mask == u32::from(n) & mask
        }
        (V6(a), V6(n)) if len <= 128 => {
            let mask = if len == 0 { 0 } else { u128::MAX << (128 - len) };
            u128::from(a) & mask == u128::from(n) & mask
        }
        _ => false,
    }
}

/// The host's own addresses: (interface, address, prefix length).
pub fn host_addrs() -> Vec<(String, std::net::IpAddr, u8)> {
    let mut out = Vec::new();
    let mut ifap: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs gives a list we only read, then free.
    unsafe {
        if libc::getifaddrs(&mut ifap) != 0 {
            return out;
        }
        let mut p = ifap;
        while !p.is_null() {
            let i = &*p;
            p = i.ifa_next;
            if i.ifa_addr.is_null() || i.ifa_netmask.is_null() {
                continue;
            }
            let name = CStr::from_ptr(i.ifa_name).to_string_lossy().into_owned();
            match (*i.ifa_addr).sa_family as i32 {
                libc::AF_INET => {
                    let a = &*(i.ifa_addr as *const libc::sockaddr_in);
                    let m = &*(i.ifa_netmask as *const libc::sockaddr_in);
                    let addr = std::net::Ipv4Addr::from(u32::from_be(a.sin_addr.s_addr));
                    out.push((name, addr.into(), u32::from_be(m.sin_addr.s_addr).count_ones() as u8));
                }
                libc::AF_INET6 => {
                    let a = &*(i.ifa_addr as *const libc::sockaddr_in6);
                    let m = &*(i.ifa_netmask as *const libc::sockaddr_in6);
                    let addr = std::net::Ipv6Addr::from(a.sin6_addr.s6_addr);
                    out.push((name, addr.into(), u128::from_be_bytes(m.sin6_addr.s6_addr).count_ones() as u8));
                }
                _ => {}
            }
        }
        libc::freeifaddrs(ifap);
    }
    out
}

/// How long the guest agent gets to answer.
const AGENT_SECONDS: i32 = 3;

/// The handle in guest-file-open's answer.
fn file_handle(answer: &str) -> Option<i64> {
    serde_json::from_str::<serde_json::Value>(answer).ok()?.get("return")?.as_i64()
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
        let ip = |s: &str| s.parse::<std::net::IpAddr>().unwrap();
        assert!(same_subnet(ip("192.168.122.194"), ip("192.168.122.1"), 24));
        assert!(!same_subnet(ip("10.0.0.5"), ip("192.168.122.1"), 24));
        assert!(!same_subnet(ip("192.168.123.5"), ip("192.168.122.1"), 24));
        assert!(same_subnet(ip("fd00:1::5"), ip("fd00:1::1"), 64) && !same_subnet(ip("fd00:2::5"), ip("fd00:1::1"), 64));
        assert!(!same_subnet(ip("fd00:1::5"), ip("192.168.122.1"), 24));
        assert!(host_addrs().iter().any(|h| h.1 == ip("127.0.0.1") && h.2 == 8));
        assert_eq!(file_handle(r#"{"return":1000}"#), Some(1000));
        assert_eq!(file_handle(r#"{"error":{"class":"GenericError"}}"#), None);
        assert!(agent_reason("Guest agent is not responding: QEMU guest agent is not connected").contains("not running"));
    }
}
