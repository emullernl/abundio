//! The **Network fence** of a Container workspace (ADR-0074): the iptables
//! rules that let a container reach the internet but not the programs on
//! its Host, except Abundio's own container listener.
//!
//! The rules are set from outside the container, by a short-lived helper
//! container (`--privileged --network host`, the helper image from
//! `container_image`) running the script `apply_script` writes, in the
//! Docker engine's own network namespace (the Docker Desktop, Colima or
//! OrbStack VM, or the Linux host).
//!
//! Each Workspace gets its own chain (`chain_name`), jumped to for packets
//! from its network's subnet from two places:
//!
//! - `DOCKER-USER` (in `FORWARD`): packets the engine routes elsewhere, such
//!   as to the Mac through the VM's gateway, or to another Docker network.
//! - `INPUT`: packets for the engine's own addresses, such as the network's
//!   gateway or `docker0` on native Linux, where the listener lives.
//!
//! The chain, in order:
//!
//! 1. replies on connections already allowed: `RETURN` (the caller chain
//!    decides, as it would without the fence);
//! 2. TCP to each Host address on each allowed port: `ACCEPT`;
//! 3. anything else to a Host address, or to a private, link-local or
//!    carrier-grade NAT range: `REJECT` (TCP with a reset, so a blocked
//!    connection fails at once instead of timing out);
//! 4. everything else (the internet): `RETURN`.
//!
//! The chain is rebuilt behind a leading catch-all `REJECT` that is removed
//! last, so a rebuild never lets traffic through half-done (it fails
//! closed). Docker's embedded DNS server answers inside the container's own
//! network namespace, so it needs no rule.
//!
//! Every value that reaches a script is parsed in Rust and written back
//! from the parsed form, so no input text is ever pasted into a script.
//! IPv4 only: Abundio's container networks are made without IPv6.

use std::net::Ipv4Addr;

/// Every chain name starts with this.
pub const CHAIN_PREFIX: &str = "ABUNDIO-";
/// The longest chain name iptables accepts.
const MAX_CHAIN_LEN: usize = 28;
/// How many characters of the Workspace id go into a chain name.
const CHAIN_ID_LEN: usize = 12;

/// Ranges no container may reach: private (RFC 1918), link-local and
/// carrier-grade NAT (RFC 6598).
pub const BLOCKED_RANGES: &[&str] = &["10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16", "169.254.0.0/16", "100.64.0.0/10"];

/// The exit code `apply_script` uses when the engine has no `DOCKER-USER`
/// chain under either iptables backend.
pub const EXIT_NO_BACKEND: i32 = 3;

/// The last line `apply_script` prints on success.
pub const FENCED_MARKER: &str = "fenced";

/// One Workspace's fence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FenceSpec {
    /// `ABUNDIO-<up to 20 letters and digits>`, at most 28 characters
    /// (`chain_name`).
    pub chain: String,
    /// The Workspace network's subnet, `a.b.c.d/n`.
    pub subnet: String,
    /// The addresses that reach the Host from the container, such as
    /// `192.168.5.2` (Colima's gateway to the Mac) or `172.17.0.1`
    /// (`docker0` on native Linux).
    pub host_ips: Vec<String>,
    /// The Host ports the container may reach (Abundio's listener).
    pub allowed_ports: Vec<u16>,
}

/// The chain name for a Workspace: `ABUNDIO-` and the first 12 letters and
/// digits of its id (a hash of the id when it has none).
pub fn chain_name(workspace_id: &str) -> String {
    let mut id: String = workspace_id.chars().filter(char::is_ascii_alphanumeric).take(CHAIN_ID_LEN).collect();
    if id.is_empty() {
        // FNV-1a, so an odd id still gets a stable name of its own.
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for b in workspace_id.bytes() {
            hash = (hash ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        }
        id = format!("{hash:012x}")[..CHAIN_ID_LEN].to_string();
    }
    format!("{CHAIN_PREFIX}{id}")
}

/// The fence's inputs, each checked and rewritten from its parsed form.
struct Checked {
    chain: String,
    subnet: String,
    host_ips: Vec<String>,
    ports: Vec<u16>,
}

fn invalid(what: &str) -> String {
    format!("Network fence: {what}")
}

fn check_chain(chain: &str) -> Result<String, String> {
    let id = chain.strip_prefix(CHAIN_PREFIX).ok_or_else(|| invalid("chain name must start with ABUNDIO-"))?;
    if id.is_empty() || chain.len() > MAX_CHAIN_LEN || !id.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err(invalid("chain name must be ABUNDIO- and up to 20 letters or digits"));
    }
    Ok(chain.to_string())
}

