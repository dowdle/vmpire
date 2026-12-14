//! The hypervisor side: one libvirt connection, used from blocking threads.

use anyhow::{Context, Result, anyhow};
use std::sync::Mutex;
use virt::connect::Connect;
use virt::domain::{Domain, DomainState, DomainStateEnum};
use virt::enumutil::Enum;

pub struct Hypervisor {
    uri: String,
    conn: Mutex<Option<Connect>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VmState {
    Running,
    Paused,
    ShutOff,
    ShuttingDown,
    Crashed,
    Suspended,
    Other,
}

impl VmState {
    fn from_libvirt(s: DomainStateEnum) -> VmState {
        match s {
            Enum::Known(DomainState::Running | DomainState::Blocked) => VmState::Running,
            Enum::Known(DomainState::Paused) => VmState::Paused,
            Enum::Known(DomainState::Shutdown) => VmState::ShuttingDown,
            Enum::Known(DomainState::Shutoff) => VmState::ShutOff,
            Enum::Known(DomainState::Crashed) => VmState::Crashed,
            Enum::Known(DomainState::PMSuspended) => VmState::Suspended,
            _ => VmState::Other,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            VmState::Running => "running",
            VmState::Paused => "paused",
            VmState::ShutOff => "shut off",
            VmState::ShuttingDown => "shutting down",
            VmState::Crashed => "crashed",
            VmState::Suspended => "suspended",
            VmState::Other => "unknown",
        }
    }

    /// CSS class for the state badge.
    pub fn class(self) -> &'static str {
        match self {
            VmState::Running => "running",
            VmState::Paused | VmState::Suspended => "paused",
            VmState::ShuttingDown => "busy",
            VmState::Crashed => "crashed",
            _ => "off",
        }
    }

    pub fn is_active(self) -> bool {
        !matches!(self, VmState::ShutOff | VmState::Crashed | VmState::Other)
    }
}

#[derive(Debug, Clone)]
pub struct VmSummary {
    pub name: String,
    pub uuid: String,
    pub state: VmState,
    pub vcpus: u32,
    pub memory_mib: u64,
    pub autostart: bool,
}

impl VmSummary {
    pub fn memory(&self) -> String {
        if self.memory_mib >= 1024 && self.memory_mib % 1024 == 0 {
            format!("{} GiB", self.memory_mib / 1024)
        } else {
            format!("{} MiB", self.memory_mib)
        }
    }

    /// Which buttons make sense in this state.
    pub fn can(&self, a: &Action) -> bool {
        use VmState::*;
        match (a, self.state) {
            (Action::Start, ShutOff | Crashed) => true,
            (Action::Shutdown | Action::Reboot | Action::Pause, Running) => true,
            (Action::ForceOff, s) => s.is_active(),
            (Action::Resume, Paused) => true,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Start,
    Shutdown,
    ForceOff,
    Reboot,
    Pause,
    Resume,
}

impl Action {
    pub const ALL: [Action; 6] =
        [Action::Start, Action::Shutdown, Action::Reboot, Action::Pause, Action::Resume, Action::ForceOff];

    pub fn parse(s: &str) -> Option<Action> {
        Some(match s {
            "start" => Action::Start,
            "shutdown" => Action::Shutdown,
            "force-off" => Action::ForceOff,
            "reboot" => Action::Reboot,
            "pause" => Action::Pause,
            "resume" => Action::Resume,
            _ => return None,
        })
    }

    pub fn slug(self) -> &'static str {
        match self {
            Action::Start => "start",
            Action::Shutdown => "shutdown",
            Action::ForceOff => "force-off",
            Action::Reboot => "reboot",
            Action::Pause => "pause",
            Action::Resume => "resume",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Action::Start => "Start",
            Action::Shutdown => "Shut down",
            Action::ForceOff => "Force off",
            Action::Reboot => "Reboot",
            Action::Pause => "Pause",
            Action::Resume => "Resume",
        }
    }

    /// Actions that lose work in the guest ask first.
    pub fn confirm(self) -> Option<&'static str> {
        match self {
            Action::ForceOff => Some("Force off this VM? This is like pulling the power cord."),
            _ => None,
        }
    }
}

