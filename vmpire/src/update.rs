// SPDX-License-Identifier: GPL-3.0-or-later
//! `vmpire-admin update`: is there a newer package of VMpire on GitHub, and
//! downloading it. Installing it stays with the administrator.
//!
//! Every release there is looked at, not GitHub's "latest", which leaves
//! out pre-releases. A release counts if it has a package for this host's
//! distribution; its SHA256SUMS file has the checksum to compare with.

use anyhow::{Context, Result, anyhow, bail};
use std::cmp::Ordering;
use std::path::{Path, PathBuf};

const RELEASES: &str = "https://api.github.com/repos/dowdle/vmpire/releases?per_page=30";
/// Where the files of releases are: nothing is downloaded from elsewhere.
const FILES: &str = "https://github.com/dowdle/vmpire/releases/download/";
/// Far more than a package has.
const MAX_PACKAGE: u64 = 512 << 20;

/// A package of a release.
#[derive(Debug, Clone, PartialEq)]
pub struct Package {
    pub file: String,
    pub url: String,
    pub size: u64,
    /// Version and release without the distribution, such as 0.7.1-1.
    pub version: String,
    /// The address of its release's SHA256SUMS.
    pub sums: Option<String>,
}

/// Compares two versions, or two releases, as rpm does: numbers as numbers,
/// letters as letters, and `~` before everything.
fn compare_part(a: &str, b: &str) -> Ordering {
    let sep = |c: char| !c.is_ascii_alphanumeric() && c != '~';
    let (mut a, mut b) = (a, b);
    loop {
        a = a.trim_start_matches(sep);
        b = b.trim_start_matches(sep);
        match (a.strip_prefix('~'), b.strip_prefix('~')) {
            (Some(x), Some(y)) => {
                (a, b) = (x, y);
                continue;
            }
            (Some(_), None) => return Ordering::Less,
            (None, Some(_)) => return Ordering::Greater,
            (None, None) => {}
        }
        if a.is_empty() || b.is_empty() {
            return a.len().cmp(&b.len());
        }
        let digits = a.starts_with(|c: char| c.is_ascii_digit());
        if digits != b.starts_with(|c: char| c.is_ascii_digit()) {
            // (a number is newer than a word)
            return if digits { Ordering::Greater } else { Ordering::Less };
        }
        let cut = |s: &str| s.find(|c: char| if digits { !c.is_ascii_digit() } else { !c.is_ascii_alphabetic() }).unwrap_or(s.len());
        let ((x, rest_a), (y, rest_b)) = (a.split_at(cut(a)), b.split_at(cut(b)));
        let o = if digits {
            let (x, y) = (x.trim_start_matches('0'), y.trim_start_matches('0'));
            x.len().cmp(&y.len()).then_with(|| x.cmp(y))
        } else {
            x.cmp(y)
        };
        if o != Ordering::Equal {
            return o;
        }
        (a, b) = (rest_a, rest_b);
    }
}

/// Compares VERSION-RELEASE; without a release on one side, only versions.
pub fn compare(a: &str, b: &str) -> Ordering {
    let split = |s: &'_ str| s.split_once('-').map_or((s.to_string(), None), |(v, r)| (v.to_string(), Some(r.to_string())));
    let ((va, ra), (vb, rb)) = (split(a), split(b));
    compare_part(&va, &vb).then_with(|| match (ra, rb) {
        (Some(x), Some(y)) => compare_part(&x, &y),
        _ => Ordering::Equal,
    })
}

/// The packages' mark for this host, from /etc/os-release: fc45, or el10
/// for Enterprise Linux and its relatives.
pub fn dist(os_release: &str) -> Result<String> {
    let get = |key: &str| {
        os_release
            .lines()
            .find_map(|l| l.trim().strip_prefix(key)?.strip_prefix('='))
            .map(|v| v.trim().trim_matches(['"', '\'']).to_string())
            .unwrap_or_default()
    };
    let (id, like, version) = (get("ID"), get("ID_LIKE"), get("VERSION_ID"));
    let major: String = version.chars().take_while(char::is_ascii_digit).collect();
    // (CentOS Stream is like both "rhel fedora")
    let mark = if id == "fedora" {
        "fc"
    } else if ["rhel", "centos", "ol"].contains(&id.as_str()) || like.split_whitespace().any(|w| w == "rhel" || w == "centos") {
        "el"
    } else {
        bail!("VMpire has packages for Fedora and Enterprise Linux only, and this host is {}", if id.is_empty() { "neither, as far as /etc/os-release tells" } else { &id });
    };
    if major.is_empty() {
        bail!("/etc/os-release does not tell this host's version");
    }
    Ok(format!("{mark}{major}"))
}

