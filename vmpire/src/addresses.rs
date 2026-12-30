//! Fixed addresses: a VM on one of libvirt's own networks always gets the
//! same one. It is a DHCP reservation in the network for the MAC address of
//! the VM's card, so nothing is set up in the guest, which only has to use
//! DHCP, and a reset changes nothing. libvirt is where they are kept.

use crate::edit::{child, devices, is};
use crate::hv::{Hypervisor, err};
use anyhow::{Context, Result, anyhow, bail};
use roxmltree::Document;
use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use virt::connect::Connect;
use virt::network::Network;
use virt::sys;

/// What a libvirt network says of its addresses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subnet {
    /// The host's own address on it.
    pub host: Ipv4Addr,
    pub prefix: u32,
    /// Reserved: (MAC address, address).
    pub reserved: Vec<(String, Ipv4Addr)>,
    /// Given out now.
    pub leased: Vec<Lease>,
}

/// An address that a network's DHCP server has given out. It gives it to
/// nobody else until then, not even to whom it is reserved for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lease {
    pub mac: String,
    pub address: Ipv4Addr,
    pub until: i64,
    /// The VM that has it, by name.
    pub vm: Option<String>,
    /// It was a VM's that VMpire has deleted.
    pub gone: bool,
}

/// The MAC addresses of deleted VMs, by when they were deleted. In a file
/// too, if there is one: a restart of VMpire, such as an upgrade between two
/// classes, must not forget them.
#[derive(Debug, Default)]
pub struct Gone {
    macs: HashMap<String, i64>,
    file: Option<PathBuf>,
}

/// (seconds: longer than any address is likely to be kept)
const GONE_FOR: i64 = 7 * 24 * 3600;

impl Gone {
    /// Reads the file, if it is there, and keeps it up to date from now on.
    fn open(file: PathBuf, now: i64) -> Gone {
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        let line = |l: &str| {
            let (mac, at) = l.split_once(' ')?;
            Some((mac.to_string(), at.trim().parse().ok()?))
        };
        let macs = text.lines().filter_map(line).filter(|m: &(String, i64)| now - m.1 < GONE_FOR).collect();
        Gone { macs, file: Some(file) }
    }

    pub(crate) fn add(&mut self, macs: impl Iterator<Item = String>, now: i64) {
        self.macs.retain(|_, at| now - *at < GONE_FOR);
        self.macs.extend(macs.map(|m| (m.to_ascii_lowercase(), now)));
        self.save();
    }

    fn has(&self, mac: &str) -> bool {
        self.macs.contains_key(mac)
    }

    fn remove(&mut self, mac: &str) {
        self.macs.remove(mac);
        self.save();
    }

    fn save(&self) {
        let Some(file) = &self.file else { return };
        let mut lines: Vec<_> = self.macs.iter().map(|(m, at)| format!("{m} {at}\n")).collect();
        lines.sort();
        let new = file.with_extension("new");
        if let Err(e) = std::fs::write(&new, lines.concat()).and_then(|()| std::fs::rename(&new, file)) {
            eprintln!("vmpired: warning: cannot write {}: {e}", file.display());
        }
    }
}

impl Subnet {
    fn mask(&self) -> u32 {
        u32::MAX.checked_shl(32 - self.prefix).unwrap_or(0)
    }

    fn first(&self) -> u32 {
        u32::from(self.host) & self.mask()
    }

    fn last(&self) -> u32 {
        self.first() | !self.mask()
    }

    pub fn label(&self) -> String {
        format!("{}/{}", Ipv4Addr::from(self.first()), self.prefix)
    }

    /// Whether a VM could have this address; `mac` may have it already.
    pub fn check(&self, a: Ipv4Addr, mac: Option<&str>) -> Result<()> {
        let n = u32::from(a);
        if n < self.first() || n > self.last() {
            bail!("{a} is not on this network ({})", self.label());
        }
        if n == self.first() || n == self.last() {
            bail!("{a} cannot be a VM's address on {}", self.label());
        }
        if a == self.host {
            bail!("{a} is the host's own address on this network");
        }
        if self.reserved.iter().any(|(m, r)| *r == a && !mac.is_some_and(|x| x.eq_ignore_ascii_case(m))) {
            bail!("{a} is already another VM's fixed address");
        }
        if let Some(l) = self.leased.iter().find(|l| l.address == a && !mac.is_some_and(|x| x.eq_ignore_ascii_case(&l.mac))) {
            let until = crate::log::local(l.until, c"%H:%M");
            match &l.vm {
                Some(vm) => bail!("{vm} is using {a} (until {until}, or longer while it runs)"),
                None if l.gone => bail!("{a} was a deleted VM's and is free again at {until}"),
                None => bail!("{a} is taken until {until} at least, by a machine that is no VM here ({})", l.mac),
            }
        }
        Ok(())
    }

