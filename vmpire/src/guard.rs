//! A limit on failed logins, so that passwords cannot be guessed at length.
//!
//! Failures are counted over the last quarter of an hour, in memory: for a
//! user name from one address, for a user name from anywhere, and for an
//! address with any name. At a limit, logins are refused, whatever the
//! password, until enough failures are old enough; those refused do not
//! count, so the wait never grows. Someone who has logged in from an address
//! before is not kept out from there by failures from elsewhere: nobody can
//! lock others out from afar.

use std::collections::{HashMap, HashSet, VecDeque};
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const WINDOW: Duration = Duration::from_secs(15 * 60);
/// One user name from one address.
const PAIR: usize = 5;
/// One user name, from anywhere.
const NAME: usize = 20;
/// One address, any name. (High: many people may share an address.)
const ADDRESS: usize = 100;
/// The most that is remembered of each kind.
const MOST: usize = 20_000;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Key {
    Pair(String, String),
    Name(String),
    Address(String),
}

impl Key {
    fn limit(&self) -> usize {
        match self {
            Key::Pair(..) => PAIR,
            Key::Name(_) => NAME,
            Key::Address(_) => ADDRESS,
        }
    }
}

#[derive(Default)]
struct Seen {
    failed: HashMap<Key, VecDeque<Instant>>,
    /// Who has logged in from where.
    known: HashSet<(String, String)>,
    /// Refusals told of already (until when), to log each once.
    told: HashMap<Key, Instant>,
}

#[derive(Default)]
pub struct Guard(Mutex<Seen>);

/// A login that may be tried. It counts as failed until it is said to have
/// succeeded, so that many at once are no way around the limit.
#[derive(Debug)]
pub struct Attempt {
    name: String,
    address: String,
    at: Instant,
}

/// Too many failures: how long to wait, and whether this is the first time
/// it is said (to be logged).
#[derive(Debug, PartialEq)]
pub struct Refused {
    pub wait: Duration,
    pub first: bool,
}

impl Refused {
    pub fn message(&self) -> String {
        let m = self.wait.as_secs().div_ceil(60).max(1);
        format!("Too many failed logins. Try again in {m} minute{}.", if m == 1 { "" } else { "s" })
    }
}

/// IPv6: a whole /64, which is one network's, often one computer's.
fn address(a: &str) -> String {
    match a.parse::<IpAddr>() {
        Ok(IpAddr::V6(v)) => {
            let s = v.segments();
            format!("{:x}:{:x}:{:x}:{:x}::/64", s[0], s[1], s[2], s[3])
        }
        _ => a.to_string(),
    }
}

fn name(n: &str) -> String {
    n.trim().to_ascii_lowercase().chars().take(64).collect()
}

impl Guard {
    pub fn begin(&self, user: &str, from: &str) -> Result<Attempt, Refused> {
        self.begin_at(user, from, Instant::now())
    }

    fn begin_at(&self, user: &str, from: &str, now: Instant) -> Result<Attempt, Refused> {
        let (name, address) = (name(user), address(from));
        let mut seen = self.0.lock().unwrap_or_else(|p| p.into_inner());
        let seen = &mut *seen;
        if seen.failed.len() > MOST {
            seen.failed.retain(|_, f| f.back().is_some_and(|t| now.duration_since(*t) < WINDOW));
        }
        seen.told.retain(|_, until| *until > now);
        let mut keys = vec![Key::Pair(name.clone(), address.clone()), Key::Address(address.clone())];
        if !seen.known.contains(&(name.clone(), address.clone())) {
            keys.push(Key::Name(name.clone()));
        }
        let mut refused: Option<(Duration, Key)> = None;
        for k in keys {
            let Some(f) = seen.failed.get_mut(&k) else { continue };
            while f.front().is_some_and(|t| now.duration_since(*t) >= WINDOW) {
                f.pop_front();
            }
            if f.len() >= k.limit() {
                let wait = WINDOW.saturating_sub(now.duration_since(f[f.len() - k.limit()]));
                if refused.as_ref().is_none_or(|r| wait > r.0) {
                    refused = Some((wait, k));
                }
            }
        }
        if let Some((wait, k)) = refused {
            let first = seen.told.insert(k, now + wait).is_none();
            return Err(Refused { wait, first });
        }
        for k in [Key::Pair(name.clone(), address.clone()), Key::Name(name.clone()), Key::Address(address.clone())] {
            seen.failed.entry(k).or_default().push_back(now);
        }
        Ok(Attempt { name, address, at: now })
    }