/// The version in the name of a package of VMpire for `dist` and `arch`.
fn version_in<'a>(file: &'a str, dist: &str, arch: &str) -> Option<&'a str> {
    let v = file.strip_prefix("vmpire-")?.strip_suffix(&format!(".{dist}.{arch}.rpm"))?;
    // (a number first: not vmpire-SOMETHING-1.0-1)
    (v.starts_with(|c: char| c.is_ascii_digit()) && v.matches('-').count() == 1).then_some(v)
}

/// The packages for `dist` and `arch` in GitHub's list of releases, the
/// newest first, and the newest version there is for any distribution.
pub fn packages(json: &str, dist: &str, arch: &str) -> Result<(Vec<Package>, Option<String>)> {
    let v: serde_json::Value = serde_json::from_str(json).context("GitHub's list of releases is not as expected")?;
    let releases = v.as_array().ok_or_else(|| anyhow!("GitHub's list of releases is not as expected"))?;
    let mut out = vec![];
    let mut newest: Option<String> = None;
    for r in releases.iter().filter(|r| r["draft"] != true) {
        let assets: Vec<(&str, &str, u64)> = r["assets"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| Some((a["name"].as_str()?, a["browser_download_url"].as_str()?, a["size"].as_u64()?)))
            .filter(|(name, url, _)| crate::catalog::plain(name) && url.starts_with(FILES) && url.ends_with(&format!("/{name}")))
            .collect();
        let sums = assets.iter().find(|a| a.0 == "SHA256SUMS").map(|a| a.1.to_string());
        for (file, url, size) in &assets {
            if let Some(version) = version_in(file, dist, arch) {
                out.push(Package { file: file.to_string(), url: url.to_string(), size: *size, version: version.into(), sums: sums.clone() });
            }
        }
        if let Some(t) = r["tag_name"].as_str().and_then(|t| t.strip_prefix('v'))
            && crate::catalog::plain(t)
            && newest.as_deref().is_none_or(|n| compare(t, n) == Ordering::Greater)
        {
            newest = Some(t.to_string());
        }
    }
    out.sort_by(|a, b| compare(&b.version, &a.version));
    Ok((out, newest))
}

/// The installed package's VERSION-RELEASE without the distribution; None
/// if rpm knows none.
fn installed() -> Option<String> {
    let o = std::process::Command::new("rpm").args(["-q", "--queryformat", "%{VERSION}-%{RELEASE}\n", "vmpire"]).output().ok()?;
    let s = String::from_utf8_lossy(&o.stdout);
    let v = s.lines().next().filter(|_| o.status.success())?;
    Some(without_dist(v).to_string())
}

/// Any distribution's mark: after an upgrade to the next Fedora, the package
/// is still the last one's. (fc45, el10, or el10_2 if built elsewhere.)
fn without_dist(v: &str) -> &str {
    match v.rsplit_once('.') {
        Some((front, last)) if ["fc", "el"].iter().any(|m| last.strip_prefix(m).is_some_and(|n| n.starts_with(|c: char| c.is_ascii_digit()))) => front,
        _ => v,
    }
}

/// Compares `file` with the line for `name` in a SHA256SUMS file.
fn check(file: &Path, name: &str, sums: &str) -> Result<()> {
    crate::catalog::checksum_for(sums, name)?.check(file, &crate::moves::Stop::new("", ""))
}

/// Downloads a package into `dir`, compared with its checksum. A file of
/// that name which is there already is kept, and must be the same.
fn download(p: &Package, dir: &Path) -> Result<PathBuf> {
    let sums = p.sums.as_ref().ok_or_else(|| anyhow!("the release of {} has no SHA256SUMS file to check it with: not downloaded", p.version))?;
    let sums = crate::catalog::fetch(sums)?;
    // (so that a missing line is told before the download)
    crate::catalog::checksum_for(&sums, &p.file)?;
    let to = dir.join(&p.file);
    if to.symlink_metadata().is_ok() {
        check(&to, &p.file, &sums).with_context(|| format!("{} is there already, but is not the published package; move it away first", to.display()))?;
        println!("It is there already, and its checksum is right.");
        return Ok(to);
    }
    let free = crate::images::free_space(dir)?;
    if p.size > MAX_PACKAGE || p.size > free {
        bail!("the package is {}, and {} has {} free", crate::hv::size_label(p.size), dir.display(), crate::hv::size_label(free));
    }
    // in a folder of our own until it is checked: others may write to `dir`
    let part = Part::new(dir)?;
    let file = part.0.join(&p.file);
    println!("Downloading {} ({}) ...", p.file, crate::hv::size_label(p.size));
    crate::images::download(&p.url, &file, p.size, &crate::moves::Stop::new("", ""), &|_, _| {})?;
    check(&file, &p.file, &sums)?;
    // (not rename, which would replace what came there meanwhile)
    std::fs::hard_link(&file, &to).or_else(|e| match e.kind() {
        std::io::ErrorKind::AlreadyExists => Err(e),
        // a file system without hard links
        _ => std::fs::OpenOptions::new().write(true).create_new(true).open(&to).and_then(|mut f| std::io::copy(&mut std::fs::File::open(&file)?, &mut f).map(|_| ())),
    })
    .with_context(|| format!("cannot write {}", to.display()))?;
    println!("Its SHA-256 checksum is the published one.");
    Ok(to)
}