    /// The same for a VM that is yet to be made: it can take a deleted VM's
    /// place.
    pub fn check_new(&self, a: Ipv4Addr) -> Result<()> {
        self.check(a, self.left_by_deleted(a))
    }

    /// The MAC address of the deleted VM that this address is still kept for.
    fn left_by_deleted(&self, a: Ipv4Addr) -> Option<&str> {
        self.leased.iter().find(|l| l.address == a && l.gone && l.vm.is_none()).map(|l| l.mac.as_str())
    }

    pub fn of(&self, mac: &str) -> Option<Ipv4Addr> {
        self.reserved.iter().find(|r| r.0.eq_ignore_ascii_case(mac)).map(|r| r.1)
    }
}

/// None: the network gives out no IPv4 addresses (it is a bridge to the
/// LAN, or has no DHCP server).
pub fn subnet(xml: &str) -> Result<Option<Subnet>> {
    let doc = Document::parse(xml)?;
    for ip in doc.root_element().children().filter(|n| is(n, "ip")) {
        if ip.attribute("family").is_some_and(|f| f != "ipv4") {
            continue;
        }
        let Some(dhcp) = child(ip, "dhcp") else { continue };
        let Some(host) = ip.attribute("address").and_then(|a| a.parse::<Ipv4Addr>().ok()) else { continue };
        let prefix = match (ip.attribute("prefix"), ip.attribute("netmask")) {
            (Some(p), _) => p.parse().ok().filter(|p| *p <= 32),
            (_, Some(m)) => m.parse::<Ipv4Addr>().ok().map(|m| u32::from(m).leading_ones()),
            // (as libvirt: by the old address classes)
            _ => Some(match host.octets()[0] {
                0..=127 => 8,
                128..=191 => 16,
                _ => 24,
            }),
        };
        let prefix = prefix.ok_or_else(|| anyhow!("libvirt's network has a strange netmask"))?;
        let reserved = dhcp
            .children()
            .filter(|n| is(n, "host"))
            .filter_map(|h| Some((h.attribute("mac")?.to_ascii_lowercase(), h.attribute("ip")?.parse().ok()?)))
            .collect();
        return Ok(Some(Subnet { host, prefix, reserved, leased: vec![] }));
    }
    Ok(None)
}

/// The VM's cards on libvirt networks: (MAC address, network).
pub fn cards(domain_xml: &str) -> Result<Vec<(String, String)>> {
    let doc = Document::parse(domain_xml)?;
    Ok(devices(&doc)?
        .children()
        .filter(|n| is(n, "interface") && n.attribute("type") == Some("network"))
        .filter_map(|n| {
            let mac = child(n, "mac").and_then(|m| m.attribute("address")).unwrap_or_default();
            Some((mac.to_ascii_lowercase(), child(n, "source")?.attribute("network")?.to_string()))
        })
        .collect())
}

/// The network a template's VMs get their first card on.
pub fn network_of(domain_xml: &str) -> Result<String> {
    cards(domain_xml)?.into_iter().next().map(|c| c.1).ok_or_else(|| anyhow!("fixed addresses need VMs with a network card on one of libvirt's own networks, such as \"default\""))
}

/// The address `n` after `first`.
pub fn plus(first: Ipv4Addr, n: u32) -> Result<Ipv4Addr> {
    u32::from(first).checked_add(n).map(Ipv4Addr::from).ok_or_else(|| anyhow!("there are not that many addresses after {first}"))
}

pub fn parse(a: &str) -> Result<Ipv4Addr> {
    a.trim().parse().map_err(|_| anyhow!("addresses look like 192.168.122.101"))
}

fn subnet_of(n: &Network, name: &str) -> Result<Subnet> {
    // (what it will be at its next start too: changes go to both)
    subnet(&n.xml_desc(0).map_err(err)?)?.ok_or_else(|| anyhow!("the network {name} has no DHCP server of libvirt's: addresses on it are given out elsewhere, such as by the LAN's own DHCP server"))
}