fn check_ipv4(text: &str) -> Result<Ipv4Addr, String> {
    text.parse::<Ipv4Addr>().map_err(|_| invalid("not an IPv4 address"))
}

/// `a.b.c.d/n`, written back as the network address (`172.22.0.5/16` →
/// `172.22.0.0/16`).
fn check_subnet(text: &str) -> Result<String, String> {
    let (addr, prefix) = text.split_once('/').ok_or_else(|| invalid("subnet must be a.b.c.d/n"))?;
    let addr = check_ipv4(addr)?;
    if prefix.is_empty() || !prefix.chars().all(|c| c.is_ascii_digit()) {
        return Err(invalid("subnet prefix must be a number"));
    }
    let prefix: u32 = prefix.parse().map_err(|_| invalid("subnet prefix must be a number"))?;
    if !(8..=30).contains(&prefix) {
        return Err(invalid("subnet prefix must be between 8 and 30"));
    }
    let mask = u32::MAX << (32 - prefix);
    let network = Ipv4Addr::from(u32::from(addr) & mask);
    Ok(format!("{network}/{prefix}"))
}

fn check(spec: &FenceSpec) -> Result<Checked, String> {
    let chain = check_chain(&spec.chain)?;
    let subnet = check_subnet(&spec.subnet)?;
    let mut host_ips = Vec::new();
    for ip in &spec.host_ips {
        let ip = check_ipv4(ip)?;
        if ip.is_unspecified() || ip.is_broadcast() {
            return Err(invalid("a Host address cannot be 0.0.0.0 or 255.255.255.255"));
        }
        let ip = ip.to_string();
        if !host_ips.contains(&ip) {
            host_ips.push(ip);
        }
    }
    let mut ports = Vec::new();
    for &port in &spec.allowed_ports {
        if port == 0 {
            return Err(invalid("port 0 cannot be allowed"));
        }
        if !ports.contains(&port) {
            ports.push(port);
        }
    }
    Ok(Checked { chain, subnet, host_ips, ports })
}

/// Picks the iptables backend the engine's Docker uses, or exits with
/// `EXIT_NO_BACKEND`.
const PICK_BACKEND: &str = r#"if iptables -S DOCKER-USER >/dev/null 2>&1; then
  IPT=iptables
elif iptables-legacy -S DOCKER-USER >/dev/null 2>&1; then
  IPT=iptables-legacy
else
  echo "abundio: the Docker engine has no DOCKER-USER chain (tried iptables and iptables-legacy), so the network fence cannot be set" >&2
  exit 3
fi
"#;

/// The POSIX `sh` script that sets one Workspace's fence. Running it again
/// gives the same rules. Prints `fenced` last on success; exits 3 when no
/// iptables backend has `DOCKER-USER`, and non-zero on any other failure.
pub fn apply_script(spec: &FenceSpec) -> Result<String, String> {
    let c = check(spec)?;
    let (chain, subnet) = (&c.chain, &c.subnet);
    let mut s = String::from("set -eu\n");
    s.push_str(PICK_BACKEND);
    s.push_str(&format!("CHAIN={chain}\nSUBNET={subnet}\n"));
    // (Re)make the chain, closed while it is rebuilt.
    s.push_str("$IPT -N \"$CHAIN\" 2>/dev/null || true\n");
    s.push_str("$IPT -F \"$CHAIN\"\n");
    s.push_str("$IPT -A \"$CHAIN\" -j REJECT\n");
    s.push_str("$IPT -A \"$CHAIN\" -m conntrack --ctstate ESTABLISHED,RELATED -j RETURN\n");
    for ip in &c.host_ips {
        for port in &c.ports {
            s.push_str(&format!("$IPT -A \"$CHAIN\" -d {ip} -p tcp --dport {port} -j ACCEPT\n"));
        }
    }
    let blocked = c.host_ips.iter().map(String::as_str).chain(BLOCKED_RANGES.iter().copied());
    for dest in blocked {
        s.push_str(&format!("$IPT -A \"$CHAIN\" -d {dest} -p tcp -j REJECT --reject-with tcp-reset\n"));
        s.push_str(&format!("$IPT -A \"$CHAIN\" -d {dest} -j REJECT\n"));
    }
    s.push_str("$IPT -A \"$CHAIN\" -j RETURN\n");
    // Jump to it once from each place.
    for from in ["DOCKER-USER", "INPUT"] {
        s.push_str(&format!(
            "$IPT -C {from} -s \"$SUBNET\" -j \"$CHAIN\" 2>/dev/null || $IPT -I {from} 1 -s \"$SUBNET\" -j \"$CHAIN\"\n"
        ));
    }
    // Open: drop the catch-all at the top.
    s.push_str("$IPT -D \"$CHAIN\" 1\n");
    s.push_str(&format!("echo {FENCED_MARKER}\n"));
    Ok(s)
}

