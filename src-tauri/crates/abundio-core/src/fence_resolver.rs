//! The **Container firewall**'s DNS resolver (ADR-0077): one per install
//! of Abundio on each Docker engine, run by `abundio-server dns` in a
//! privileged container on the engine's host network
//! (`Containers::ensure_resolver`).
//!
//! Every lookup a fenced container makes is sent here (the fence's DNAT of
//! port 53). The container's network tells which Workspace asks; its rules
//! (`rules/<chain>.json`, written by Abundio) decide:
//!
//! - Block list mode: a blocked name is answered "no such domain"; anything
//!   else is looked up.
//! - Allow list mode: only an allowed name is looked up, and each IPv4
//!   address in its answer is opened in the Workspace's `ABUNDIOOK-` chain
//!   before the answer goes back, for the answer's lifetime (at least five
//!   minutes, renewed on each lookup).
//!
//! A refused name is counted in `blocked/<chain>.json` for the app's
//! **Blocked sites**. When a Workspace's rules change, addresses no longer
//! allowed are closed first, then `applied/<chain>.json` says which rules
//! version is in force, so the fence can cut connections only after that.
//!
//! The parser takes untrusted bytes from containers: every read is bounds
//! checked and a malformed message is dropped.

use std::collections::{BTreeSet, HashMap};
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::container_firewall::{Effective, FirewallMode, Verdict};

/// The first port resolvers listen on, on the engine's addresses; each
/// install sharing an engine takes its own from here on.
pub const RESOLVER_PORT: u16 = 53853;
/// The least time an opened address stays open.
pub const MIN_OPEN: Duration = Duration::from_secs(300);
/// How many refused names a Workspace's list keeps.
const BLOCKED_KEEP: usize = 100;

// ── DNS messages ──

/// The question of a DNS query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    /// Lower case, without the trailing dot.
    pub name: String,
    pub qtype: u16,
}

fn u16_at(b: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*b.get(i)?, *b.get(i + 1)?]))
}

fn u32_at(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_be_bytes([*b.get(i)?, *b.get(i + 1)?, *b.get(i + 2)?, *b.get(i + 3)?]))
}

/// Read a name at `i`, following compression pointers. Returns the name and
/// where the name ends in place (after its pointer, if any).
fn read_name(b: &[u8], mut i: usize) -> Option<(String, usize)> {
    let mut labels: Vec<String> = Vec::new();
    let mut end = None;
    let mut jumps = 0;
    loop {
        let len = *b.get(i)? as usize;
        if len == 0 {
            end.get_or_insert(i + 1);
            break;
        }
        if len & 0xC0 == 0xC0 {
            let ptr = (u16_at(b, i)? & 0x3FFF) as usize;
            end.get_or_insert(i + 2);
            jumps += 1;
            if jumps > 16 || ptr >= b.len() {
                return None;
            }
            i = ptr;
            continue;
        }
        if len & 0xC0 != 0 {
            return None;
        }
        let label = b.get(i + 1..i + 1 + len)?;
        labels.push(String::from_utf8_lossy(label).to_ascii_lowercase());
        if labels.iter().map(|l| l.len() + 1).sum::<usize>() > 255 {
            return None;
        }
        i += 1 + len;
    }
    Some((labels.join("."), end?))
}

/// The question of a query; `None` for anything else (a response, several
/// questions, a malformed message).
pub fn parse_query(b: &[u8]) -> Option<Question> {
    let flags = u16_at(b, 2)?;
    if flags & 0x8000 != 0 || u16_at(b, 4)? != 1 {
        return None;
    }
    let (name, end) = read_name(b, 12)?;
    let qtype = u16_at(b, end)?;
    u16_at(b, end + 2)?;
    Some(Question { name, qtype })
}

/// The answer "no such domain" to `query` (its header and question kept).
pub fn refuse(query: &[u8]) -> Option<Vec<u8>> {
    let (_, end) = read_name(query, 12)?;
    let qend = end + 4;
    let mut out = query.get(..qend)?.to_vec();
    let rd = out[2] & 0x01;
    out[2] = 0x80 | 0x04 | rd; // QR, AA, RD as asked
    out[3] = 0x80 | 0x03; // RA, NXDOMAIN
    out[6..12].fill(0); // no answers, authority or additional records
    Some(out)
}