/// What the network's DHCP server has given out; nothing if it cannot be
/// asked.
fn leases(n: &Network) -> Vec<(String, Ipv4Addr, i64)> {
    let mut list: *mut sys::virNetworkDHCPLeasePtr = std::ptr::null_mut();
    let mut out = Vec::new();
    // SAFETY: libvirt allocates the list, its leases and their strings; each
    // is read before it is freed once.
    unsafe {
        let count = sys::virNetworkGetDHCPLeases(n.as_ptr(), std::ptr::null(), &mut list, 0);
        if count < 0 || list.is_null() {
            return out;
        }
        let text = |p: *const std::ffi::c_char| if p.is_null() { String::new() } else { std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned() };
        for i in 0..count as usize {
            let l = *list.add(i);
            if let Ok(a) = text((*l).ipaddr).parse() {
                out.push((text((*l).mac).to_ascii_lowercase(), a, (*l).expirytime as i64));
            }
            sys::virNetworkDHCPLeaseFree(l);
        }
        libc::free(list.cast());
    }
    out
}

fn change(n: &Network, add: bool, mac: &str, a: Ipv4Addr) -> Result<()> {
    let mut flags = 0;
    if n.is_active().map_err(err)? {
        flags |= sys::VIR_NETWORK_UPDATE_AFFECT_LIVE;
    }
    if n.is_persistent().map_err(err)? {
        flags |= sys::VIR_NETWORK_UPDATE_AFFECT_CONFIG;
    }
    let cmd = if add { sys::VIR_NETWORK_UPDATE_COMMAND_ADD_LAST } else { sys::VIR_NETWORK_UPDATE_COMMAND_DELETE };
    n.update(cmd, sys::VIR_NETWORK_SECTION_IP_DHCP_HOST, -1, &format!("<host mac='{mac}' ip='{a}'/>"), flags).map_err(err)
}

/// Reserves `to` for a card, or (None) takes its reservation away. Returns
/// the one it had.
fn reserve(c: &Connect, network: &str, mac: &str, to: Option<Ipv4Addr>) -> Result<Option<Ipv4Addr>> {
    let n = c.lookup_network_by_name(network).map_err(|_| anyhow!("no libvirt network {network}"))?;
    let s = match subnet_of(&n, network) {
        Err(_) if to.is_none() => return Ok(None),
        s => s?,
    };
    let had = s.of(mac);
    if had == to {
        return Ok(had);
    }
    if let Some(a) = to {
        s.check(a, Some(mac))?;
    }
    if let Some(old) = had {
        change(&n, false, mac, old)?;
    }
    if let Some(a) = to
        && let Err(e) = change(&n, true, mac, a)
    {
        if let Some(old) = had {
            let _ = change(&n, true, mac, old);
        }
        return Err(e).with_context(|| format!("libvirt did not take {a}"));
    }
    Ok(had)
}

/// The fixed address of a card, empty if it has none; None: its network
/// gives out no addresses.
pub(crate) fn fixed(c: &Connect, network: &str, mac: &str) -> Option<String> {
    let s = subnet_of(&c.lookup_network_by_name(network).ok()?, network).ok()?;
    Some(s.of(mac).map(|a| a.to_string()).unwrap_or_default())
}

/// Takes the reservations of cards that are going away. (What cannot be
/// taken away now only keeps an address from others.)
pub(crate) fn forget(c: &Connect, cards: &[(String, String)]) {
    for (mac, network) in cards {
        if let Err(e) = reserve(c, network, mac, None) {
            eprintln!("vmpired: warning: the fixed address of {mac} on {network}: {e:#}");
        }
    }
}

impl Hypervisor {
    /// Keeps the MAC addresses of deleted VMs in this file, for after a restart.
    pub fn keep_gone(&self, file: PathBuf) {
        *self.gone.lock().unwrap_or_else(|p| p.into_inner()) = Gone::open(file, crate::db::now());
    }

    /// A libvirt network's addresses, and who uses them now.
    pub fn subnet(&self, network: &str) -> Result<Subnet> {
        self.with(|c| self.look(c, network))
    }

    fn look(&self, c: &Connect, network: &str) -> Result<Subnet> {
        let n = c.lookup_network_by_name(network).map_err(|_| anyhow!("no libvirt network {network}"))?;
        let mut s = subnet_of(&n, network)?;
        let now = crate::db::now();
        let leases: Vec<_> = leases(&n).into_iter().filter(|l| l.2 > now).collect();
        if leases.is_empty() {
            return Ok(s);
        }
        let mut vms = HashMap::new();
        for d in c.list_all_domains(0).map_err(err)? {
            // (one that is being deleted has none)
            let (Ok(name), Ok(xml)) = (d.name(), d.xml_desc(0)) else { continue };
            vms.extend(cards(&xml)?.into_iter().map(|x| (x.0, name.clone())));
        }
        let gone = self.gone.lock().unwrap_or_else(|p| p.into_inner());
        s.leased = leases.into_iter().map(|(mac, address, until)| Lease { vm: vms.get(&mac).cloned(), gone: gone.has(&mac), mac, address, until }).collect();
        Ok(s)
    }

