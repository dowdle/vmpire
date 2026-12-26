//! Growing the last partition and its file system after a shut-off VM's
//! disk was made larger. The helper service looks at the disk with
//! guestfish (`look`), this decides what can be done (`Layout::parse`,
//! `Layout::plan`), and guestfish does it.
//!
//! What guestfish says comes from a disk whose contents a VM's user
//! decides. Names from it are taken only if they are plain, and are given
//! back only as arguments of commands chosen here, never as a script:
//! guestfish's scripts can run programs on the host.

use anyhow::{Result, anyhow, bail};

/// guestfish's commands, each with its arguments.
pub type Steps = Vec<Vec<String>>;

const SECTOR: u64 = 512;
/// Partitions end at a multiple of this many sectors (1 MiB).
const ALIGN: u64 = 2048;

fn step(words: &[&str]) -> Vec<String> {
    words.iter().map(|w| w.to_string()).collect()
}

/// The steps as guestfish's arguments, separated by colons.
pub fn arguments(steps: &Steps) -> Vec<String> {
    steps.join(&":".to_string())
}

/// What the tools' small VM calls the n-th disk it is given.
pub fn device(n: usize) -> Result<String> {
    match u8::try_from(n) {
        Ok(n @ 0..=25) => Ok(format!("/dev/sd{}", (b'a' + n) as char)),
        _ => bail!("the VM has too many disks"),
    }
}

/// Asks what is on a disk. (A leading "-": going on if it fails, as on a
/// disk without partitions.)
pub fn look(disk: &str) -> Steps {
    vec![
        step(&["run"]),
        step(&["echo", "@type"]),
        step(&["-part-get-parttype", disk]),
        step(&["echo", "@parts"]),
        step(&["-part-list", disk]),
        step(&["echo", "@size"]),
        step(&["blockdev-getsize64", disk]),
        step(&["echo", "@filesystems"]),
        step(&["list-filesystems"]),
        step(&["echo", "@pvs"]),
        step(&["pvs"]),
        step(&["echo", "@vgs"]),
        step(&["vgs"]),
        step(&["echo", "@lvs"]),
        step(&["lvs-full"]),
        step(&["echo", "@roots"]),
        step(&["-inspect-os"]),
    ]
}

#[derive(Debug, Clone, PartialEq)]
struct Part {
    num: u64,
    start: u64,
    end: u64,
}

#[derive(Debug, Default, PartialEq)]
pub struct Layout {
    disk: String,
    size: u64,
    /// gpt, msdos…; None: the disk has no partitions.
    table: Option<String>,
    parts: Vec<Part>,
    /// (device, type)
    filesystems: Vec<(String, String)>,
    pvs: Vec<String>,
    vgs: Vec<String>,
    /// (name, whether it is a plain volume)
    lvs: Vec<(String, bool)>,
    roots: Vec<String>,
}

/// What is to be done, and what then fills the disk.
#[derive(Debug, PartialEq)]
pub struct Plan {
    pub steps: Steps,
    /// Such as "its last partition and the xfs file system on it".
    pub what: String,
    /// A Btrfs file system to be sure of first: it may be on more disks.
    pub btrfs: Option<String>,
}

impl Layout {
    pub fn parse(disk: &str, said: &str) -> Result<Layout> {
        let mut l = Layout { disk: disk.into(), ..Default::default() };
        let mut at = "";
        for line in said.lines().map(str::trim).filter(|l| !l.is_empty()) {
            if let Some(s) = line.strip_prefix('@') {
                at = s;
                continue;
            }
            let field = line.split_once(": ");
            match at {
                "type" => l.table = Some(line.into()),
                "parts" => {
                    let Some((k, v)) = field else { continue };
                    let last = l.parts.last_mut();
                    match (k, last) {
                        ("part_num", _) => l.parts.push(Part { num: v.parse()?, start: 0, end: 0 }),
                        ("part_start", Some(p)) => p.start = v.parse()?,
                        ("part_end", Some(p)) => p.end = v.parse()?,
                        _ => {}
                    }
                }
                "size" => l.size = line.parse()?,
                "filesystems" => l.filesystems.extend(line.rsplit_once(": ").map(|(d, t)| (d.into(), t.into()))),
                "pvs" => l.pvs.push(line.into()),
                "vgs" => l.vgs.push(line.into()),
                "lvs" => match (field, l.lvs.last_mut()) {
                    (Some(("lv_name", v)), _) => l.lvs.push((v.into(), false)),
                    // (the first letter tells thin, snapshot and mirrored ones)
                    (Some(("lv_attr", v)), Some(lv)) => lv.1 = v.starts_with('-'),
                    _ => {}
                },
                "roots" => l.roots.push(line.into()),
                _ => {}
            }
        }
        if l.size == 0 {
            bail!("the tools did not say how large the disk is");
        }
        if l.table.is_none() {
            l.parts.clear();
        }
        Ok(l)
    }