/// The IPv4 addresses in a response's answers, with their lifetimes.
pub fn answer_ipv4s(b: &[u8]) -> Vec<(Ipv4Addr, u32)> {
    let mut out = Vec::new();
    let Some(qd) = u16_at(b, 4) else { return out };
    let Some(an) = u16_at(b, 6) else { return out };
    let mut i = 12;
    for _ in 0..qd {
        let Some((_, end)) = read_name(b, i) else { return out };
        i = end + 4;
    }
    for _ in 0..an {
        let Some((_, end)) = read_name(b, i) else { return out };
        let (Some(rtype), Some(ttl), Some(len)) = (u16_at(b, end), u32_at(b, end + 4), u16_at(b, end + 8)) else {
            return out;
        };
        let data = end + 10;
        let len = len as usize;
        if rtype == 1 && len == 4 {
            if let Some(a) = b.get(data..data + 4) {
                out.push((Ipv4Addr::new(a[0], a[1], a[2], a[3]), ttl));
            }
        }
        i = data + len;
        if i > b.len() {
            return out;
        }
    }
    out
}

// ── Rules and state files ──

/// One Workspace's rules, as Abundio writes them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolverRules {
    /// The fence chain (`ABUNDIO-<id>`), which names every file.
    pub chain: String,
    /// The Workspace network's subnet, `a.b.c.d/n`.
    pub subnet: String,
    /// Bumped by every change.
    pub version: u64,
    pub firewall: Effective,
}

/// One refused name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlockedSite {
    pub name: String,
    pub count: u64,
    /// Unix seconds.
    pub last: u64,
}

pub fn rules_path(dir: &Path, chain: &str) -> PathBuf {
    dir.join("rules").join(format!("{chain}.json"))
}
pub fn blocked_path(dir: &Path, chain: &str) -> PathBuf {
    dir.join("blocked").join(format!("{chain}.json"))
}
pub fn applied_path(dir: &Path, chain: &str) -> PathBuf {
    dir.join("applied").join(format!("{chain}.json"))
}

/// `ABUNDIO-<id>` → `ABUNDIOOK-<id>`, the chain of opened addresses.
pub fn ok_chain(chain: &str) -> Option<String> {
    let id = chain.strip_prefix(crate::container_fence::CHAIN_PREFIX)?;
    (!id.is_empty() && id.len() <= 20 && id.chars().all(|c| c.is_ascii_alphanumeric())).then(|| format!("ABUNDIOOK-{id}"))
}
/// `ABUNDIO-<id>` → `ABUNDIOAC-<id>`, the chain that accepts (and marks).
pub fn accept_chain(chain: &str) -> Option<String> {
    let id = chain.strip_prefix(crate::container_fence::CHAIN_PREFIX)?;
    (!id.is_empty() && id.len() <= 20 && id.chars().all(|c| c.is_ascii_alphanumeric())).then(|| format!("ABUNDIOAC-{id}"))
}

fn subnet_contains(subnet: &str, ip: Ipv4Addr) -> bool {
    let Some((addr, prefix)) = subnet.split_once('/') else { return false };
    let (Ok(addr), Ok(prefix)) = (addr.parse::<Ipv4Addr>(), prefix.parse::<u32>()) else { return false };
    if !(1..=32).contains(&prefix) {
        return false;
    }
    let mask = if prefix == 32 { u32::MAX } else { u32::MAX << (32 - prefix) };
    u32::from(addr) & mask == u32::from(ip) & mask
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

// ── Opening addresses ──

/// Opens and closes addresses in a Workspace's `ABUNDIOOK-` chain.
pub trait Opener: Send + Sync {
    fn open(&self, chain: &str, ip: Ipv4Addr) -> Result<(), String>;
    fn close(&self, chain: &str, ip: Ipv4Addr);
    /// Close every address of `chain` (the resolver starts afresh).
    fn flush(&self, chain: &str);
}

/// `iptables`, under the backend Docker uses.
pub struct Iptables {
    bin: String,
}

impl Iptables {
    pub fn detect() -> Result<Iptables, String> {
        for bin in ["iptables", "iptables-legacy"] {
            let ok = crate::shell_env::no_window(&mut std::process::Command::new(bin))
                .args(["-S", "DOCKER-USER"])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|s| s.success());
            if ok {
                return Ok(Iptables { bin: bin.to_string() });
            }
        }
        Err("the Docker engine has no DOCKER-USER chain".into())
    }

    fn run(&self, args: &[&str]) -> bool {
        crate::shell_env::no_window(&mut std::process::Command::new(&self.bin))
            .args(args)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }
}

