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
//! 1. replies to a connection opened from outside the network (`--ctdir
//!    REPLY`), and packets of a connection accepted under the fence's current
//!    generation (its connmark): `RETURN`. A rules change bumps the
//!    generation, so every open connection is checked again and the ones the
//!    new rules refuse are cut (ADR-0077);
//! 2. TCP to each Host address on each allowed port, and each **Host
//!    exception**: accept (`ABUNDIOAC-<id>`, which marks the connection);
//! 3. with the **Container firewall** in Block or Allow list mode: the fence
//!    resolver (UDP and TCP, on the network's gateway) accepted, and DNS
//!    over TLS (853) refused; port 53 is sent to the resolver by a DNAT in
//!    `nat PREROUTING`;
//! 4. anything else to a Host address, to any address of the engine's own
//!    (`addrtype LOCAL`: a Linux Host's public one), or to a private,
//!    link-local or carrier-grade NAT range: `REJECT` (TCP with a reset, so a blocked
//!    connection fails at once instead of timing out);
//! 5. the internet: Open, `RETURN`; Block list, its ranges refused, then
//!    `RETURN`; Allow list, its ranges and the addresses the resolver opened
//!    (`ABUNDIOOK-<id>`) accepted, anything else refused.
//!
//! Before both jumps, a packet that comes in from the network's bridge with
//! a source outside its subnet is dropped: the jumps match by source, so a
//! forged one (from anything holding `NET_RAW`, such as an image build's
//! `RUN` step) would otherwise pass every rule.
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
    /// The Container firewall in force.
    pub firewall: crate::container_firewall::Effective,
    /// The network's gateway, where the fence resolver answers; needed in
    /// Block and Allow list modes.
    pub gateway: Option<String>,
    pub resolver_port: u16,
    /// The network's gateway address, which finds its bridge for the
    /// forged-source rule.
    pub bridge_gateway: String,
    /// 1 to 255; a new one cuts every connection the rules no longer allow.
    pub generation: u8,
}

/// The connmark bits the fence's generation lives in.
const MARK_MASK: &str = "0x00ff0000";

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
    ok: String,
    accept: String,
    subnet: String,
    host_ips: Vec<String>,
    ports: Vec<u16>,
    /// LAN exceptions: address, port.
    lan: Vec<(String, u16)>,
    /// Host exception ports.
    host_ports: Vec<u16>,
    gateway: Option<String>,
    resolver_port: u16,
    bridge_gateway: String,
    mode: crate::container_firewall::FirewallMode,
    ranges: Vec<String>,
    mark: String,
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
    use crate::container_firewall::FirewallMode;
    let fw = &spec.firewall;
    let mut lan = Vec::new();
    let mut host_ports = Vec::new();
    for e in &fw.exceptions {
        if e.port == 0 {
            return Err(invalid("a Host exception needs a port"));
        }
        if e.address == "host" {
            host_ports.push(e.port);
        } else {
            let ip = check_ipv4(&e.address)?;
            lan.push((ip.to_string(), e.port));
        }
    }
    // Open mode sends DNS to the resolver too when the container asks its
    // gateway (one made with `--dns`), so a later mode needs no new container.
    let gateway = match (fw.mode, &spec.gateway) {
        (_, Some(g)) => Some(check_ipv4(g)?.to_string()),
        (FirewallMode::Open, None) => None,
        (_, None) => return Err(invalid("the resolver's address is missing")),
    };
    if gateway.is_some() && spec.resolver_port == 0 {
        return Err(invalid("the resolver's port is missing"));
    }
    let ranges = match fw.mode {
        FirewallMode::Open => Vec::new(),
        FirewallMode::Block => fw.block_ranges.clone(),
        FirewallMode::Allow => fw.allow_ranges.clone(),
    };
    let ranges = ranges.iter().map(|r| check_range(r)).collect::<Result<Vec<_>, _>>()?;
    if spec.generation == 0 {
        return Err(invalid("the generation must be 1 to 255"));
    }
    let id = &chain[CHAIN_PREFIX.len()..];
    Ok(Checked {
        ok: format!("ABUNDIOOK-{id}"),
        accept: format!("ABUNDIOAC-{id}"),
        chain,
        subnet,
        host_ips,
        ports,
        lan,
        host_ports,
        gateway,
        resolver_port: spec.resolver_port,
        bridge_gateway: check_ipv4(&spec.bridge_gateway)?.to_string(),
        mode: fw.mode,
        ranges,
        mark: format!("0x{:08x}/{MARK_MASK}", u32::from(spec.generation) << 16),
    })
}