    fn filesystem(&self, device: &str) -> Option<&str> {
        self.filesystems.iter().find(|f| f.0 == device).map(|f| f.1.as_str())
    }

    /// What grows the end of the disk; an error says what is in the way.
    pub fn plan(&self) -> Result<Plan> {
        let mut steps = vec![step(&["run"])];
        let (device, place) = match self.table.as_deref() {
            None => (self.disk.clone(), "the disk"),
            Some(table) => {
                let last = self.parts.iter().max_by_key(|p| p.start).ok_or_else(|| anyhow!("the disk has no partitions yet"))?;
                let mut end = self.size / SECTOR;
                match table {
                    // (a copy of the table takes the last 33 sectors)
                    "gpt" => {
                        end = end.saturating_sub(34);
                        steps.push(step(&["part-expand-gpt", &self.disk]));
                    }
                    "msdos" if last.num > 4 => bail!("its last partition is inside an extended one"),
                    "msdos" if end > u64::from(u32::MAX) => bail!("its partition table (MBR) cannot describe more than 2 TiB"),
                    "msdos" => {}
                    _ => bail!("its kind of partition table is not one VMpire can change"),
                }
                let end = (end / ALIGN * ALIGN).saturating_sub(1);
                if end > last.end / SECTOR {
                    steps.push(step(&["part-resize", &self.disk, &last.num.to_string(), &end.to_string()]));
                } else {
                    // (its file system may still be smaller than it)
                    steps.truncate(1);
                }
                (format!("{}{}", self.disk, last.num), "its last partition")
            }
        };
        if self.pvs.contains(&device) {
            return self.lvm(steps, &device, place);
        }
        let Some(fs) = self.filesystem(&device) else {
            bail!("{place} holds nothing VMpire can grow (it may be encrypted, or not formatted)");
        };
        let btrfs = grow_filesystem(&mut steps, &device, fs).map_err(|e| anyhow!("{place} is {e}"))?;
        let what = if self.table.is_none() { format!("the {fs} file system on it") } else { format!("its last partition and the {fs} file system on it") };
        Ok(Plan { steps, what, btrfs: btrfs.then_some(device) })
    }

    fn lvm(&self, mut steps: Steps, pv: &str, place: &str) -> Result<Plan> {
        let [vg] = self.vgs.as_slice() else { bail!("{place} is LVM's, and the VM has more than one volume group, or none") };
        steps.push(step(&["pvresize", pv]));
        // the system's volume, or else the only one with a file system
        let plain: Vec<(String, &str)> = self
            .lvs
            .iter()
            .filter(|lv| lv.1 && plain_name(&lv.0) && plain_name(vg))
            .map(|lv| format!("/dev/{vg}/{}", lv.0))
            .filter_map(|d| self.filesystem(&d).filter(|f| can_grow(f)).map(|f| (d.clone(), f)))
            .collect();
        let root = plain.iter().find(|p| self.roots.iter().any(|r| *r == p.0 || r.strip_prefix("btrfsvol:").is_some_and(|r| r.starts_with(&format!("{}/", p.0)))));
        let Some((lv, fs)) = root.or(if plain.len() == 1 { plain.first() } else { None }) else {
            return Ok(Plan { steps, what: "its LVM volume group (no logical volume was grown, as it is not clear which)".into(), btrfs: None });
        };
        steps.push(step(&["lvresize-free", lv, "100"]));
        let btrfs = grow_filesystem(&mut steps, lv, fs)?;
        let name = lv.rsplit('/').next().unwrap_or_default();
        Ok(Plan { steps, what: format!("its LVM volume group, the logical volume {name} and the {fs} file system on it"), btrfs: btrfs.then(|| lv.clone()) })
    }
}