impl Opener for Iptables {
    fn open(&self, chain: &str, ip: Ipv4Addr) -> Result<(), String> {
        let (Some(ok), Some(acc)) = (ok_chain(chain), accept_chain(chain)) else { return Err("bad chain".into()) };
        let dest = format!("{ip}/32");
        if self.run(&["-C", &ok, "-d", &dest, "-j", &acc]) || self.run(&["-A", &ok, "-d", &dest, "-j", &acc]) {
            Ok(())
        } else {
            Err(format!("cannot open {ip}"))
        }
    }
    fn close(&self, chain: &str, ip: Ipv4Addr) {
        if let (Some(ok), Some(acc)) = (ok_chain(chain), accept_chain(chain)) {
            let dest = format!("{ip}/32");
            while self.run(&["-D", &ok, "-d", &dest, "-j", &acc]) {}
        }
    }
    fn flush(&self, chain: &str) {
        if let Some(ok) = ok_chain(chain) {
            self.run(&["-F", &ok]);
        }
    }
}

// ── The resolver ──

struct Opened {
    until: Instant,
    /// The names whose answers opened it.
    names: BTreeSet<String>,
}

#[derive(Default)]
struct State {
    rules: HashMap<String, ResolverRules>,
    opened: HashMap<String, HashMap<Ipv4Addr, Opened>>,
    blocked: HashMap<String, Vec<BlockedSite>>,
    blocked_dirty: BTreeSet<String>,
}

/// Looks names up for fenced containers.
pub struct Resolver {
    dir: PathBuf,
    upstreams: Vec<SocketAddr>,
    opener: Box<dyn Opener>,
    state: Mutex<State>,
}

/// Where a lookup that is allowed goes: the nameservers of the engine's
/// own `/etc/resolv.conf`.
pub fn upstreams_from(resolv_conf: &str) -> Vec<SocketAddr> {
    resolv_conf
        .lines()
        .filter_map(|l| l.trim().strip_prefix("nameserver"))
        .filter_map(|v| v.trim().parse::<IpAddr>().ok())
        .map(|ip| SocketAddr::new(ip, 53))
        .collect()
}

impl Resolver {
    /// `dir`'s `rules/`, `blocked/` and `applied/` folders are made by
    /// Abundio, never here: the resolver runs as root, and on a Linux Host
    /// a folder it made would be root's, so Abundio could not write its
    /// rules there.
    pub fn new(dir: PathBuf, upstreams: Vec<SocketAddr>, opener: Box<dyn Opener>) -> Arc<Resolver> {
        let r = Arc::new(Resolver { dir, upstreams, opener, state: Mutex::new(State::default()) });
        // Anything opened before this start is unknown: close it.
        r.reload(true);
        r
    }

    /// Read every Workspace's rules again. Addresses a changed rule no
    /// longer allows are closed before the new version is said applied.
    pub fn reload(&self, starting: bool) {
        let mut fresh: HashMap<String, ResolverRules> = HashMap::new();
        if let Ok(entries) = std::fs::read_dir(self.dir.join("rules")) {
            for e in entries.flatten() {
                let Ok(text) = std::fs::read_to_string(e.path()) else { continue };
                let Ok(rules) = serde_json::from_str::<ResolverRules>(&text) else { continue };
                if ok_chain(&rules.chain).is_some() {
                    fresh.insert(rules.chain.clone(), rules);
                }
            }
        }
        let mut st = self.state.lock().unwrap();
        if starting {
            for chain in fresh.keys() {
                self.opener.flush(chain);
            }
        }
        // Chains gone, or no longer in Allow list mode: close everything.
        let gone: Vec<String> = st
            .opened
            .keys()
            .filter(|c| fresh.get(*c).is_none_or(|r| r.firewall.mode != FirewallMode::Allow))
            .cloned()
            .collect();
        for chain in gone {
            if let Some(ips) = st.opened.remove(&chain) {
                for ip in ips.keys() {
                    self.opener.close(&chain, *ip);
                }
            }
        }
        for (chain, rules) in &fresh {
            let changed = st.rules.get(chain).is_none_or(|old| old.version != rules.version);
            if !changed && !starting {
                continue;
            }
            if let Some(ips) = st.opened.get_mut(chain) {
                let firewall = &rules.firewall;
                ips.retain(|ip, o| {
                    o.names.retain(|n| firewall.verdict(n) == Verdict::Resolve);
                    let keep = !o.names.is_empty();
                    if !keep {
                        self.opener.close(chain, *ip);
                    }
                    keep
                });
            }
            let _ = std::fs::write(
                applied_path(&self.dir, chain),
                serde_json::json!({ "version": rules.version }).to_string(),
            );
        }
        st.rules = fresh;
    }