/// An IPv4 range `a.b.c.d/n` (1 to 32), written back as its network.
fn check_range(text: &str) -> Result<String, String> {
    let (addr, prefix) = text.split_once('/').ok_or_else(|| invalid("a range must be a.b.c.d/n"))?;
    let addr = check_ipv4(addr)?;
    if prefix.is_empty() || prefix.len() > 2 || !prefix.chars().all(|c| c.is_ascii_digit()) {
        return Err(invalid("a range's prefix must be a number"));
    }
    let prefix: u32 = prefix.parse().map_err(|_| invalid("a range's prefix must be a number"))?;
    if !(1..=32).contains(&prefix) {
        return Err(invalid("a range's prefix must be 1 to 32"));
    }
    let mask = if prefix == 32 { u32::MAX } else { u32::MAX << (32 - prefix) };
    Ok(format!("{}/{prefix}", Ipv4Addr::from(u32::from(addr) & mask)))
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
    use crate::container_firewall::FirewallMode;
    let c = check(spec)?;
    let (chain, subnet) = (&c.chain, &c.subnet);
    let mut s = String::from("set -eu\n");
    s.push_str(PICK_BACKEND);
    s.push_str(&format!("CHAIN={chain}\nOK={}\nACC={}\nSUBNET={subnet}\n", c.ok, c.accept));
    // (Re)make the chain, closed while it is rebuilt.
    s.push_str("$IPT -N \"$CHAIN\" 2>/dev/null || true\n");
    s.push_str("$IPT -F \"$CHAIN\"\n");
    s.push_str("$IPT -A \"$CHAIN\" -j REJECT\n");
    // Accepting marks the connection with this generation.
    s.push_str("$IPT -N \"$ACC\" 2>/dev/null || true\n");
    s.push_str("$IPT -F \"$ACC\"\n");
    s.push_str(&format!("$IPT -A \"$ACC\" -j CONNMARK --set-xmark {}\n", c.mark));
    s.push_str("$IPT -A \"$ACC\" -j ACCEPT\n");
    // The resolver's opened addresses: kept, never flushed here.
    s.push_str("$IPT -N \"$OK\" 2>/dev/null || true\n");
    // Replies to a connection something outside the network opened (the
    // Host or the LAN reaching into the container): the container did not
    // start it, so no rule of its own applies.
    s.push_str("$IPT -A \"$CHAIN\" -m conntrack --ctstate ESTABLISHED,RELATED --ctdir REPLY -j RETURN\n");
    s.push_str(&format!(
        "$IPT -A \"$CHAIN\" -m conntrack --ctstate ESTABLISHED,RELATED -m connmark --mark {} -j RETURN\n",
        c.mark
    ));
    for ip in &c.host_ips {
        for port in c.ports.iter().chain(&c.host_ports) {
            s.push_str(&format!("$IPT -A \"$CHAIN\" -d {ip} -p tcp --dport {port} -j \"$ACC\"\n"));
        }
    }
    for (ip, port) in &c.lan {
        s.push_str(&format!("$IPT -A \"$CHAIN\" -d {ip} -p tcp --dport {port} -j \"$ACC\"\n"));
    }
    if let Some(gw) = &c.gateway {
        for proto in ["udp", "tcp"] {
            s.push_str(&format!("$IPT -A \"$CHAIN\" -d {gw} -p {proto} --dport {} -j \"$ACC\"\n", c.resolver_port));
        }
        s.push_str("$IPT -A \"$CHAIN\" -p tcp --dport 853 -j REJECT --reject-with tcp-reset\n");
        s.push_str("$IPT -A \"$CHAIN\" -p udp --dport 853 -j REJECT\n");
    }
    let blocked = c.host_ips.iter().map(String::as_str).chain(BLOCKED_RANGES.iter().copied());
    for dest in blocked {
        s.push_str(&format!("$IPT -A \"$CHAIN\" -d {dest} -p tcp -j REJECT --reject-with tcp-reset\n"));
        s.push_str(&format!("$IPT -A \"$CHAIN\" -d {dest} -j REJECT\n"));
    }
    // Every other address of the engine's own: a Host's public address on
    // native Linux is no private range, and its services would answer.
    s.push_str("$IPT -A \"$CHAIN\" -m addrtype --dst-type LOCAL -p tcp -j REJECT --reject-with tcp-reset\n");
    s.push_str("$IPT -A \"$CHAIN\" -m addrtype --dst-type LOCAL -j REJECT\n");
    match c.mode {
        FirewallMode::Open => s.push_str("$IPT -A \"$CHAIN\" -j RETURN\n"),
        FirewallMode::Block => {
            for r in &c.ranges {
                s.push_str(&format!("$IPT -A \"$CHAIN\" -d {r} -p tcp -j REJECT --reject-with tcp-reset\n"));
                s.push_str(&format!("$IPT -A \"$CHAIN\" -d {r} -j REJECT\n"));
            }
            s.push_str("$IPT -A \"$CHAIN\" -j RETURN\n");
        }
        FirewallMode::Allow => {
            for r in &c.ranges {
                s.push_str(&format!("$IPT -A \"$CHAIN\" -d {r} -j \"$ACC\"\n"));
            }
            s.push_str("$IPT -A \"$CHAIN\" -j \"$OK\"\n");
            s.push_str("$IPT -A \"$CHAIN\" -p tcp -j REJECT --reject-with tcp-reset\n");
            s.push_str("$IPT -A \"$CHAIN\" -j REJECT\n");
        }
    }
    // Jump to it once from each place, and drop forged sources from the
    // network's bridge (the interface holding its gateway address).
    s.push_str(&format!("BRGW={}\n", c.bridge_gateway));
    s.push_str(FIND_BRIDGE);
    for from in ["DOCKER-USER", "INPUT"] {
        s.push_str(&format!(
            "$IPT -C {from} -s \"$SUBNET\" -j \"$CHAIN\" 2>/dev/null || $IPT -I {from} 1 -s \"$SUBNET\" -j \"$CHAIN\"\n"
        ));
        s.push_str(&format!(
            "$IPT -C {from} -i \"$BR\" ! -s \"$SUBNET\" -j DROP 2>/dev/null || $IPT -I {from} 1 -i \"$BR\" ! -s \"$SUBNET\" -j DROP\n"
        ));
    }
    // DNS to the resolver, in Block and Allow list modes only.
    s.push_str(DROP_DNAT);
    if let Some(gw) = &c.gateway {
        for proto in ["udp", "tcp"] {
            s.push_str(&format!(
                "$IPT -t nat -I PREROUTING 1 -s \"$SUBNET\" -p {proto} --dport 53 -j DNAT --to-destination {gw}:{}\n",
                c.resolver_port
            ));
        }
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
pub fn remove_script(chain: &str, subnet: Option<&str>) -> String {
    let chain = match check_chain(chain) {
        Ok(chain) => chain,
        Err(e) => return format!("echo 'abundio: {}' >&2\nexit 1\n", e.replace('\'', "")),
    };
    let subnet = subnet.and_then(|s| check_subnet(s).ok());
    let id = &chain[CHAIN_PREFIX.len()..];
    let mut s = String::from("set -u\n");
    s.push_str(&format!("CHAIN={chain}\nOK=ABUNDIOOK-{id}\nACC=ABUNDIOAC-{id}\n"));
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
$IPT -F "$OK" 2>/dev/null || true
$IPT -X "$OK" 2>/dev/null || true
$IPT -F "$ACC" 2>/dev/null || true
$IPT -X "$ACC" 2>/dev/null || true
"#,
    );
    if let Some(subnet) = subnet {
        s.push_str(&format!("SUBNET={subnet}\n"));
        s.push_str(DROP_DNAT);
        s.push_str(DROP_SPOOF);
    }
    s.push_str("echo removed\n");
    s
}

/// Finds `$BR`, the interface holding `$BRGW`, or fails.
const FIND_BRIDGE: &str = r#"BR=$(ip -o -4 addr show 2>/dev/null | awk -v a="inet $BRGW/" 'index($0, a) { print $2; exit }')
case "$BR" in
  ""|*[!A-Za-z0-9_.-]*) echo "abundio: cannot find the bridge of the network with gateway $BRGW" >&2; exit 1 ;;