/// The POSIX `sh` script that takes a Workspace's fence away: every jump to
/// its chain, then the chain, under the backend Docker uses. Anything
/// already gone is skipped; it exits 0. A `chain` that is not one of
/// `chain_name`'s gives a script that removes nothing and exits 1.
pub fn remove_script(chain: &str) -> String {
    let chain = match check_chain(chain) {
        Ok(chain) => chain,
        Err(e) => return format!("echo 'abundio: {}' >&2\nexit 1\n", e.replace('\'', "")),
    };
    let mut s = String::from("set -u\n");
    s.push_str(&format!("CHAIN={chain}\n"));
    // Only the backend Docker uses is touched: listing a chain with the
    // other one would make the kernel create that backend's tables.
    s.push_str(
        r#"if iptables -S DOCKER-USER >/dev/null 2>&1; then
  IPT=iptables
elif iptables-legacy -S DOCKER-USER >/dev/null 2>&1; then
  IPT=iptables-legacy
else
  echo removed
  exit 0
fi
for FROM in DOCKER-USER INPUT; do
  $IPT -S "$FROM" 2>/dev/null | grep -e "-j $CHAIN\$" | sed 's/^-A /-D /' | while read -r RULE; do
    $IPT $RULE || true
  done
done
$IPT -F "$CHAIN" 2>/dev/null || true
$IPT -X "$CHAIN" 2>/dev/null || true
echo removed
"#,
    );
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> FenceSpec {
        FenceSpec {
            chain: chain_name("3f2a9c1e-77b0-4c1d-9e2f-0123456789ab"),
            subnet: "172.22.0.0/16".into(),
            host_ips: vec!["192.168.5.2".into()],
            allowed_ports: vec![18765],
        }
    }

    #[test]
    fn chain_name_takes_twelve_letters_and_digits() {
        assert_eq!(chain_name("3f2a9c1e-77b0-4c1d-9e2f"), "ABUNDIO-3f2a9c1e77b0");
        assert_eq!(chain_name("ab"), "ABUNDIO-ab");
        let odd = chain_name("--- ;;");
        assert!(odd.starts_with(CHAIN_PREFIX) && odd.len() == CHAIN_PREFIX.len() + 12, "{odd}");
        assert_eq!(odd, chain_name("--- ;;"));
        assert_ne!(odd, chain_name("---"));
        assert!(check_chain(&odd).is_ok());
    }

    #[test]
    fn apply_contains_the_rules_in_order() {
        let s = apply_script(&spec()).unwrap();
        let pos = |needle: &str| s.find(needle).unwrap_or_else(|| panic!("missing {needle}\n{s}"));
        let closed = pos("-A \"$CHAIN\" -j REJECT\n");
        let established = pos("--ctstate ESTABLISHED,RELATED -j RETURN");
        let allow = pos("-d 192.168.5.2 -p tcp --dport 18765 -j ACCEPT");
        let reject_host = pos("-d 192.168.5.2 -j REJECT");
        let reject_172 = pos("-d 172.16.0.0/12 -j REJECT");
        let ret = pos("-A \"$CHAIN\" -j RETURN");
        let jump_fwd = pos("-I DOCKER-USER 1 -s \"$SUBNET\" -j \"$CHAIN\"");
        let jump_in = pos("-I INPUT 1 -s \"$SUBNET\" -j \"$CHAIN\"");
        let open = pos("-D \"$CHAIN\" 1");
        let done = pos("echo fenced");
        assert!(closed < established && established < allow && allow < reject_host);
        assert!(reject_host < reject_172 && reject_172 < ret && ret < jump_fwd && jump_fwd < jump_in);
        assert!(jump_in < open && open < done);
        assert!(s.trim_end().ends_with("echo fenced"));
        for range in BLOCKED_RANGES {
            assert!(s.contains(&format!("-d {range} -p tcp -j REJECT --reject-with tcp-reset")), "{range}");
        }
        assert!(s.contains("CHAIN=ABUNDIO-3f2a9c1e77b0\n"));
        assert!(s.contains("SUBNET=172.22.0.0/16\n"));
    }

    #[test]
    fn apply_picks_a_backend_or_exits_3() {
        let s = apply_script(&spec()).unwrap();
        assert!(s.contains("iptables -S DOCKER-USER"));
        assert!(s.contains("iptables-legacy -S DOCKER-USER"));
        assert!(s.contains(&format!("exit {EXIT_NO_BACKEND}")));
    }

    #[test]
    fn apply_is_idempotent_by_construction() {
        let s = apply_script(&spec()).unwrap();
        // The chain is flushed before it is filled, never only appended to.
        assert!(s.find("-F \"$CHAIN\"").unwrap() < s.find("-A \"$CHAIN\"").unwrap());
        // Each jump is checked before it is inserted.
        for from in ["DOCKER-USER", "INPUT"] {
            assert!(s.contains(&format!("$IPT -C {from} -s \"$SUBNET\" -j \"$CHAIN\" 2>/dev/null || $IPT -I {from} 1")));
            assert_eq!(s.matches(&format!("-I {from} ")).count(), 1);
        }
        // Same inputs, same script.
        assert_eq!(s, apply_script(&spec()).unwrap());
    }

    #[test]
    fn several_ips_and_ports_and_duplicates() {
        let mut sp = spec();
        sp.host_ips = vec!["172.17.0.1".into(), "192.168.5.2".into(), "172.17.0.1".into()];
        sp.allowed_ports = vec![1, 2, 2];
        let s = apply_script(&sp).unwrap();
        assert_eq!(s.matches("-j ACCEPT").count(), 4);
        assert_eq!(s.matches("-d 172.17.0.1 -j REJECT").count(), 1);
    }

    #[test]
    fn no_host_ips_still_blocks_private_ranges() {
        let mut sp = spec();
        sp.host_ips.clear();
        let s = apply_script(&sp).unwrap();
        assert!(!s.contains("ACCEPT"));
        assert!(s.contains("-d 10.0.0.0/8 -j REJECT"));
    }

    #[test]
    fn subnet_is_normalised_to_its_network() {
        assert_eq!(check_subnet("172.22.0.5/16").unwrap(), "172.22.0.0/16");
        assert_eq!(check_subnet("10.1.2.3/24").unwrap(), "10.1.2.0/24");
    }

    #[test]
    fn rejects_injection_and_nonsense() {
        let bad_subnets = [
            "172.22.0.0/16; rm -rf /",
            "172.22.0.0/16\nreboot",
            "$(id)/16",
            "172.22.0.0",
            "172.22.0.0/",
            "172.22.0.0/+16",
            "172.22.0.0/33",
            "172.22.0.0/0",
            "0172.22.0.0/16",
            " 172.22.0.0/16",
        ];
        for subnet in bad_subnets {
            let mut sp = spec();
            sp.subnet = subnet.into();
            assert!(apply_script(&sp).is_err(), "{subnet:?}");
        }
        for ip in ["192.168.5.2 -j ACCEPT", "`id`", "192.168.5.2;", "::1", "0.0.0.0", "255.255.255.255", "host.docker.internal"] {
            let mut sp = spec();
            sp.host_ips = vec![ip.into()];
            assert!(apply_script(&sp).is_err(), "{ip:?}");
        }
        for chain in ["ABUNDIO-", "ABUNDIO-a b", "ABUNDIO-x;id", "OTHER-abc", "ABUNDIO-0123456789abcdefghijk", "ABUNDIO-$(id)", "ABUNDIO-é"] {
            let mut sp = spec();
            sp.chain = chain.into();
            assert!(apply_script(&sp).is_err(), "{chain:?}");
            let rm = remove_script(chain);
            assert!(rm.ends_with("exit 1\n") && !rm.contains("CHAIN="), "{chain:?}");
        }
        let mut sp = spec();
        sp.allowed_ports = vec![0];
        assert!(apply_script(&sp).is_err());
    }

    #[test]
    fn the_longest_chain_fits_iptables() {
        let chain = format!("{CHAIN_PREFIX}{}", "a".repeat(20));
        assert_eq!(chain.len(), MAX_CHAIN_LEN);
        assert!(check_chain(&chain).is_ok());
    }

    #[test]
    fn remove_deletes_jumps_and_chain() {
        let s = remove_script("ABUNDIO-3f2a9c1e77b0");
        assert!(s.contains("CHAIN=ABUNDIO-3f2a9c1e77b0\n"));
        assert!(s.contains("IPT=iptables\n") && s.contains("IPT=iptables-legacy\n"));
        assert!(s.contains("for FROM in DOCKER-USER INPUT"));
        assert!(s.contains("sed 's/^-A /-D /'"));
        assert!(s.contains("$IPT -X \"$CHAIN\" 2>/dev/null || true"));
        assert!(!s.contains("set -e\n") && !s.contains("set -eu"));
    }

    /// `sh -n` parses both scripts without running them.
    #[cfg(unix)]
    #[test]
    fn scripts_are_valid_sh() {
        for script in [apply_script(&spec()).unwrap(), remove_script("ABUNDIO-abc"), remove_script("bad;chain")] {
            let out = std::process::Command::new("sh").arg("-n").arg("-c").arg(&script).output().unwrap();
            assert!(out.status.success(), "{}\n{script}", String::from_utf8_lossy(&out.stderr));
        }
    }
}