    /// Close addresses whose time is up; write changed blocked lists.
    pub fn tick(&self) {
        let now = Instant::now();
        let mut st = self.state.lock().unwrap();
        for (chain, ips) in st.opened.iter_mut() {
            ips.retain(|ip, o| {
                let keep = o.until > now;
                if !keep {
                    self.opener.close(chain, *ip);
                }
                keep
            });
        }
        let dirty: Vec<String> = std::mem::take(&mut st.blocked_dirty).into_iter().collect();
        for chain in dirty {
            if let Some(list) = st.blocked.get(&chain) {
                let _ = std::fs::write(blocked_path(&self.dir, &chain), serde_json::to_vec(list).unwrap_or_default());
            }
        }
    }

    fn rules_for(&self, from: Ipv4Addr) -> Option<ResolverRules> {
        self.state.lock().unwrap().rules.values().find(|r| subnet_contains(&r.subnet, from)).cloned()
    }

    fn note_blocked(&self, chain: &str, name: &str) {
        let mut st = self.state.lock().unwrap();
        let list = st.blocked.entry(chain.to_string()).or_default();
        let now = now_secs();
        match list.iter_mut().find(|b| b.name == name) {
            Some(b) => {
                b.count += 1;
                b.last = now;
            }
            None => list.push(BlockedSite { name: name.to_string(), count: 1, last: now }),
        }
        list.sort_by_key(|b| std::cmp::Reverse(b.last));
        list.truncate(BLOCKED_KEEP);
        st.blocked_dirty.insert(chain.to_string());
    }

    /// The answer to one query from `from`, or `None` to drop it.
    /// `forward` looks an allowed query up.
    pub fn answer(&self, from: Ipv4Addr, query: &[u8], forward: &dyn Fn(&[u8]) -> Option<Vec<u8>>) -> Option<Vec<u8>> {
        let q = parse_query(query)?;
        let rules = self.rules_for(from)?;
        if rules.firewall.verdict(&q.name) == Verdict::Refuse {
            self.note_blocked(&rules.chain, &q.name);
            return refuse(query);
        }
        let reply = forward(query)?;
        if rules.firewall.mode != FirewallMode::Allow {
            return Some(reply);
        }
        // The rules may have changed while the name was looked up: decide
        // again under the lock `reload` takes, so nothing is opened under
        // rules no longer in force, and a reload after this closes what this
        // opened if the new rules refuse it.
        let mut st = self.state.lock().unwrap();
        let now = st.rules.get(&rules.chain).filter(|r| subnet_contains(&r.subnet, from)).cloned()?;
        if now.firewall.verdict(&q.name) == Verdict::Refuse {
            drop(st);
            self.note_blocked(&rules.chain, &q.name);
            return refuse(query);
        }
        if now.firewall.mode != FirewallMode::Allow {
            return Some(reply);
        }
        let until = |ttl: u32| Instant::now() + Duration::from_secs(u64::from(ttl)).max(MIN_OPEN);
        for (ip, ttl) in answer_ipv4s(&reply) {
            // Already open: only its time and names change, with no iptables
            // run while every other lookup waits on this lock.
            let open = st.opened.get(&rules.chain).is_some_and(|ips| ips.contains_key(&ip));
            if !open {
                if let Err(e) = self.opener.open(&rules.chain, ip) {
                    eprintln!("abundio dns: {e}");
                    continue;
                }
            }
            let o = st
                .opened
                .entry(rules.chain.clone())
                .or_default()
                .entry(ip)
                .or_insert_with(|| Opened { until: Instant::now(), names: BTreeSet::new() });
            o.until = o.until.max(until(ttl));
            o.names.insert(q.name.clone());
        }
        Some(reply)
    }

    /// Look `query` up with the upstream nameservers, over UDP (TCP when the
    /// answer is cut short). Only a reply from the nameserver asked, to this
    /// query (its id and question), counts: anything else that reaches the
    /// socket, such as a reply a container forged, is dropped.
    pub fn forward(&self, query: &[u8]) -> Option<Vec<u8>> {
        for up in &self.upstreams {
            let bind: SocketAddr = if up.is_ipv4() { "0.0.0.0:0".parse().ok()? } else { "[::]:0".parse().ok()? };
            let Ok(sock) = UdpSocket::bind(bind) else { continue };
            // A connected socket takes datagrams from `up` only.
            if sock.connect(up).is_err() || sock.send(query).is_err() {
                continue;
            }
            let deadline = Instant::now() + Duration::from_secs(3);
            let mut buf = vec![0u8; 4096];
            let reply = loop {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() || sock.set_read_timeout(Some(left)).is_err() {
                    break None;
                }
                let Ok(n) = sock.recv(&mut buf) else { break None };
                if is_reply_to(query, &buf[..n]) {
                    break Some(buf[..n].to_vec());
                }
            };
            let Some(reply) = reply else { continue };
            if reply[2] & 0x02 != 0 {
                if let Some(full) = forward_tcp(query, *up) {
                    return Some(full);
                }
            }
            return Some(reply);
        }
        None
    }
}