/// LVM's own names have only these; anything else is not passed on.
fn plain_name(n: &str) -> bool {
    !n.is_empty() && n.len() <= 127 && !n.starts_with(['-', '.']) && n.chars().all(|c| c.is_ascii_alphanumeric() || "+_.-".contains(c))
}

fn can_grow(fs: &str) -> bool {
    matches!(fs, "ext2" | "ext3" | "ext4" | "xfs" | "btrfs")
}

/// Adds the steps that make a file system fill its device. True for Btrfs.
fn grow_filesystem(steps: &mut Steps, device: &str, fs: &str) -> Result<bool> {
    let mounted = |grow: &str| vec![step(&["mount", device, "/"]), step(&[grow, "/"]), step(&["umount", "/"])];
    match fs {
        "ext2" | "ext3" | "ext4" => steps.extend([step(&["e2fsck-f", device]), step(&["resize2fs", device])]),
        "xfs" => steps.extend(mounted("xfs-growfs")),
        "btrfs" => steps.extend(mounted("btrfs-filesystem-resize")),
        "swap" => bail!("swap space, which is in the way"),
        "unknown" | "" => bail!("nothing VMpire can grow (it may be encrypted, or not formatted)"),
        // (only names of file systems are shown)
        f if plain_name(f) => bail!("{f}, which VMpire cannot grow"),
        _ => bail!("nothing VMpire can grow"),
    }
    Ok(fs == "btrfs")
}

#[cfg(test)]
mod tests {
    use super::*;

    const G: u64 = 1024 * 1024 * 1024;

    fn said(table: &str, parts: &[(u64, u64, u64)], size: u64, rest: &str) -> Layout {
        let parts: String = parts.iter().map(|p| format!("[0] = {{\n  part_num: {}\n  part_start: {}\n  part_end: {}\n  part_size: 1\n}}\n", p.0, p.1, p.2)).collect();
        Layout::parse("/dev/sda", &format!("@type\n{table}\n@parts\n{parts}@size\n{size}\n{rest}")).unwrap()
    }

    fn text(p: &Plan) -> String {
        p.steps.iter().map(|s| s.join(" ")).collect::<Vec<_>>().join("; ")
    }

    #[test]
    fn plain_partitions() {
        // (as Debian's cloud image: the first partition is the last on the disk)
        let parts = [(1, 134217728, 2 * G - 1), (14, 1048576, 4194303), (15, 4194304, 134217727)];
        let l = said("gpt", &parts, 4 * G, "@filesystems\n/dev/sda1: ext4\n/dev/sda15: vfat\n@pvs\n");
        let p = l.plan().unwrap();
        assert_eq!(text(&p), "run; part-expand-gpt /dev/sda; part-resize /dev/sda 1 8386559; e2fsck-f /dev/sda1; resize2fs /dev/sda1");
        assert_eq!((p.what.as_str(), p.btrfs), ("its last partition and the ext4 file system on it", None));
        let l = said("msdos", &[(1, 1048576, 2 * G - 1)], 4 * G, "@filesystems\n/dev/sda1: xfs\n");
        assert_eq!(text(&l.plan().unwrap()), "run; part-resize /dev/sda 1 8388607; mount /dev/sda1 /; xfs-growfs /; umount /");
        // the partition fills the disk already: only the file system
        let l = said("msdos", &[(1, 1048576, 4 * G - 1)], 4 * G, "@filesystems\n/dev/sda1: ext4\n");
        assert_eq!(text(&l.plan().unwrap()), "run; e2fsck-f /dev/sda1; resize2fs /dev/sda1");
    }

