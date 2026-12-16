//! The CPU a VM sees: the choices in the forms, their libvirt XML, and
//! which of them this host can run (libvirt decides).

use crate::edit::{child, is};
use crate::hv::{Hypervisor, err};
use crate::spec::esc;
use anyhow::{Result, anyhow, bail};
use roxmltree::{Document, Node};
use std::ffi::CString;
use virt::connect::Connect;
use virt::sys;

/// The x86-64 levels, with AES (every CPU of these levels that people
/// still use has it, and encryption crawls without).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    V2,
    V3,
    V4,
}

const V2: &[&str] = &["aes", "cx16", "lahf_lm", "pclmuldq", "pni", "popcnt", "sse4.1", "sse4.2", "ssse3"];
const V3: &[&str] = &["abm", "avx", "avx2", "bmi1", "bmi2", "f16c", "fma", "movbe", "xsave"];
const V4: &[&str] = &["avx512bw", "avx512cd", "avx512dq", "avx512f", "avx512vl"];
/// The plain model the levels build on (no vendor's own features, so it
/// suits Intel and AMD hosts).
const LEVEL_BASE: &str = "kvm64";

impl Level {
    const ALL: [Level; 3] = [Level::V2, Level::V3, Level::V4];

    fn slug(self) -> &'static str {
        match self {
            Level::V2 => "x86-64-v2",
            Level::V3 => "x86-64-v3",
            Level::V4 => "x86-64-v4",
        }
    }

    fn features(self) -> Vec<&'static str> {
        let sets: &[&[&str]] = match self {
            Level::V2 => &[V2],
            Level::V3 => &[V2, V3],
            Level::V4 => &[V2, V3, V4],
        };
        sets.concat()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum CpuType {
    /// The closest named model, plus the host CPU's extra features.
    #[default]
    HostModel,
    /// The host's exact CPU.
    HostPassthrough,
    /// A level that many hosts share.
    Level(Level),
    /// One of libvirt's named models.
    Model(String),
}

impl CpuType {
    /// The value in forms.
    pub fn slug(&self) -> String {
        match self {
            CpuType::HostModel => "host-model".into(),
            CpuType::HostPassthrough => "host-passthrough".into(),
            CpuType::Level(l) => l.slug().into(),
            CpuType::Model(m) => format!("model:{m}"),
        }
    }

    pub fn parse(s: &str) -> Option<CpuType> {
        match s {
            "host-model" => Some(CpuType::HostModel),
            "host-passthrough" => Some(CpuType::HostPassthrough),
            s => match s.strip_prefix("model:") {
                Some(m) if !m.is_empty() => Some(CpuType::Model(m.into())),
                Some(_) => None,
                None => Level::ALL.into_iter().find(|l| l.slug() == s).map(CpuType::Level),
            },
        }
    }

    pub fn label(&self) -> String {
        match self {
            CpuType::HostModel => "Host model (recommended)".into(),
            CpuType::HostPassthrough => "Host passthrough: the host's exact CPU".into(),
            CpuType::Level(l) => format!("Compatible baseline: {}", l.slug()),
            CpuType::Model(m) => m.clone(),
        }
    }

    /// The libvirt element, with `inner` (a topology, say) kept inside.
    pub fn xml(&self, inner: &str) -> String {
        match self {
            CpuType::HostModel => format!("<cpu mode='host-model'>{inner}</cpu>"),
            CpuType::HostPassthrough => format!("<cpu mode='host-passthrough' check='none' migratable='on'>{inner}</cpu>"),
            CpuType::Level(l) => {
                let f: String = l.features().iter().map(|f| format!("<feature policy='require' name='{f}'/>")).collect();
                format!(
                    "<cpu mode='custom' match='exact' check='partial'><model fallback='forbid'>{LEVEL_BASE}</model>{inner}{f}</cpu>"
                )
            }
            CpuType::Model(m) => format!(
                "<cpu mode='custom' match='exact' check='partial'><model fallback='forbid'>{}</model>{inner}</cpu>",
                esc(m)
            ),
        }
    }