fn err(e: virt::error::Error) -> anyhow::Error {
    anyhow!("{}", e.message())
}

impl Hypervisor {
    pub fn new(uri: &str) -> Hypervisor {
        Hypervisor { uri: uri.into(), conn: Mutex::new(None) }
    }

    pub fn uri(&self) -> &str {
        &self.uri
    }

    /// Runs `f` with a live connection, (re)connecting when needed. Blocking.
    pub fn with<T>(&self, f: impl FnOnce(&Connect) -> Result<T>) -> Result<T> {
        let mut g = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let alive = g.as_ref().map(|c| c.is_alive().unwrap_or(false)).unwrap_or(false);
        if !alive {
            g.take();
            let c = Connect::open(Some(&self.uri))
                .map_err(err)
                .with_context(|| format!("cannot connect to libvirt at {}", self.uri))?;
            *g = Some(c);
        }
        f(g.as_ref().unwrap())
    }

    pub fn host_name(&self) -> Result<String> {
        self.with(|c| c.hostname().map_err(err))
    }

    pub fn list(&self) -> Result<Vec<VmSummary>> {
        self.with(|c| {
            let doms = c.list_all_domains(0).map_err(err)?;
            let mut out: Vec<VmSummary> = doms.iter().filter_map(|d| summary(d).ok()).collect();
            out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
            Ok(out)
        })
    }

    pub fn get(&self, uuid: &str) -> Result<VmSummary> {
        self.with(|c| {
            let d = c.lookup_domain_by_uuid_string(uuid).map_err(|_| anyhow!("no such VM"))?;
            summary(&d)
        })
    }

    pub fn act(&self, uuid: &str, action: Action) -> Result<()> {
        self.with(|c| {
            let d = c.lookup_domain_by_uuid_string(uuid).map_err(|_| anyhow!("no such VM"))?;
            let now = summary(&d)?;
            if !now.can(&action) {
                return Err(anyhow!("{} is {}", now.name, now.state.label()));
            }
            let r = match action {
                Action::Start => d.create().map(|_| ()),
                Action::Shutdown => d.shutdown().map(|_| ()),
                Action::ForceOff => d.destroy().map(|_| ()),
                Action::Reboot => d.reboot(0).map(|_| ()),
                Action::Pause => d.suspend().map(|_| ()),
                Action::Resume => d.resume().map(|_| ()),
            };
            r.map_err(err)
        })
    }
}

fn summary(d: &Domain) -> Result<VmSummary> {
    let info = d.info().map_err(err)?;
    let (state, _) = d.state().map_err(err)?;
    Ok(VmSummary {
        name: d.name().map_err(err)?,
        uuid: d.uuid_string().map_err(err)?,
        state: VmState::from_libvirt(state),
        vcpus: info.nr_virt_cpu,
        memory_mib: info.max_mem / 1024,
        autostart: d.autostart().unwrap_or(false),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// libvirt's built-in test driver has one running VM named "test".
    #[test]
    fn test_driver() {
        let hv = Hypervisor::new("test:///default");
        let vms = hv.list().unwrap();
        let t = vms.iter().find(|v| v.name == "test").unwrap();
        assert_eq!(t.state, VmState::Running);
        hv.act(&t.uuid, Action::Pause).unwrap();
        assert_eq!(hv.get(&t.uuid).unwrap().state, VmState::Paused);
        hv.act(&t.uuid, Action::Resume).unwrap();
        hv.act(&t.uuid, Action::ForceOff).unwrap();
        assert_eq!(hv.get(&t.uuid).unwrap().state, VmState::ShutOff);
        hv.act(&t.uuid, Action::Start).unwrap();
        assert_eq!(hv.get(&t.uuid).unwrap().state, VmState::Running);
    }
}