    #[test]
    fn no_partitions() {
        let l = said("", &[(1, 0, 2 * G - 1)], 2 * G, "@filesystems\n/dev/sda: btrfs\nbtrfsvol:/dev/sda/root: btrfs\n");
        let p = l.plan().unwrap();
        assert_eq!(text(&p), "run; mount /dev/sda /; btrfs-filesystem-resize /; umount /");
        assert_eq!((p.what.as_str(), p.btrfs.as_deref()), ("the btrfs file system on it", Some("/dev/sda")));
        assert!(said("", &[], G, "@filesystems\n").plan().is_err(), "an empty disk");
    }

    #[test]
    fn in_the_way() {
        let two = [(1, 1048576, G - 1), (2, G, 2 * G - 1)];
        let why = |l: Layout| l.plan().unwrap_err().to_string();
        assert_eq!(why(said("gpt", &two, 4 * G, "@filesystems\n/dev/sda1: ext4\n/dev/sda2: swap\n")), "its last partition is swap space, which is in the way");
        assert_eq!(why(said("gpt", &two, 4 * G, "@filesystems\n/dev/sda2: ntfs\n")), "its last partition is ntfs, which VMpire cannot grow");
        assert!(why(said("gpt", &two, 4 * G, "@filesystems\n/dev/sda1: ext4\n")).contains("encrypted"));
        assert!(why(said("msdos", &[(2, G, 2 * G - 1), (5, G + 1048576, 2 * G - 1)], 4 * G, "@filesystems\n/dev/sda5: ext4\n")).contains("extended"));
        assert!(why(said("msdos", &two, 3 * 1024 * G, "@filesystems\n/dev/sda2: ext4\n")).contains("2 TiB"));
        assert!(why(said("mac", &two, 4 * G, "@filesystems\n/dev/sda2: ext4\n")).contains("kind of partition table"));
        assert!(Layout::parse("/dev/sda", "@type\ngpt\n").is_err());
    }

    #[test]
    fn lvm() {
        let two = [(1, 1048576, G - 1), (2, G, 2 * G - 1)];
        let lv = |n: &str, attr: &str| format!("[0] = {{\n  lv_name: {n}\n  lv_uuid: x\n  lv_attr: {attr}\n}}\n");
        let on = |vgs: &str, lvs: String, roots: &str| {
            let fs = "/dev/sda1: ext4\n/dev/cs/root: xfs\n/dev/cs/home: xfs\n/dev/cs/swap: swap\n";
            said("gpt", &two, 4 * G, &format!("@filesystems\n{fs}@pvs\n/dev/sda2\n@vgs\n{vgs}\n@lvs\n{lvs}@roots\n{roots}\n")).plan()
        };
        let start = "run; part-expand-gpt /dev/sda; part-resize /dev/sda 2 8386559; pvresize /dev/sda2";
        let grown = format!("{start}; lvresize-free /dev/cs/root 100; mount /dev/cs/root /; xfs-growfs /; umount /");
        let plain = "-wi-a-----";
        // the only one with a file system
        assert_eq!(text(&on("cs", lv("swap", plain) + &lv("root", plain), "").unwrap()), grown);
        // the system's among several
        let all = lv("swap", plain) + &lv("home", plain) + &lv("root", plain);
        assert_eq!(text(&on("cs", all.clone(), "/dev/cs/root").unwrap()), grown);
        let p = on("cs", all, "").unwrap();
        assert!(text(&p) == start && p.what.contains("no logical volume"));
        // thin volumes take their space from a pool
        assert_eq!(text(&on("cs", lv("root", "Vwi-a-tz--"), "/dev/cs/root").unwrap()), start);
        assert!(on("cs\nother", lv("root", plain), "").is_err());
    }

    #[test]
    fn names_from_the_guest() {
        assert!(plain_name("root") && plain_name("lv_home-1.x+"));
        for n in ["", "-x", ".x", "a b", "a;b", "!id", "a/b", "$x", "a\nb", "<x>"] {
            assert!(!plain_name(n), "{n}");
        }
        assert_eq!(arguments(&vec![step(&["run"]), step(&["mount", "/dev/sda1", "/"])]), ["run", ":", "mount", "/dev/sda1", "/"]);
        assert_eq!(device(1).unwrap(), "/dev/sdb");
        assert!(device(26).is_err());
    }
}