/// A folder only we can use, removed at the end.
struct Part(PathBuf);

impl Part {
    fn new(dir: &Path) -> Result<Part> {
        use std::os::unix::fs::DirBuilderExt;
        let p = dir.join(format!(".vmpire-update-{}", std::process::id()));
        std::fs::DirBuilder::new().mode(0o700).create(&p).with_context(|| format!("cannot write in {}", dir.display()))?;
        Ok(Part(p))
    }
}

impl Drop for Part {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A path for the command line, in quotes if it needs them.
fn quoted(p: &Path) -> String {
    let s = p.display().to_string();
    if s.chars().all(|c| c.is_ascii_alphanumeric() || "/._-+~".contains(c)) { s } else { format!("'{}'", s.replace('\'', r"'\''")) }
}

/// The command. `to`: the folder to download into, or None to only look.
pub fn run(to: Option<&Path>) -> Result<()> {
    let os = std::fs::read_to_string("/etc/os-release").or_else(|_| std::fs::read_to_string("/usr/lib/os-release")).context("cannot read /etc/os-release")?;
    let dist = dist(&os)?;
    let arch = std::env::consts::ARCH;
    let have = installed();
    match &have {
        Some(v) => println!("Installed: {v}"),
        None => println!("Installed: {}, not from a package", env!("CARGO_PKG_VERSION")),
    }
    let have = have.unwrap_or_else(|| env!("CARGO_PKG_VERSION").into());
    let list = crate::catalog::fetch(RELEASES).context("cannot ask GitHub for VMpire's releases (it answers a network's first 60 questions in an hour)")?;
    let (found, newest) = packages(&list, &dist, arch)?;
    let Some(p) = found.first() else { bail!("none of the releases on GitHub has a package for this host ({dist}, {arch})") };
    println!("Published: {}, for {dist}", p.version);
    if let Some(n) = newest.filter(|n| compare(n, &p.version) == Ordering::Greater) {
        println!("Version {n} is out too, but has no package for this host ({dist}, {arch}).");
    }
    match compare(&p.version, &have) {
        Ordering::Equal => println!("VMpire is up to date."),
        Ordering::Less => println!("The installed version is newer than the published one."),
        Ordering::Greater => {
            let Some(dir) = to else {
                println!("A newer version is available. To download it here:\n\n    vmpire-admin update --download\n\nWhat is new: https://github.com/dowdle/vmpire/releases");
                return Ok(());
            };
            let dir = dir.canonicalize().with_context(|| format!("no folder {}", dir.display()))?;
            let file = download(p, &dir)?;
            println!("\nTo upgrade (this restarts VMpire; VMs keep running):\n\n    sudo dnf install {}", quoted(&file));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_as_rpm_does() {
        let newer = |a, b| assert!(compare(a, b) == Ordering::Greater && compare(b, a) == Ordering::Less, "{a} {b}");
        newer("0.10.0-1", "0.9.9-1");
        newer("0.8.0-1", "0.8.0-0.6.test");
        newer("0.8.0-0.10.test", "0.8.0-0.6.test");
        newer("0.8.0-0.6.test", "0.7.1-1");
        newer("0.7.1-2", "0.7.1-1");
        newer("1.0-1", "1.0~rc1-1");
        newer("1.0.1-1", "1.0-1");
        newer("1.0.1-1", "1.0.a-1");
        for (a, b) in [("0.7.1-1", "0.7.1-1"), ("0.7.1", "0.7.1-1"), ("0.07.1-1", "0.7.1-1")] {
            assert_eq!(compare(a, b), Ordering::Equal, "{a} {b}");
        }
    }

    #[test]
    fn hosts_have_their_mark() {
        let d = |s| dist(s).map_err(|e| e.to_string());
        assert_eq!(d("NAME=\"Fedora Linux\"\nVERSION_ID=45\nID=fedora\n").unwrap(), "fc45");
        assert_eq!(d("ID=\"almalinux\"\nID_LIKE=\"rhel centos fedora\"\nVERSION_ID=\"10.3\"\n").unwrap(), "el10");
        assert_eq!(d("ID=\"rhel\"\nID_LIKE=\"fedora\"\nVERSION_ID=\"10.1\"\n").unwrap(), "el10");
        assert_eq!(d("ID=\"centos\"\nID_LIKE=\"rhel fedora\"\nVERSION_ID=\"10\"\n").unwrap(), "el10");
        assert!(d("ID=debian\nVERSION_ID=\"13\"\n").unwrap_err().contains("debian"));
        assert!(d("ID=fedora\n").is_err() && d("").is_err());
        assert_eq!(without_dist("0.8.0-0.4.test.fc45"), "0.8.0-0.4.test");
        assert_eq!(without_dist("0.7.1-1.el10_2"), "0.7.1-1");
        assert_eq!(without_dist("0.7.1-1"), "0.7.1-1");
    }

    fn release(tag: &str, files: &[&str]) -> serde_json::Value {
        let assets: Vec<_> = files.iter().map(|f| serde_json::json!({"name": f, "size": 7, "browser_download_url": format!("{FILES}{tag}/{f}")})).collect();
        serde_json::json!({"tag_name": tag, "draft": false, "prerelease": true, "assets": assets})
    }

    #[test]
    fn the_right_package_is_found() {
        let mut evil = release("v9.0.0", &["vmpire-9.0.0-1.fc45.x86_64.rpm"]);
        evil["assets"][0]["browser_download_url"] = "https://example.org/vmpire-9.0.0-1.fc45.x86_64.rpm".into();
        let mut draft = release("v8.0.0", &["vmpire-8.0.0-1.fc45.x86_64.rpm"]);
        draft["draft"] = true.into();
        let both = ["SHA256SUMS", "vmpire-0.9.0-1.el10.src.rpm", "vmpire-0.9.0-1.el10.x86_64.rpm", "vmpire-0.9.0-1.fc45.src.rpm", "vmpire-0.9.0-1.fc45.x86_64.rpm", "VMpire-Users-Guide-0.9.0.pdf"];
        // (not in order; 0.10.0 is only for el10)
        let json = serde_json::json!([release("v0.9.0", &both), release("v0.10.0", &["vmpire-0.10.0-1.el10.x86_64.rpm"]), draft]).to_string();
        let (f, newest) = packages(&json, "fc45", "x86_64").unwrap();
        assert_eq!(f.len(), 1);
        assert_eq!((f[0].file.as_str(), f[0].version.as_str()), ("vmpire-0.9.0-1.fc45.x86_64.rpm", "0.9.0-1"));
        assert_eq!(f[0].sums.as_deref(), Some("https://github.com/dowdle/vmpire/releases/download/v0.9.0/SHA256SUMS"));
        assert_eq!(newest.as_deref(), Some("0.10.0"));
        let (e, _) = packages(&json, "el10", "x86_64").unwrap();
        assert_eq!(e.iter().map(|p| p.version.as_str()).collect::<Vec<_>>(), ["0.10.0-1", "0.9.0-1"]);
        assert!(e[0].sums.is_none() && download(&e[0], Path::new("/nonexistent")).unwrap_err().to_string().contains("no SHA256SUMS"));
        assert!(packages(&json, "fc46", "x86_64").unwrap().0.is_empty());
        assert!(packages(&json, "fc45", "aarch64").unwrap().0.is_empty());
        assert!(packages(&serde_json::json!([evil]).to_string(), "fc45", "x86_64").unwrap().0.is_empty());
        assert!(packages("{\"message\": \"API rate limit exceeded\"}", "fc45", "x86_64").is_err() && packages("<html>", "fc45", "x86_64").is_err());
    }

    #[test]
    fn a_damaged_package_is_refused() {
        let dir = std::env::temp_dir().join(format!("vmpire-update-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("x.rpm");
        std::fs::write(&f, "abc").unwrap();
        let good = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  x.rpm\n";
        check(&f, "x.rpm", good).unwrap();
        assert!(check(&f, "x.rpm", &good.replace("ba78", "ba79")).is_err());
        assert!(check(&f, "y.rpm", good).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn paths_are_quoted() {
        assert_eq!(quoted(Path::new("/root/vmpire-1-1.fc45.x86_64.rpm")), "/root/vmpire-1-1.fc45.x86_64.rpm");
        assert_eq!(quoted(Path::new("/tmp/my files/it's")), r"'/tmp/my files/it'\''s'");
    }
}