    /// The password was right (or never looked at).
    pub fn succeeded(&self, a: &Attempt) {
        let mut seen = self.0.lock().unwrap_or_else(|p| p.into_inner());
        seen.failed.remove(&Key::Pair(a.name.clone(), a.address.clone()));
        for k in [Key::Name(a.name.clone()), Key::Address(a.address.clone())] {
            if let Some(f) = seen.failed.get_mut(&k) {
                if let Some(i) = f.iter().position(|t| *t == a.at) {
                    f.remove(i);
                }
                if f.is_empty() {
                    seen.failed.remove(&k);
                }
            }
        }
        if seen.known.len() >= MOST {
            seen.known.clear();
        }
        seen.known.insert((a.name.clone(), a.address.clone()));
    }

    /// An administrator has given the user a new password: they may try it.
    pub fn forget(&self, user: &str) {
        let n = name(user);
        let mut seen = self.0.lock().unwrap_or_else(|p| p.into_inner());
        seen.failed.retain(|k, _| !matches!(k, Key::Pair(u, _) | Key::Name(u) if *u == n));
        seen.told.retain(|k, _| !matches!(k, Key::Pair(u, _) | Key::Name(u) if *u == n));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: Duration = Duration::from_secs(60);

    #[test]
    fn one_name_from_one_address() {
        let (g, t) = (Guard::default(), Instant::now());
        for i in 0..PAIR as u32 {
            g.begin_at("Alice", "10.0.0.1", t + MINUTE * i).unwrap();
        }
        let r = g.begin_at("alice ", "10.0.0.1", t + MINUTE * 5).unwrap_err();
        assert_eq!(r, Refused { wait: MINUTE * 10, first: true });
        assert_eq!(r.message(), "Too many failed logins. Try again in 10 minutes.");
        // refused ones are told of once, and do not make it longer
        assert_eq!(g.begin_at("alice", "10.0.0.1", t + MINUTE * 14).unwrap_err(), Refused { wait: MINUTE, first: false });
        // others, and she from elsewhere, are not concerned
        g.begin_at("bob", "10.0.0.1", t + MINUTE * 5).unwrap();
        g.begin_at("alice", "10.0.0.2", t + MINUTE * 5).unwrap();
        // one more once the first is old, then not again
        g.begin_at("alice", "10.0.0.1", t + MINUTE * 15).unwrap();
        assert!(g.begin_at("alice", "10.0.0.1", t + MINUTE * 15).unwrap_err().first);
        g.forget("ALICE");
        g.begin_at("alice", "10.0.0.1", t + MINUTE * 15).unwrap();
    }

    #[test]
    fn success_starts_afresh() {
        let (g, t) = (Guard::default(), Instant::now());
        for _ in 0..10 {
            for _ in 0..PAIR - 1 {
                g.begin_at("alice", "10.0.0.1", t).unwrap();
            }
            let a = g.begin_at("alice", "10.0.0.1", t).unwrap();
            g.succeeded(&a);
        }
        let g = Guard::default();
        // a whole class that logs in without mistakes never meets a limit
        for i in 0..ADDRESS * 3 {
            let a = g.begin_at(&format!("u{i}"), "10.0.0.9", t).unwrap();
            g.succeeded(&a);
        }
        assert!(g.0.lock().unwrap().failed.is_empty());
    }

    #[test]
    fn nobody_is_locked_out_from_afar() {
        let (g, t) = (Guard::default(), Instant::now());
        let a = g.begin_at("alice", "10.0.0.1", t).unwrap();
        g.succeeded(&a);
        for i in 0..NAME {
            g.begin_at("alice", &format!("198.51.100.{i}"), t).unwrap();
        }
        assert!(g.begin_at("alice", "203.0.113.5", t).is_err(), "guessing from many addresses");
        g.begin_at("alice", "10.0.0.1", t).unwrap();
    }

    #[test]
    fn one_address_with_many_names() {
        let (g, t) = (Guard::default(), Instant::now());
        for i in 0..ADDRESS {
            g.begin_at(&format!("u{i}"), &format!("2001:db8:1:2::{i:x}"), t).unwrap();
        }
        assert!(g.begin_at("x", "2001:db8:1:2:ffff::1", t).is_err(), "the same /64");
        g.begin_at("x", "2001:db8:1:3::1", t).unwrap();
        g.begin_at("x", "2001:db8:1:2::1", t + WINDOW).unwrap();
    }

    #[test]
    fn many_at_once() {
        let g = Guard::default();
        let let_in = std::thread::scope(|s| {
            let h: Vec<_> = (0..40).map(|_| s.spawn(|| g.begin("alice", "10.0.0.1").is_ok())).collect();
            h.into_iter().filter_map(|h| h.join().ok()).filter(|ok| *ok).count()
        });
        assert_eq!(let_in, PAIR);
    }
}
