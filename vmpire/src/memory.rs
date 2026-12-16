//! Sharing memory between VMs: the kernel's merging of identical pages
//! (KSM), which the host's administrator turns on, and what a VM's
//! definition says about its own memory.

use crate::edit::{child, devices, is};
use crate::hv::size_label;
use anyhow::{Result, anyhow};
use roxmltree::{Document, Node};
use std::ops::Range;
use std::path::Path;

/// KSM on the host, as last read.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Ksm {
    /// Merging now.
    pub on: bool,
    /// The ksmtuned service runs: it turns merging on when memory runs short.
    pub tuned: bool,
    /// Memory saved, in bytes, less what KSM itself needs to save it.
    pub saved: u64,
}

impl Ksm {
    /// None if the kernel has no KSM.
    pub fn read() -> Option<Ksm> {
        let tuned = std::fs::read_to_string("/run/ksmtune.pid")
            .ok()
            .and_then(|p| p.trim().parse::<u32>().ok())
            .and_then(|p| std::fs::read_to_string(format!("/proc/{p}/comm")).ok())
            .is_some_and(|c| c.trim() == "ksmtuned");
        Ksm::from(Path::new("/sys/kernel/mm/ksm"), tuned)
    }

    fn from(dir: &Path, tuned: bool) -> Option<Ksm> {
        let num = |f: &str| std::fs::read_to_string(dir.join(f)).ok().and_then(|v| v.trim().parse::<i64>().ok());
        let run = num("run")?;
        // (older kernels do not work out the profit; x86-64 pages are 4 KiB)
        let saved = num("general_profit").unwrap_or_else(|| num("pages_sharing").unwrap_or(0) * 4096);
        Some(Ksm { on: run == 1, tuned, saved: saved.max(0) as u64 })
    }

    /// What the dashboard says of it.
    pub fn label(&self) -> String {
        let saved = size_label(self.saved);
        match (self.on, self.saved > 0) {
            (true, true) => format!("Merging identical memory (KSM) saves {saved} now. This can shrink at any time."),
            (true, false) => "Merging identical memory (KSM): nothing saved yet.".into(),
            (false, true) => format!("Merging identical memory (KSM) is paused; what was merged still saves {saved}. This can shrink at any time."),
            (false, false) if self.tuned => "Merging identical memory (KSM) starts when memory runs short.".into(),
            (false, false) => "Merging identical memory (KSM) is off.".into(),
        }
    }
}

/// The VM's memory is never merged with that of others.
pub fn never_shared(domain: Node) -> bool {
    child(domain, "memoryBacking").is_some_and(|b| child(b, "nosharepages").is_some())
}

/// The VM gives memory it has freed back to the host.
pub fn gives_back(domain: Node) -> bool {
    balloon(domain).is_some_and(|b| b.attribute("freePageReporting") == Some("on"))
}

/// The balloon device, if it has one that can report free memory.
fn balloon<'a, 'i>(domain: Node<'a, 'i>) -> Option<Node<'a, 'i>> {
    child(child(domain, "devices")?, "memballoon").filter(|b| b.attribute("model").is_some_and(|m| m.starts_with("virtio")))
}

type Edits = Vec<(Range<usize>, String)>;

/// The definition's nosharepages added or removed; other memory settings stay.
pub fn set_never_shared(xml: &str, domain: Node, on: bool) -> Result<Edits> {
    const NO: &str = "<nosharepages/>";
    let backing = child(domain, "memoryBacking");
    if never_shared(domain) == on {
        return Ok(vec![]);
    }
    Ok(match backing {
        None => {
            let at = child(domain, "devices").ok_or_else(|| anyhow!("the VM has no devices section"))?.range().start;
            vec![(at..at, format!("<memoryBacking>{NO}</memoryBacking>"))]
        }
        Some(b) if on => {
            let inner: String = b.children().filter(Node::is_element).map(|n| &xml[n.range()]).collect();
            vec![(b.range(), format!("<memoryBacking>{inner}{NO}</memoryBacking>"))]
        }
        Some(b) => {
            let others = b.children().any(|n| n.is_element() && !is(&n, "nosharepages"));
            if others { b.children().filter(|n| is(n, "nosharepages")).map(|n| (n.range(), String::new())).collect() } else { vec![(b.range(), String::new())] }
        }
    })
}