    /// Gives a VM that was just made, and has never started, its address. If
    /// that is still kept for a VM that VMpire has deleted, the new one takes
    /// over its MAC address too, or it would get another address at first.
    pub fn set_new_address(&self, uuid: &str, to: Ipv4Addr) -> Result<()> {
        self.with(|c| {
            let d = c.lookup_domain_by_uuid_string(uuid).map_err(|_| anyhow!("no such VM"))?;
            let xml = d.xml_desc(sys::VIR_DOMAIN_XML_INACTIVE | sys::VIR_DOMAIN_XML_SECURE).map_err(err)?;
            let (mac, network) = cards(&xml)?.into_iter().next().ok_or_else(|| anyhow!("it has no network card on one of libvirt's own networks"))?;
            let s = self.look(c, &network)?;
            s.check_new(to)?;
            let Some(old) = s.left_by_deleted(to) else { return reserve(c, &network, &mac, Some(to)).map(|_| ()) };
            let own = format!("<mac address='{mac}'/>");
            if xml.matches(&own).count() != 1 {
                bail!("{to} is still kept for a deleted VM");
            }
            c.define_domain_xml(&xml.replace(&own, &format!("<mac address='{old}'/>"))).map_err(err)?;
            reserve(c, &network, old, Some(to))?;
            self.gone.lock().unwrap_or_else(|p| p.into_inner()).remove(old);
            Ok(())
        })
    }

    /// Gives a VM's card a fixed address, or (None) an automatic one again.
    pub fn set_address(&self, uuid: &str, mac: &str, to: Option<Ipv4Addr>) -> Result<()> {
        self.with(|c| {
            let d = c.lookup_domain_by_uuid_string(uuid).map_err(|_| anyhow!("no such VM"))?;
            let (_, network) = cards(&d.xml_desc(sys::VIR_DOMAIN_XML_INACTIVE).map_err(err)?)?
                .into_iter()
                .find(|x| x.0.eq_ignore_ascii_case(mac))
                .ok_or_else(|| anyhow!("{mac} is not a card of this VM on one of libvirt's own networks"))?;
            if let Some(a) = to {
                self.look(c, &network)?.check(a, Some(mac))?;
            }
            reserve(c, &network, &mac.to_ascii_lowercase(), to)?;
            Ok(())
        })
    }