esac
"#;

/// Delete every forged-source drop of `$SUBNET`.
const DROP_SPOOF: &str = r#"for FROM in DOCKER-USER INPUT; do
  $IPT -S "$FROM" 2>/dev/null | grep -e "! -s $SUBNET " | grep -e "-j DROP\$" | sed 's/^-A /-D /' | while read -r RULE; do
    $IPT $RULE || true
  done
done
"#;

/// Delete every DNS redirect of `$SUBNET` (`nat PREROUTING`).
const DROP_DNAT: &str = r#"$IPT -t nat -S PREROUTING 2>/dev/null | grep -e "-s $SUBNET " | grep -e "--dport 53 " | grep -e "-j DNAT" | sed 's/^-A /-D /' | while read -r RULE; do
  $IPT -t nat $RULE || true
done
"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> FenceSpec {
        FenceSpec {
            chain: chain_name("3f2a9c1e-77b0-4c1d-9e2f-0123456789ab"),
            subnet: "172.22.0.0/16".into(),
            host_ips: vec!["192.168.5.2".into()],
            allowed_ports: vec![18765],
            firewall: Default::default(),
            gateway: None,
            resolver_port: 0,
            bridge_gateway: "172.22.0.1".into(),
            generation: 7,
        }
    }

    /// A Host's public address is no private range: the engine's own
    /// addresses are refused in every mode, after what is allowed.
    #[test]
    fn the_engines_own_addresses_are_refused_in_every_mode() {
        for sp in [spec(), allow_spec()] {
            let s = apply_script(&sp).unwrap();
            let pos = |needle: &str| s.find(needle).unwrap_or_else(|| panic!("missing {needle}\n{s}"));
            let local = pos("-m addrtype --dst-type LOCAL -p tcp -j REJECT --reject-with tcp-reset");
            assert!(pos("-m addrtype --dst-type LOCAL -j REJECT\n") > local);
            assert!(pos("--dport 18765 -j \"$ACC\"") < local, "the listener is accepted first");
            let last = s.rfind("-A \"$CHAIN\" -j RETURN").or_else(|| s.rfind("-A \"$CHAIN\" -j \"$OK\"")).unwrap();
            assert!(local < last);
        }
    }

    #[test]
    fn a_forged_source_from_the_networks_bridge_is_dropped() {
        let s = apply_script(&spec()).unwrap();
        let pos = |needle: &str| s.find(needle).unwrap_or_else(|| panic!("missing {needle}\n{s}"));
        let find = pos("BRGW=172.22.0.1\n");
        for from in ["DOCKER-USER", "INPUT"] {
            let drop = pos(&format!("$IPT -I {from} 1 -i \"$BR\" ! -s \"$SUBNET\" -j DROP"));
            assert!(find < drop && drop < pos("echo fenced"));
        }
        assert!(s.contains("cannot find the bridge"), "no bridge found: it fails closed");
        let mut sp = spec();
        sp.bridge_gateway = "172.22.0.1; reboot".into();
        assert!(apply_script(&sp).is_err());
        let r = remove_script(&spec().chain, Some("172.22.0.0/16"));
        assert!(r.contains("grep -e \"! -s $SUBNET \""), "{r}");
    }

    /// The bridge lookup, run in a real `sh`.
    #[test]
    #[cfg(unix)]
    fn the_bridge_is_the_interface_holding_the_gateway() {
        let addrs = "1: lo    inet 127.0.0.1/8 scope host lo\n7: br-0a1b2c3d4e5f    inet 172.22.0.1/16 brd 172.22.255.255 scope global br-0a1b2c3d4e5f\n9: br-ffff    inet 172.22.0.10/16 scope global br-ffff\n";
        let run = |gw: &str, listing: &str| {
            let script = format!("ip() {{ printf '%s' '{listing}'; }}\nBRGW={gw}\n{FIND_BRIDGE}echo \"$BR\"\n");
            std::process::Command::new("sh").arg("-c").arg(script).output().unwrap()
        };
        let out = run("172.22.0.1", addrs);
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "br-0a1b2c3d4e5f");
        let out = run("172.22.0.2", addrs);
        assert!(!out.status.success(), "no interface holds it");
        let out = run("172.22.0.1", "7: br;x    inet 172.22.0.1/16 scope global br;x\n");
        assert!(!out.status.success(), "an odd name is refused");
    }

    fn allow_spec() -> FenceSpec {
        use crate::container_firewall::{Firewall, FirewallMode, HostException};
        let fw = Firewall {
            mode: FirewallMode::Allow,
            allow: vec!["github.com".into(), "140.82.112.0/20".into()],
            exceptions: vec![
                HostException { address: "host".into(), port: 5432 },
                HostException { address: "192.168.1.20".into(), port: 6379 },
            ],
            ..Default::default()
        };
        FenceSpec { firewall: fw.effective(&[]), gateway: Some("172.22.0.1".into()), resolver_port: 53853, ..spec() }
    }

    #[test]
    fn allow_list_mode_sends_dns_to_the_resolver_and_accepts_only_what_it_opened() {
        let s = apply_script(&allow_spec()).unwrap();
        let pos = |needle: &str| s.find(needle).unwrap_or_else(|| panic!("missing {needle}\n{s}"));
        let reply = pos("--ctstate ESTABLISHED,RELATED --ctdir REPLY -j RETURN");
        let est = pos("--ctstate ESTABLISHED,RELATED -m connmark --mark 0x00070000/0x00ff0000 -j RETURN");
        assert!(reply < est, "replies to inbound connections pass");
        let pg = pos("-d 192.168.5.2 -p tcp --dport 5432 -j \"$ACC\"");
        let lan = pos("-d 192.168.1.20 -p tcp --dport 6379 -j \"$ACC\"");
        let dns = pos("-d 172.22.0.1 -p udp --dport 53853 -j \"$ACC\"");
        let dot = pos("--dport 853 -j REJECT --reject-with tcp-reset");
        let private = pos("-d 192.168.0.0/16 -j REJECT");
        let range = pos("-d 140.82.112.0/20 -j \"$ACC\"");
        let ok = pos("-A \"$CHAIN\" -j \"$OK\"");
        let last = pos("-A \"$CHAIN\" -j REJECT\nBRGW=");
        assert!(est < pg && pg < lan && lan < dns && dns < dot && dot < private && private < range && range < ok && ok < last);
        assert!(s.contains("-j CONNMARK --set-xmark 0x00070000/0x00ff0000"));
        assert!(s.contains("-t nat -I PREROUTING 1 -s \"$SUBNET\" -p udp --dport 53 -j DNAT --to-destination 172.22.0.1:53853"));
        assert!(!s.contains("$IPT -F \"$OK\""), "opened addresses survive a rebuild");
        assert!(!s.contains("-j RETURN\nBRGW="), "nothing else reaches the internet");
    }

    #[test]
    fn open_mode_needs_no_resolver_and_drops_any_redirect() {
        let s = apply_script(&spec()).unwrap();
        assert!(!s.contains("DNAT --to-destination"));
        assert!(s.contains("grep -e \"-j DNAT\""), "an earlier redirect is removed");
        let mut sp = spec();
        sp.gateway = Some("172.22.0.1".into());
        sp.resolver_port = 53853;
        let s = apply_script(&sp).unwrap();
        assert!(s.contains("DNAT --to-destination 172.22.0.1:53853"), "a container asking its gateway still gets answers");
        assert!(s.contains("-A \"$CHAIN\" -j RETURN"), "and reaches everything");
        let mut sp = allow_spec();
        sp.gateway = None;
        assert!(apply_script(&sp).is_err(), "Allow list mode without a resolver is refused");
        let mut sp = spec();
        sp.generation = 0;
        assert!(apply_script(&sp).is_err());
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
        let established = pos("--ctstate ESTABLISHED,RELATED -m connmark");
        let allow = pos("-d 192.168.5.2 -p tcp --dport 18765 -j \"$ACC\"");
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
            assert!(s.contains(&format!("$IPT -C {from} -i \"$BR\" ! -s \"$SUBNET\" -j DROP 2>/dev/null || $IPT -I {from} 1")));
            assert_eq!(s.matches(&format!("-I {from} ")).count(), 2, "one jump, one forged-source drop");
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
        assert_eq!(s.matches("-j \"$ACC\"").count(), 4);
        assert_eq!(s.matches("-d 172.17.0.1 -j REJECT").count(), 1);
    }

    #[test]
    fn no_host_ips_still_blocks_private_ranges() {
        let mut sp = spec();
        sp.host_ips.clear();
        let s = apply_script(&sp).unwrap();
        assert!(!s.contains("-j \"$ACC\""));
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
            let rm = remove_script(chain, None);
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
        let s = remove_script("ABUNDIO-3f2a9c1e77b0", None);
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
        for script in [apply_script(&spec()).unwrap(), apply_script(&allow_spec()).unwrap(), remove_script("ABUNDIO-abc", Some("172.22.0.0/16")), remove_script("bad;chain", None)] {
            let out = std::process::Command::new("sh").arg("-n").arg("-c").arg(&script).output().unwrap();
            assert!(out.status.success(), "{}\n{script}", String::from_utf8_lossy(&out.stderr));
        }
    }
}