/// Whether `reply` answers `query`: a response with its id and question.
pub fn is_reply_to(query: &[u8], reply: &[u8]) -> bool {
    let (Some(q), Some(flags)) = (parse_query(query), u16_at(reply, 2)) else { return false };
    if reply.get(..2) != query.get(..2) || flags & 0x8000 == 0 || u16_at(reply, 4) != Some(1) {
        return false;
    }
    let Some((name, end)) = read_name(reply, 12) else { return false };
    name == q.name && u16_at(reply, end) == Some(q.qtype) && u16_at(reply, end + 2).is_some()
}

/// Bounds the lookups in flight, overall and per container address, so a
/// container flooding the resolver slows only itself.
pub struct InFlight {
    max_total: usize,
    max_each: usize,
    now: Mutex<(usize, HashMap<Ipv4Addr, usize>)>,
}

/// A lookup's place in `InFlight`, given back when dropped.
pub struct Slot {
    of: Arc<InFlight>,
    from: Ipv4Addr,
}

impl InFlight {
    pub fn new(max_total: usize, max_each: usize) -> InFlight {
        InFlight { max_total, max_each, now: Mutex::new((0, HashMap::new())) }
    }

    /// A place for one more lookup from `from`, or `None` when full.
    pub fn take(self: &Arc<Self>, from: Ipv4Addr) -> Option<Slot> {
        let mut g = self.now.lock().unwrap();
        let mine = g.1.get(&from).copied().unwrap_or(0);
        if g.0 >= self.max_total || mine >= self.max_each {
            return None;
        }
        g.0 += 1;
        g.1.insert(from, mine + 1);
        Some(Slot { of: self.clone(), from })
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut g = self.of.now.lock().unwrap();
        g.0 = g.0.saturating_sub(1);
        if let Some(n) = g.1.get_mut(&self.from) {
            *n -= 1;
            if *n == 0 {
                g.1.remove(&self.from);
            }
        }
    }
}

/// Lookups in flight at once, over all containers.
const MAX_IN_FLIGHT: usize = 256;
/// Lookups in flight at once from one container address.
const MAX_IN_FLIGHT_EACH: usize = 32;

fn read_framed(s: &mut TcpStream) -> Option<Vec<u8>> {
    let mut len = [0u8; 2];
    s.read_exact(&mut len).ok()?;
    let mut msg = vec![0u8; u16::from_be_bytes(len) as usize];
    s.read_exact(&mut msg).ok()?;
    Some(msg)
}

fn write_framed(s: &mut TcpStream, msg: &[u8]) -> bool {
    let Ok(len) = u16::try_from(msg.len()) else { return false };
    s.write_all(&len.to_be_bytes()).is_ok() && s.write_all(msg).is_ok()
}

fn forward_tcp(query: &[u8], up: SocketAddr) -> Option<Vec<u8>> {
    let mut s = TcpStream::connect_timeout(&up, Duration::from_secs(3)).ok()?;
    let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
    write_framed(&mut s, query).then_some(())?;
    read_framed(&mut s).filter(|r| is_reply_to(query, r))
}