    /// What a VM's definition says; None if it is none of the choices
    /// (a CPU set up with other tools).
    pub fn of(domain: Node) -> Option<CpuType> {
        let cpu = child(domain, "cpu")?;
        let features: Vec<Node> = cpu.children().filter(|n| is(n, "feature")).collect();
        match cpu.attribute("mode") {
            Some("host-model") if features.is_empty() => Some(CpuType::HostModel),
            Some("host-passthrough") if features.is_empty() => Some(CpuType::HostPassthrough),
            Some("custom") | None => {
                let model = child(cpu, "model")?.text()?.trim().to_string();
                if features.is_empty() {
                    return Some(CpuType::Model(model));
                }
                if model != LEVEL_BASE || features.iter().any(|f| f.attribute("policy").is_some_and(|p| p != "require")) {
                    return None;
                }
                let mut have: Vec<&str> = features.iter().filter_map(|f| f.attribute("name")).collect();
                have.sort_unstable();
                Level::ALL
                    .into_iter()
                    .find(|l| {
                        let mut want = l.features();
                        want.sort_unstable();
                        want == have
                    })
                    .map(CpuType::Level)
            }
            _ => None,
        }
    }
}

/// How a definition that is none of the choices is shown.
pub fn describe(domain: Node) -> String {
    let Some(cpu) = child(domain, "cpu") else {
        return "Not set (QEMU's basic CPU)".into();
    };
    let what = child(cpu, "model").and_then(|m| m.text()).or(cpu.attribute("mode")).unwrap_or("unknown");
    format!("Custom ({what}, with its own settings)")
}

/// The definition's CPU replaced, as a (range, text) edit. Its topology and
/// NUMA cells stay.
pub fn edit(xml: &str, domain: Node, cpu: &CpuType) -> Result<(std::ops::Range<usize>, String)> {
    match child(domain, "cpu") {
        Some(old) => {
            let inner: String = old.children().filter(|n| is(n, "topology") || is(n, "numa")).map(|n| &xml[n.range()]).collect();
            Ok((old.range(), cpu.xml(&inner)))
        }
        None => {
            let at = child(domain, "devices").ok_or_else(|| anyhow!("the VM has no devices section"))?.range().start;
            Ok((at..at, cpu.xml("")))
        }
    }
}

/// The choices this host can run, for the forms.
#[derive(Debug, Clone, Default)]
pub struct CpuChoices {
    /// Host model, passthrough and the baselines: (value, label).
    pub main: Vec<(String, String)>,
    /// Named models.
    pub models: Vec<(String, String)>,
}

impl CpuChoices {
    pub fn has(&self, slug: &str) -> bool {
        self.main.iter().chain(&self.models).any(|c| c.0 == slug)
    }
}

/// The named 64-bit models marked usable in libvirt's domain capabilities.
/// Numbered versions are left out where the plain name is there.
fn usable_models(capabilities: &str) -> Result<Vec<String>> {
    const NOT_64_BIT: &[&str] = &["486", "athlon", "coreduo", "kvm32", "n270", "qemu32"];
    let doc = Document::parse(capabilities)?;
    let all: Vec<String> = doc
        .descendants()
        .filter(|n| n.has_tag_name("mode") && n.attribute("name") == Some("custom"))
        .flat_map(|m| m.children())
        .filter(|n| n.has_tag_name("model") && n.attribute("usable") == Some("yes"))
        .filter_map(|n| n.text().map(|t| t.trim().to_string()))
        .collect();
    fn plain(m: &str) -> Option<&str> {
        let (name, v) = m.rsplit_once("-v")?;
        (!v.is_empty() && v.bytes().all(|b| b.is_ascii_digit())).then_some(name)
    }
    let mut models: Vec<String> = all
        .iter()
        .filter(|m| !plain(m).is_some_and(|p| all.iter().any(|x| x == p)))
        .filter(|m| {
            let p = plain(m).unwrap_or(m);
            !NOT_64_BIT.contains(&p) && !p.starts_with("pentium")
        })
        .cloned()
        .collect();
    models.sort_by_key(|m| m.to_lowercase());
    Ok(models)
}