/// Free page reporting turned on or off in the VM's balloon device.
pub fn set_gives_back(xml: &str, doc: &Document, on: bool) -> Result<Edits> {
    let value = if on { "on" } else { "off" };
    let Some(b) = child(devices(doc)?, "memballoon") else {
        let r = devices(doc)?.range();
        let end = xml[..r.end].rfind("</").ok_or_else(|| anyhow!("the VM has no devices"))?;
        return Ok(vec![(end..end, format!("<memballoon model='virtio' freePageReporting='{value}'/>"))]);
    };
    if balloon(doc.root_element()).is_none() {
        // (model "none", say)
        return Ok(if on { vec![(b.range(), "<memballoon model='virtio' freePageReporting='on'/>".into())] } else { vec![] });
    }
    Ok(match b.attribute_node("freePageReporting") {
        Some(a) => vec![(a.range_value(), value.into())],
        None => {
            let at = b.range().start + "<memballoon".len();
            vec![(at..at, format!(" freePageReporting='{value}'"))]
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::splice;

    fn share(x: &str, on: bool) -> String {
        splice(x, set_never_shared(x, Document::parse(x).unwrap().root_element(), on).unwrap())
    }
    fn give(x: &str, on: bool) -> String {
        splice(x, set_gives_back(x, &Document::parse(x).unwrap(), on).unwrap())
    }
    fn says(x: &str) -> (bool, bool) {
        let d = Document::parse(x).unwrap();
        (never_shared(d.root_element()), gives_back(d.root_element()))
    }

    #[test]
    fn never_share() {
        let x = "<domain><devices/></domain>";
        let y = share(x, true);
        assert_eq!(y, "<domain><memoryBacking><nosharepages/></memoryBacking><devices/></domain>");
        assert!(says(&y).0 && !says(x).0);
        assert_eq!((share(&y, true), share(&y, false), share(x, false)), (y.clone(), x.to_string(), x.to_string()));
        // other settings stay
        let h = "<domain><memoryBacking><locked/></memoryBacking><devices/></domain>";
        let on = share(h, true);
        assert!(on.contains("<locked/><nosharepages/>"));
        assert_eq!(share(&on, false), h);
        assert!(says(&share("<domain><memoryBacking/><devices/></domain>", true)).0);
    }

    #[test]
    fn give_back() {
        let x = "<domain><devices><memballoon model='virtio'><address type='pci'/></memballoon></devices></domain>";
        let y = give(x, true);
        assert!(says(&y).1 && y.contains("<address type='pci'/>"), "{y}");
        assert!(!says(&give(&y, false)).1 && !says(x).1);
        assert!(says(&give("<domain><devices><memballoon model='none'/></devices></domain>", true)).1);
        assert!(says(&give("<domain><devices><disk/></devices></domain>", true)).1);
    }

    #[test]
    fn ksm() {
        let d = std::env::temp_dir().join(format!("vmpire-ksm-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        assert_eq!(Ksm::from(&d, true), None);
        let put = |f: &str, v: &str| std::fs::write(d.join(f), v).unwrap();
        put("run", "0\n");
        put("pages_sharing", "512\n");
        assert_eq!(Ksm::from(&d, false), Some(Ksm { on: false, tuned: false, saved: 2 << 20 }));
        assert!(Ksm::from(&d, false).unwrap().label().contains("paused"));
        put("run", "1\n");
        put("general_profit", "-64\n");
        let k = Ksm::from(&d, true).unwrap();
        assert_eq!(k, Ksm { on: true, tuned: true, saved: 0 });
        assert!(k.label().contains("nothing saved yet"));
        put("general_profit", "3221225472\n");
        assert!(Ksm::from(&d, true).unwrap().label().contains("saves 3 GiB now"));
        assert!(Ksm { tuned: true, ..Default::default() }.label().contains("runs short"));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