/// Run the resolver on `port` with the rules in `dir` until the process
/// ends.
pub fn run(dir: PathBuf, port: u16) -> Result<(), String> {
    let opener = Iptables::detect()?;
    let upstreams = upstreams_from(&std::fs::read_to_string("/etc/resolv.conf").unwrap_or_default());
    if upstreams.is_empty() {
        return Err("no nameserver in /etc/resolv.conf".into());
    }
    for sub in ["rules", "blocked", "applied"] {
        if !dir.join(sub).is_dir() {
            return Err(format!("{} is missing (Abundio makes it)", dir.join(sub).display()));
        }
    }
    let r = Resolver::new(dir, upstreams, Box::new(opener));
    let busy = Arc::new(InFlight::new(MAX_IN_FLIGHT, MAX_IN_FLIGHT_EACH));
    let udp = Arc::new(UdpSocket::bind(("0.0.0.0", port)).map_err(|e| format!("cannot listen on UDP {port}: {e}"))?);
    let tcp = TcpListener::bind(("0.0.0.0", port)).map_err(|e| format!("cannot listen on TCP {port}: {e}"))?;
    eprintln!("abundio dns: listening on {port}");
    {
        let r = r.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_secs(1));
            r.reload(false);
            r.tick();
        });
    }
    {
        let (r, busy) = (r.clone(), busy.clone());
        std::thread::spawn(move || {
            for conn in tcp.incoming().flatten() {
                let r = r.clone();
                let Ok(SocketAddr::V4(from)) = conn.peer_addr() else { continue };
                // Full: the connection is closed at once.
                let Some(slot) = busy.take(*from.ip()) else { continue };
                std::thread::spawn(move || {
                    let _slot = slot;
                    let mut conn = conn;
                    let _ = conn.set_read_timeout(Some(Duration::from_secs(10)));
                    while let Some(q) = read_framed(&mut conn) {
                        let Some(reply) = r.answer(*from.ip(), &q, &|q| r.forward(q)) else { return };
                        if !write_framed(&mut conn, &reply) {
                            return;
                        }
                    }
                });
            }
        });
    }
    let mut buf = vec![0u8; 4096];
    loop {
        let Ok((n, from)) = udp.recv_from(&mut buf) else { continue };
        let SocketAddr::V4(from4) = from else { continue };
        // Full: the query is dropped, and the container asks again.
        let Some(slot) = busy.take(*from4.ip()) else { continue };
        let query = buf[..n].to_vec();
        let (r, udp) = (r.clone(), udp.clone());
        std::thread::spawn(move || {
            let _slot = slot;
            if let Some(reply) = r.answer(*from4.ip(), &query, &|q| r.forward(q)) {
                let _ = udp.send_to(&reply, from);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::container_firewall::Firewall;

    fn query(name: &str) -> Vec<u8> {
        let mut q = vec![0x12, 0x34, 0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0];
        for l in name.split('.') {
            q.push(l.len() as u8);
            q.extend(l.as_bytes());
        }
        q.extend([0, 0, 1, 0, 1]);
        q
    }

    /// A response to `q` with one CNAME (compressed) and A records.
    fn response(q: &[u8], ips: &[([u8; 4], u32)]) -> Vec<u8> {
        let mut r = q.to_vec();
        r[2] = 0x81;
        r[3] = 0x80;
        r[7] = (ips.len() + 1) as u8;
        // CNAME: name = pointer to the question, data = "x" + pointer.
        r.extend([0xC0, 12, 0, 5, 0, 1, 0, 0, 0, 60, 0, 4, 1, b'x', 0xC0, 12]);
        for (ip, ttl) in ips {
            r.extend([0xC0, 12, 0, 1, 0, 1]);
            r.extend(ttl.to_be_bytes());
            r.extend([0, 4]);
            r.extend(ip);
        }
        r
    }

    #[derive(Default)]
    struct Fake(Mutex<Vec<String>>);
    impl Opener for Arc<Fake> {
        fn open(&self, chain: &str, ip: Ipv4Addr) -> Result<(), String> {
            self.0.lock().unwrap().push(format!("open {chain} {ip}"));
            Ok(())
        }
        fn close(&self, chain: &str, ip: Ipv4Addr) {
            self.0.lock().unwrap().push(format!("close {chain} {ip}"));
        }
        fn flush(&self, chain: &str) {
            self.0.lock().unwrap().push(format!("flush {chain}"));
        }
    }

    fn write_rules(dir: &Path, fw: Firewall, version: u64) {
        let rules = ResolverRules {
            chain: "ABUNDIO-abc".into(),
            subnet: "172.30.0.0/16".into(),
            version,
            firewall: fw.effective(&[]),
        };
        for sub in ["rules", "blocked", "applied"] {
            std::fs::create_dir_all(dir.join(sub)).unwrap();
        }
        std::fs::write(rules_path(dir, "ABUNDIO-abc"), serde_json::to_string(&rules).unwrap()).unwrap();
    }

    #[test]
    fn queries_and_answers_are_read_and_refused() {
        let q = query("API.GitHub.com");
        assert_eq!(parse_query(&q), Some(Question { name: "api.github.com".into(), qtype: 1 }));
        let r = response(&q, &[([140, 82, 112, 3], 30), ([140, 82, 112, 4], 900)]);
        assert_eq!(parse_query(&r), None, "a response is not a query");
        assert_eq!(answer_ipv4s(&r), vec![(Ipv4Addr::new(140, 82, 112, 3), 30), (Ipv4Addr::new(140, 82, 112, 4), 900)]);
        let no = refuse(&q).unwrap();
        assert_eq!(no[3] & 0x0F, 3);
        assert_eq!(no[2] & 0x80, 0x80);
        assert_eq!(&no[..2], &q[..2]);
        assert_eq!(u16::from_be_bytes([no[6], no[7]]), 0);
    }

    #[test]
    fn malformed_messages_are_dropped() {
        assert_eq!(parse_query(&[]), None);
        assert_eq!(parse_query(&[0; 11]), None);
        let mut looped = query("a.b");
        looped[12] = 0xC0;
        looped[13] = 12; // a pointer to itself
        assert_eq!(parse_query(&looped), None);
        let mut long = query("a.b");
        long[12] = 60; // a label running past the end
        assert_eq!(parse_query(&long), None);
        assert!(answer_ipv4s(&[0, 0, 0x81, 0x80, 0, 0, 0, 5, 0, 0, 0, 0]).is_empty());
    }

    #[test]
    fn allow_list_mode_opens_only_what_it_answered_and_closes_what_a_change_disallows() {
        let dir = tempfile::tempdir().unwrap();
        let fake = Arc::new(Fake::default());
        let fw = Firewall {
            mode: FirewallMode::Allow,
            allow: vec!["github.com".into(), "example.org".into()],
            ..Default::default()
        };
        write_rules(dir.path(), fw, 1);
        let r = Resolver::new(dir.path().into(), vec![], Box::new(fake.clone()));
        let from = Ipv4Addr::new(172, 30, 0, 2);
        let up = |q: &[u8]| Some(response(q, &[([140, 82, 112, 3], 30)]));
        assert!(r.answer(from, &query("api.github.com"), &up).is_some());
        let no = r.answer(from, &query("evil.io"), &up).unwrap();
        assert_eq!(no[3] & 0x0F, 3, "refused");
        assert!(r.answer(Ipv4Addr::new(10, 0, 0, 1), &query("github.com"), &up).is_none(), "not a fenced container");
        assert_eq!(*fake.0.lock().unwrap(), vec!["flush ABUNDIO-abc", "open ABUNDIO-abc 140.82.112.3"]);
        r.tick();
        let blocked: Vec<BlockedSite> =
            serde_json::from_str(&std::fs::read_to_string(blocked_path(dir.path(), "ABUNDIO-abc")).unwrap()).unwrap();
        assert_eq!((blocked[0].name.as_str(), blocked[0].count), ("evil.io", 1));
        // github.com is no longer allowed: its address closes, then the
        // version is applied.
        let fw = Firewall { mode: FirewallMode::Allow, allow: vec!["example.org".into()], ..Default::default() };
        write_rules(dir.path(), fw, 2);
        r.reload(false);
        assert_eq!(fake.0.lock().unwrap().last().unwrap(), "close ABUNDIO-abc 140.82.112.3");
        let applied: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(applied_path(dir.path(), "ABUNDIO-abc")).unwrap()).unwrap();
        assert_eq!(applied["version"], 2);
    }

    #[test]
    fn block_list_mode_refuses_only_blocked_names_and_opens_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let fake = Arc::new(Fake::default());
        write_rules(dir.path(), Firewall { mode: FirewallMode::Block, block: vec!["tiktok.com".into()], ..Default::default() }, 1);
        let r = Resolver::new(dir.path().into(), vec![], Box::new(fake.clone()));
        let from = Ipv4Addr::new(172, 30, 9, 9);
        let up = |q: &[u8]| Some(response(q, &[([1, 2, 3, 4], 30)]));
        assert_eq!(r.answer(from, &query("www.tiktok.com"), &up).unwrap()[3] & 0x0F, 3);
        assert_eq!(answer_ipv4s(&r.answer(from, &query("github.com"), &up).unwrap()).len(), 1);
        assert!(fake.0.lock().unwrap().iter().all(|c| !c.starts_with("open")));
    }

    #[test]
    fn a_rules_change_during_a_lookup_opens_nothing_the_new_rules_refuse() {
        let dir = tempfile::tempdir().unwrap();
        let fake = Arc::new(Fake::default());
        let allow = |names: &[&str]| Firewall {
            mode: FirewallMode::Allow,
            allow: names.iter().map(|n| n.to_string()).collect(),
            ..Default::default()
        };
        write_rules(dir.path(), allow(&["github.com"]), 1);
        let r = Resolver::new(dir.path().into(), vec![], Box::new(fake.clone()));
        let from = Ipv4Addr::new(172, 30, 0, 2);
        // github.com is taken off while its lookup is on the way.
        let up = |q: &[u8]| {
            write_rules(dir.path(), allow(&["example.org"]), 2);
            r.reload(false);
            Some(response(q, &[([140, 82, 112, 3], 30)]))
        };
        let reply = r.answer(from, &query("github.com"), &up).unwrap();
        assert_eq!(reply[3] & 0x0F, 3, "refused under the new rules");
        assert!(fake.0.lock().unwrap().iter().all(|c| !c.starts_with("open")), "{:?}", fake.0.lock().unwrap());
    }

    #[test]
    fn an_address_already_open_is_not_opened_again() {
        let dir = tempfile::tempdir().unwrap();
        let fake = Arc::new(Fake::default());
        let fw = Firewall { mode: FirewallMode::Allow, allow: vec!["github.com".into()], ..Default::default() };
        write_rules(dir.path(), fw, 1);
        let r = Resolver::new(dir.path().into(), vec![], Box::new(fake.clone()));
        let from = Ipv4Addr::new(172, 30, 0, 2);
        let up = |q: &[u8]| Some(response(q, &[([140, 82, 112, 3], 30)]));
        for _ in 0..3 {
            r.answer(from, &query("github.com"), &up).unwrap();
        }
        r.answer(from, &query("api.github.com"), &up).unwrap();
        let opens = fake.0.lock().unwrap().iter().filter(|c| c.starts_with("open")).count();
        assert_eq!(opens, 1);
        // Taking one name off keeps it open for the other.
        let fw = Firewall { mode: FirewallMode::Allow, allow: vec!["=api.github.com".into()], ..Default::default() };
        write_rules(dir.path(), fw, 2);
        r.reload(false);
        assert!(fake.0.lock().unwrap().iter().all(|c| !c.starts_with("close")));
    }

    #[test]
    fn only_a_reply_to_the_query_counts() {
        let q = query("github.com");
        let good = response(&q, &[([1, 2, 3, 4], 30)]);
        assert!(is_reply_to(&q, &good));
        let mut other_id = good.clone();
        other_id[1] ^= 1;
        assert!(!is_reply_to(&q, &other_id));
        assert!(!is_reply_to(&q, &response(&query("evil.io"), &[([1, 2, 3, 4], 30)])), "another question");
        assert!(!is_reply_to(&q, &q), "a query is no reply");
    }

    #[test]
    fn forward_takes_no_reply_from_anyone_but_the_nameserver() {
        let up = UdpSocket::bind("127.0.0.1:0").unwrap();
        let r = Resolver::new(tempfile::tempdir().unwrap().path().into(), vec![up.local_addr().unwrap()], Box::new(Arc::new(Fake::default())));
        let q = query("github.com");
        let t = std::thread::spawn(move || {
            let mut buf = [0u8; 512];
            let (n, from) = up.recv_from(&mut buf).unwrap();
            // A stranger's forgery first, then a stale id, then the answer.
            let forger = UdpSocket::bind("127.0.0.1:0").unwrap();
            forger.send_to(&response(&buf[..n], &[([6, 6, 6, 6], 30)]), from).unwrap();
            let mut stale = response(&buf[..n], &[([7, 7, 7, 7], 30)]);
            stale[0] ^= 0xFF;
            up.send_to(&stale, from).unwrap();
            up.send_to(&response(&buf[..n], &[([1, 2, 3, 4], 30)]), from).unwrap();
        });
        let reply = r.forward(&q).unwrap();
        t.join().unwrap();
        assert_eq!(answer_ipv4s(&reply), vec![(Ipv4Addr::new(1, 2, 3, 4), 30)]);
    }

    #[test]
    fn one_container_cannot_take_every_lookup() {
        let f = Arc::new(InFlight::new(3, 2));
        let (a, b) = (Ipv4Addr::new(172, 30, 0, 2), Ipv4Addr::new(172, 31, 0, 2));
        let a1 = f.take(a).unwrap();
        let _a2 = f.take(a).unwrap();
        assert!(f.take(a).is_none(), "its own share is used");
        let _b1 = f.take(b).unwrap();
        assert!(f.take(b).is_none(), "all are used");
        drop(a1);
        assert!(f.take(b).is_some(), "a finished lookup frees its place");
    }

    #[test]
    fn nameservers_come_from_resolv_conf() {
        let ups = upstreams_from("# x\nnameserver 192.168.65.7\nnameserver ::1\nsearch local\n");
        assert_eq!(ups, vec!["192.168.65.7:53".parse().unwrap(), "[::1]:53".parse().unwrap()]);
    }

    #[test]
    fn chain_names_are_derived_and_checked() {
        assert_eq!(ok_chain("ABUNDIO-3f2a9c1e77b0").as_deref(), Some("ABUNDIOOK-3f2a9c1e77b0"));
        assert_eq!(accept_chain("ABUNDIO-3f2a9c1e77b0").as_deref(), Some("ABUNDIOAC-3f2a9c1e77b0"));
        assert_eq!(ok_chain("ABUNDIO-a;b"), None);
        assert_eq!(ok_chain("OTHER-a"), None);
    }
}