/// Whether KVM on this host offers all of a CPU's features.
fn runs_here(c: &Connect, cpu: &CpuType) -> bool {
    let (Ok(xml), Ok(arch), Ok(kvm)) = (CString::new(cpu.xml("")), CString::new("x86_64"), CString::new("kvm")) else {
        return false;
    };
    // SAFETY: the connection is open, the strings outlive the call, and
    // libvirt takes null for "the default" emulator and machine.
    let r = unsafe {
        sys::virConnectCompareHypervisorCPU(
            c.as_ptr(),
            std::ptr::null(),
            arch.as_ptr(),
            std::ptr::null(),
            kvm.as_ptr(),
            xml.as_ptr(),
            0,
        )
    };
    r == sys::VIR_CPU_COMPARE_IDENTICAL as i32 || r == sys::VIR_CPU_COMPARE_SUPERSET as i32
}

pub(crate) fn choices(c: &Connect) -> CpuChoices {
    let item = |t: CpuType| (t.slug(), t.label());
    let mut main = vec![item(CpuType::HostModel), item(CpuType::HostPassthrough)];
    main.extend(Level::ALL.into_iter().map(CpuType::Level).filter(|l| runs_here(c, l)).map(item));
    let models = c
        .domain_capabilities(None, Some("x86_64"), Some("q35"), Some("kvm"), 0)
        .map_err(err)
        .and_then(|x| usable_models(&x))
        .unwrap_or_default();
    CpuChoices { main, models: models.into_iter().map(|m| item(CpuType::Model(m))).collect() }
}

impl Hypervisor {
    pub fn cpu_choices(&self) -> Result<CpuChoices> {
        self.with(|c| Ok(choices(c)))
    }

    /// The CPU type a form value means, if this host can run it.
    pub fn parse_cpu(&self, v: &str) -> Result<CpuType> {
        let cpu = CpuType::parse(v).ok_or_else(|| anyhow!("unknown CPU type"))?;
        if !self.cpu_choices()?.has(v) {
            bail!("this host cannot run the CPU type {}", v.trim_start_matches("model:"));
        }
        Ok(cpu)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(cpu: &str) -> Option<CpuType> {
        let x = format!("<domain>{cpu}<devices/></domain>");
        CpuType::of(Document::parse(&x).unwrap().root_element())
    }

    #[test]
    fn round_trips() {
        let mut all = vec![CpuType::HostModel, CpuType::HostPassthrough, CpuType::Model("EPYC-Rome".into())];
        all.extend(Level::ALL.map(CpuType::Level));
        for t in all {
            assert_eq!(CpuType::parse(&t.slug()).as_ref(), Some(&t));
            assert_eq!(of(&t.xml("")).as_ref(), Some(&t), "{t:?}");
        }
        assert!(CpuType::parse("model:").is_none() && CpuType::parse("x").is_none());
        // set up elsewhere: not one of the choices
        assert_eq!(of(""), None);
        assert_eq!(of("<cpu mode='host-passthrough'><feature policy='disable' name='svm'/></cpu>"), None);
        assert_eq!(of("<cpu mode='custom'><model>kvm64</model><feature policy='require' name='aes'/></cpu>"), None);
    }

    #[test]
    fn replacing_keeps_the_topology() {
        let x = "<domain><cpu mode='host-model'><topology sockets='1' cores='2' threads='2'/></cpu><devices/></domain>";
        let doc = Document::parse(x).unwrap();
        let e = edit(x, doc.root_element(), &CpuType::Model("EPYC".into())).unwrap();
        let new = crate::edit::splice(x, vec![e]);
        assert!(new.contains("<model fallback='forbid'>EPYC</model><topology sockets='1' cores='2' threads='2'/></cpu><devices/>"));
        let x = "<domain><devices/></domain>";
        let e = edit(x, Document::parse(x).unwrap().root_element(), &CpuType::HostPassthrough).unwrap();
        assert!(Document::parse(&crate::edit::splice(x, vec![e])).is_ok());
    }

    #[test]
    fn models_from_capabilities() {
        let x = "<domainCapabilities><cpu><mode name='custom' supported='yes'>\
            <model usable='yes'>EPYC-v1</model><model usable='yes'>EPYC</model><model usable='no'>Broadwell</model>\
            <model usable='yes'>Denverton-v2</model><model usable='yes'>486-v1</model><model usable='yes'>pentium3</model>\
            </mode></cpu></domainCapabilities>";
        assert_eq!(usable_models(x).unwrap(), ["Denverton-v2", "EPYC"]);
    }
}