    /// Gives the first such card of each of these VMs its address, or (None)
    /// an automatic one. All are looked at before any is changed.
    pub fn set_addresses(&self, vms: &[(String, Option<Ipv4Addr>)]) -> Result<()> {
        self.with(|c| {
            let mut todo = Vec::new();
            let mut subnets: HashMap<String, Subnet> = HashMap::new();
            for (uuid, to) in vms {
                let d = c.lookup_domain_by_uuid_string(uuid).map_err(|_| anyhow!("no such VM"))?;
                let name = d.name().map_err(err)?;
                let Some((mac, network)) = cards(&d.xml_desc(sys::VIR_DOMAIN_XML_INACTIVE).map_err(err)?)?.into_iter().next() else {
                    if to.is_none() {
                        continue;
                    }
                    bail!("{name} has no network card on one of libvirt's own networks");
                };
                if to.is_some() && !subnets.contains_key(&network) {
                    subnets.insert(network.clone(), self.look(c, &network)?);
                }
                todo.push((name, mac, network, *to));
            }
            // (addresses these VMs have now may change hands among them)
            for s in subnets.values_mut() {
                s.reserved.retain(|r| !todo.iter().any(|t| t.1 == r.0));
                s.leased.retain(|l| !todo.iter().any(|t| t.1 == l.mac));
            }
            for (name, mac, network, to) in &todo {
                if let (Some(a), Some(s)) = (to, subnets.get_mut(network)) {
                    s.check(*a, None).with_context(|| format!("for {name}"))?;
                    s.reserved.push((mac.clone(), *a));
                }
            }
            for (_, mac, network, _) in &todo {
                reserve(c, network, mac, None)?;
            }
            for (name, mac, network, to) in &todo {
                reserve(c, network, mac, *to).with_context(|| format!("for {name}"))?;
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NET: &str = "<network><name>default</name><forward mode='nat'/><ip family='ipv6' address='fd00::1' prefix='64'><dhcp/></ip>\
        <ip address='192.168.122.1' netmask='255.255.255.0'><dhcp><range start='192.168.122.2' end='192.168.122.254'/>\
        <host mac='52:54:00:AA:00:01' ip='192.168.122.50'/></dhcp></ip></network>";

    #[test]
    fn deleted_vms_are_remembered() {
        let dir = std::env::temp_dir().join(format!("vmpire-gone-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let open = |now| Gone::open(dir.join("deleted-macs"), now);
        let mut g = open(100);
        g.add(["52:54:00:AA:00:01".to_string(), "52:54:00:aa:00:02".to_string()].into_iter(), 100);
        let mut g = open(200);
        assert!(g.has("52:54:00:aa:00:01") && g.has("52:54:00:aa:00:02"));
        g.remove("52:54:00:aa:00:01");
        assert!(!open(200).has("52:54:00:aa:00:01") && open(200).has("52:54:00:aa:00:02"));
        assert!(!open(100 + GONE_FOR).has("52:54:00:aa:00:02"));
        std::fs::write(dir.join("deleted-macs"), "nonsense\nx y\n").unwrap();
        assert!(open(200).macs.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn networks() {
        let s = subnet(NET).unwrap().unwrap();
        assert_eq!((s.label().as_str(), s.of("52:54:00:aa:00:01")), ("192.168.122.0/24", Some(Ipv4Addr::new(192, 168, 122, 50))));
        let no = |a: &str, mac| s.check(parse(a).unwrap(), mac).unwrap_err().to_string();
        s.check(parse(" 192.168.122.101 ").unwrap(), None).unwrap();
        s.check(parse("192.168.122.50").unwrap(), Some("52:54:00:aa:00:01")).unwrap();
        assert!(no("192.168.122.50", None).contains("another VM"));
        assert!(no("192.168.122.1", None).contains("host's own"));
        assert!(no("192.168.122.0", None).contains("cannot be") && no("192.168.122.255", None).contains("cannot be"));
        assert!(no("10.0.0.5", None).contains("not on this network"));
        assert!(parse("192.168.122.300").is_err() && parse("x").is_err());
        assert_eq!(plus(parse("192.168.122.250").unwrap(), 10).unwrap().to_string(), "192.168.123.4");
        let lease = |vm: Option<&str>, gone| Lease { mac: "52:54:00:aa:00:09".into(), address: parse("192.168.122.60").unwrap(), until: 0, vm: vm.map(Into::into), gone };
        for (l, new, said) in [(lease(Some("web"), false), false, "web is using"), (lease(None, false), false, "no VM here"), (lease(None, true), true, "deleted VM")] {
            let s = Subnet { leased: vec![l], ..s.clone() };
            let a = parse("192.168.122.60").unwrap();
            assert!(s.check(a, None).unwrap_err().to_string().contains(said), "{said}");
            assert_eq!(s.check_new(a).is_ok(), new, "{said}");
            s.check(a, Some("52:54:00:AA:00:09")).unwrap();
        }
        for bridge in ["<network><name>lan</name><forward mode='bridge'/><bridge name='br0'/></network>", "<network><name>x</name><ip address='10.0.0.1' prefix='8'/></network>"] {
            assert_eq!(subnet(bridge).unwrap(), None);
        }
    }

    /// With libvirt's test driver, whose network "default" has DHCP.
    #[test]
    fn reservations() {
        let hv = Hypervisor::new("test:///default");
        let s = hv.subnet("default").unwrap();
        let (a, b) = (plus(s.host, 100).unwrap(), plus(s.host, 101).unwrap());
        let (m1, m2) = ("52:54:00:aa:00:01", "52:54:00:aa:00:02");
        hv.with(|c| {
            let of = |m: &str| subnet_of(&c.lookup_network_by_name("default").unwrap(), "default").unwrap().of(m);
            assert_eq!(reserve(c, "default", m1, Some(a))?, None);
            assert_eq!(of(m1), Some(a));
            assert!(reserve(c, "default", m2, Some(a)).is_err(), "taken");
            assert_eq!(reserve(c, "default", m1, Some(b))?, Some(a), "another one");
            assert_eq!(of(m1), Some(b));
            reserve(c, "default", m2, Some(a))?;
            forget(c, &[(m1.into(), "default".into()), (m2.into(), "default".into()), ("52:54:00:aa:00:03".into(), "gone".into())]);
            assert_eq!((of(m1), of(m2)), (None, None));
            Ok(())
        })
        .unwrap();
    }
}
