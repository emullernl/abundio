//! The **Container firewall** (ADR-0077): which internet sites a Container
//! workspace's container may reach, and the **Host exceptions** its
//! **Network fence** opens.
//!
//! A [`Firewall`] is what the user set: the Host's default (Host settings)
//! or a Workspace's own (its container record). [`Firewall::effective`]
//! turns it into what the fence and the fence's DNS resolver enforce: the
//! domains with the Agents' sites and the ticked preset groups added, and
//! the IP ranges. Every rule is checked and written back in a canonical
//! form, so nothing a user typed reaches a script as typed.

use std::net::Ipv4Addr;

use serde::{Deserialize, Serialize};

/// How the firewall treats the internet.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FirewallMode {
    /// Everything (the default).
    #[default]
    Open,
    /// Everything except the block list: a convenience, since a program
    /// can still go around it (DNS over HTTPS, a fixed address).
    Block,
    /// Only the allow list, the Agents' sites and the ticked presets.
    Allow,
}

/// A Host port (`address: "host"`) or a local network address and port
/// opened to the container.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostException {
    /// `"host"`, or an IPv4 address.
    pub address: String,
    pub port: u16,
}

/// A Container firewall as the user set it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Firewall {
    #[serde(default)]
    pub mode: FirewallMode,
    /// Rules allowed in Allow list mode (kept while another mode is on).
    #[serde(default)]
    pub allow: Vec<String>,
    /// Rules blocked in Block list mode (kept while another mode is on).
    #[serde(default)]
    pub block: Vec<String>,
    /// Preset groups ticked for Allow list mode (`PRESETS` ids).
    #[serde(default)]
    pub presets: Vec<String>,
    #[serde(default)]
    pub exceptions: Vec<HostException>,
}

/// One checked rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum Rule {
    /// A domain and its subdomains, or (`exact`) that name only.
    Domain { name: String, exact: bool },
    /// An IPv4 range, as `a.b.c.d/n` with its network address.
    Range { cidr: String },
}

impl Rule {
    /// The rule as the user writes it.
    pub fn text(&self) -> String {
        match self {
            Rule::Domain { name, exact: true } => format!("={name}"),
            Rule::Domain { name, exact: false } => name.clone(),
            Rule::Range { cidr } => cidr.strip_suffix("/32").unwrap_or(cidr).to_string(),
        }
    }
}

/// Parse one rule: `github.com` (and subdomains), `*.github.com` (the
/// same), `=api.github.com` (that name only), `140.82.112.0/20` or
/// `140.82.112.3`. Leading `http(s)://`, a path and a port are dropped, so a
/// pasted URL works.
pub fn parse_rule(text: &str) -> Result<Rule, String> {
    let t = text.trim();
    if t.is_empty() {
        return Err("a rule cannot be empty".into());
    }
    if let Some(r) = parse_range(t) {
        return r.map(|cidr| Rule::Range { cidr });
    }
    let (exact, rest) = match t.strip_prefix('=') {
        Some(r) => (true, r),
        None => (false, t),
    };
    let rest = rest.strip_prefix("https://").or_else(|| rest.strip_prefix("http://")).unwrap_or(rest);
    let rest = rest.split(['/', '?', '#']).next().unwrap_or("");
    let rest = match rest.rsplit_once(':') {
        Some((h, p)) if !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()) => h,
        _ => rest,
    };
    let rest = rest.strip_prefix("*.").unwrap_or(rest);
    let name = rest.trim_end_matches('.').to_ascii_lowercase();
    check_domain(&name)?;
    Ok(Rule::Domain { name, exact })
}

/// `Some` when `t` looks like an address or range, with whether it is one.
fn parse_range(t: &str) -> Option<Result<String, String>> {
    let (addr, prefix) = match t.split_once('/') {
        Some((a, p)) => (a, Some(p)),
        None => (t, None),
    };
    if !addr.chars().all(|c| c.is_ascii_digit() || c == '.') || !addr.contains('.') {
        return None;
    }
    Some((|| {
        let ip: Ipv4Addr = addr.parse().map_err(|_| format!("{t} is not an IPv4 address or range"))?;
        let prefix: u32 = match prefix {
            None => 32,
            Some(p) if !p.is_empty() && p.len() <= 2 && p.chars().all(|c| c.is_ascii_digit()) => {
                p.parse().map_err(|_| format!("{t} has a bad prefix"))?
            }
            Some(_) => return Err(format!("{t} has a bad prefix")),
        };
        if !(1..=32).contains(&prefix) {
            return Err(format!("{t}: the prefix must be 1 to 32"));
        }
        let mask = if prefix == 32 { u32::MAX } else { u32::MAX << (32 - prefix) };
        Ok(format!("{}/{prefix}", Ipv4Addr::from(u32::from(ip) & mask)))
    })())
}

fn check_domain(name: &str) -> Result<(), String> {
    let bad = || format!("{name:?} is not a domain");
    if name.is_empty() || name.len() > 253 || !name.contains('.') {
        return Err(bad());
    }
    for label in name.split('.') {
        let ok = !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        if !ok {
            return Err(bad());
        }
    }
    Ok(())
}

fn parse_exception(e: &HostException) -> Result<HostException, String> {
    if e.port == 0 {
        return Err("a Host exception needs a port from 1 to 65535".into());
    }
    let address = e.address.trim().to_ascii_lowercase();
    if address == "host" {
        return Ok(HostException { address, port: e.port });
    }
    let ip: Ipv4Addr = address.parse().map_err(|_| format!("{address:?} is not \"host\" or an IPv4 address"))?;
    if ip.is_unspecified() || ip.is_broadcast() || ip.is_loopback() || ip.is_multicast() {
        return Err(format!("{ip} cannot be opened"));
    }
    Ok(HostException { address: ip.to_string(), port: e.port })
}

/// A preset group of sites the user can tick for Allow list mode.
pub struct Preset {
    pub id: &'static str,
    pub label: &'static str,
    pub domains: &'static [&'static str],
}

pub const PRESETS: &[Preset] = &[
    Preset {
        id: "github",
        label: "GitHub",
        domains: &["github.com", "githubusercontent.com", "githubassets.com", "ghcr.io"],
    },
    Preset { id: "npm", label: "npm", domains: &["npmjs.org", "npmjs.com", "yarnpkg.com", "nodejs.org"] },
    Preset { id: "pypi", label: "PyPI", domains: &["pypi.org", "pythonhosted.org", "python.org"] },
    Preset { id: "crates", label: "crates.io", domains: &["crates.io", "rust-lang.org", "rustup.rs"] },
    Preset {
        id: "apt",
        label: "Debian and Ubuntu packages",
        domains: &["debian.org", "ubuntu.com", "launchpad.net"],
    },
    Preset { id: "docker", label: "Docker Hub", domains: &["docker.io", "docker.com"] },
];

/// Each built-in Agent's own sites (its API, sign-in and installer), always allowed in
/// Allow list mode while the Agent is on. npm's registry is the Agents'
/// too: they are installed and updated from it.
pub fn agent_sites(agent: &str) -> &'static [&'static str] {
    match agent {
        "claude" => &["anthropic.com", "claude.ai", "claude.com"],
        "copilot" => &["github.com", "githubcopilot.com", "githubusercontent.com"],
        "gemini" | "agy" => &["googleapis.com", "google.com", "gstatic.com"],
        "codex" => &["openai.com", "chatgpt.com"],
        "opencode" => &["opencode.ai", "models.dev"],
        "qwen" => &["qwen.ai", "qwenlm.ai", "aliyuncs.com", "alibabacloud.com"],
        "kimi" => &["moonshot.ai", "moonshot.cn", "kimi.com"],
        "grok" => &["x.ai"],
        // Its installer gets uv from astral.sh, Python from GitHub and
        // Vibe itself from PyPI.
        "vibe" => &["mistral.ai", "astral.sh", "github.com", "githubusercontent.com", "pypi.org", "pythonhosted.org"],
        "lumo" => &["proton.me", "protondownload.com"],
        _ => &[],
    }
}

/// What every Agent needs whichever ones are on.
pub const ALWAYS_ALLOWED: &[&str] = &["registry.npmjs.org"];

/// What the fence and its resolver enforce.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Effective {
    pub mode: FirewallMode,
    /// Allow list mode: the domains that resolve (and open their IPs).
    pub allow_domains: Vec<Rule>,
    /// Allow list mode: IP ranges opened outright.
    pub allow_ranges: Vec<String>,
    /// Block list mode: the domains that do not resolve.
    pub block_domains: Vec<Rule>,
    /// Block list mode: IP ranges refused.
    pub block_ranges: Vec<String>,
    pub exceptions: Vec<HostException>,
}

impl Firewall {
    /// Every rule and exception checked; the first problem, if any.
    pub fn validate(&self) -> Result<(), String> {
        for r in self.allow.iter().chain(&self.block) {
            parse_rule(r)?;
        }
        for p in &self.presets {
            if !PRESETS.iter().any(|q| q.id == p) {
                return Err(format!("{p:?} is not a preset group"));
            }
        }
        for e in &self.exceptions {
            parse_exception(e)?;
        }
        Ok(())
    }

    /// The same firewall with every rule in its canonical form, duplicates
    /// dropped. Refuses one with a bad rule.
    pub fn normalized(&self) -> Result<Firewall, String> {
        self.validate()?;
        let canon = |list: &[String]| {
            let mut out: Vec<String> = Vec::new();
            for r in list {
                let t = parse_rule(r).expect("validated").text();
                if !out.contains(&t) {
                    out.push(t);
                }
            }
            out
        };
        let mut presets = self.presets.clone();
        presets.sort();
        presets.dedup();
        let mut exceptions: Vec<HostException> = Vec::new();
        for e in &self.exceptions {
            let e = parse_exception(e).expect("validated");
            if !exceptions.contains(&e) {
                exceptions.push(e);
            }
        }
        Ok(Firewall { mode: self.mode, allow: canon(&self.allow), block: canon(&self.block), presets, exceptions })
    }

    /// What is enforced, with `agents` the Agents switched on. Bad rules
    /// are left out (a stored firewall is validated when saved).
    pub fn effective(&self, agents: &[String]) -> Effective {
        let mut e = Effective { mode: self.mode, ..Default::default() };
        let push = |rule: Rule, domains: &mut Vec<Rule>, ranges: &mut Vec<String>| match rule {
            Rule::Range { cidr } => {
                if !ranges.contains(&cidr) {
                    ranges.push(cidr)
                }
            }
            d => {
                if !domains.contains(&d) {
                    domains.push(d)
                }
            }
        };
        let site = |d: &str| Rule::Domain { name: d.to_string(), exact: false };
        for r in self.allow.iter().filter_map(|r| parse_rule(r).ok()) {
            push(r, &mut e.allow_domains, &mut e.allow_ranges);
        }
        for p in PRESETS.iter().filter(|p| self.presets.iter().any(|id| id == p.id)) {
            for d in p.domains {
                push(site(d), &mut e.allow_domains, &mut e.allow_ranges);
            }
        }
        for a in agents {
            for d in agent_sites(a).iter().chain(ALWAYS_ALLOWED) {
                push(site(d), &mut e.allow_domains, &mut e.allow_ranges);
            }
        }
        if agents.is_empty() {
            for d in ALWAYS_ALLOWED {
                push(site(d), &mut e.allow_domains, &mut e.allow_ranges);
            }
        }
        // Abundio itself, or no hook (and so no Agent status) and no
        // `abundio` command gets out. Opens nothing else on the Host: the
        // fence decides on its addresses before it looks at opened ones.
        push(
            Rule::Domain { name: crate::container::HOOK_HOST.into(), exact: true },
            &mut e.allow_domains,
            &mut e.allow_ranges,
        );
        for r in self.block.iter().filter_map(|r| parse_rule(r).ok()) {
            push(r, &mut e.block_domains, &mut e.block_ranges);
        }
        e.exceptions = self.exceptions.iter().filter_map(|x| parse_exception(x).ok()).collect();
        e
    }
}

/// Whether `rule` covers the DNS name `name` (lower case, no trailing dot).
pub fn rule_matches(rule: &Rule, name: &str) -> bool {
    match rule {
        Rule::Domain { name: d, exact: true } => name == d,
        Rule::Domain { name: d, exact: false } => {
            name == d || (name.len() > d.len() && name.ends_with(d.as_str()) && name.as_bytes()[name.len() - d.len() - 1] == b'.')
        }
        Rule::Range { .. } => false,
    }
}

/// The resolver's answer for a looked-up name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Look it up; in Allow list mode also open the addresses it answers.
    Resolve,
    /// Answer that the name does not exist.
    Refuse,
}

impl Effective {
    /// What the resolver does with `name`.
    pub fn verdict(&self, name: &str) -> Verdict {
        let name = name.trim_end_matches('.').to_ascii_lowercase();
        match self.mode {
            FirewallMode::Open => Verdict::Resolve,
            FirewallMode::Block => {
                if self.block_domains.iter().any(|r| rule_matches(r, &name)) {
                    Verdict::Refuse
                } else {
                    Verdict::Resolve
                }
            }
            FirewallMode::Allow => {
                if self.allow_domains.iter().any(|r| rule_matches(r, &name)) {
                    Verdict::Resolve
                } else {
                    Verdict::Refuse
                }
            }
        }
    }

    /// Whether the fence needs the resolver: every mode but Open.
    pub fn needs_resolver(&self) -> bool {
        self.mode != FirewallMode::Open
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(name: &str) -> Rule {
        Rule::Domain { name: name.into(), exact: false }
    }

    #[test]
    fn rules_are_parsed_into_their_canonical_form() {
        assert_eq!(parse_rule("GitHub.com.").unwrap(), d("github.com"));
        assert_eq!(parse_rule("*.github.com").unwrap(), d("github.com"));
        assert_eq!(parse_rule("https://api.github.com:443/x?y").unwrap(), d("api.github.com"));
        assert_eq!(parse_rule("=api.github.com").unwrap(), Rule::Domain { name: "api.github.com".into(), exact: true });
        assert_eq!(parse_rule("140.82.112.3").unwrap(), Rule::Range { cidr: "140.82.112.3/32".into() });
        assert_eq!(parse_rule("140.82.113.9/20").unwrap(), Rule::Range { cidr: "140.82.112.0/20".into() });
        assert_eq!(parse_rule("140.82.112.3").unwrap().text(), "140.82.112.3");
        assert_eq!(parse_rule("=a.b").unwrap().text(), "=a.b");
    }

    #[test]
    fn bad_rules_are_refused() {
        for bad in ["", "localhost", "a..b", "-a.com", "a b.com", "a.com;id", "$(id).com", "1.2.3.4/0", "1.2.3.4/33", "1.2.3/8", "300.1.1.1", "1.2.3.4/x"] {
            assert!(parse_rule(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_domain_covers_its_subdomains_and_an_exact_one_only_itself() {
        assert!(rule_matches(&d("github.com"), "github.com"));
        assert!(rule_matches(&d("github.com"), "api.github.com"));
        assert!(!rule_matches(&d("github.com"), "evilgithub.com"));
        assert!(!rule_matches(&d("github.com"), "github.com.evil.io"));
        let exact = Rule::Domain { name: "github.com".into(), exact: true };
        assert!(rule_matches(&exact, "github.com"));
        assert!(!rule_matches(&exact, "api.github.com"));
    }

    #[test]
    fn allow_list_mode_always_resolves_abundios_own_name() {
        let f = Firewall { mode: FirewallMode::Allow, ..Default::default() };
        for agents in [vec![], vec!["claude".to_string()]] {
            let e = f.effective(&agents);
            assert_eq!(e.verdict("host.docker.internal"), Verdict::Resolve);
            assert_eq!(e.verdict("x.host.docker.internal"), Verdict::Refuse);
        }
    }

    #[test]
    fn vibes_install_sites_are_open_only_while_vibe_is_on() {
        let f = Firewall { mode: FirewallMode::Allow, ..Default::default() };
        let open = |agents: &[&str], name: &str| {
            let agents: Vec<String> = agents.iter().map(|a| a.to_string()).collect();
            f.effective(&agents).allow_domains.iter().any(|r| rule_matches(r, name))
        };
        // Every name its installer looked up (2026-12-13).
        for site in [
            "mistral.ai", "raw.githubusercontent.com", "astral.sh", "releases.astral.sh", "github.com",
            "release-assets.githubusercontent.com", "pypi.org", "files.pythonhosted.org",
        ] {
            assert!(open(&["claude", "vibe"], site), "{site}");
            assert!(!open(&["claude"], site), "{site}");
        }
    }

    #[test]
    fn lumos_sites_are_open_while_lumo_is_on() {
        let f = Firewall { mode: FirewallMode::Allow, ..Default::default() };
        let e = f.effective(&["lumo".to_string()]);
        for site in ["lumo.proton.me", "account.proton.me", "lumo.protondownload.com"] {
            assert_eq!(e.verdict(site), Verdict::Resolve, "{site}");
        }
        assert_eq!(f.effective(&[]).verdict("lumo.proton.me"), Verdict::Refuse);
    }

    #[test]
    fn allow_list_mode_adds_the_agents_sites_and_presets() {
        let fw = Firewall {
            mode: FirewallMode::Allow,
            allow: vec!["example.org".into(), "10.9.0.0/16".into()],
            presets: vec!["pypi".into()],
            ..Default::default()
        };
        let e = fw.effective(&["claude".into()]);
        assert_eq!(e.verdict("api.anthropic.com"), Verdict::Resolve);
        assert_eq!(e.verdict("files.pythonhosted.org."), Verdict::Resolve);
        assert_eq!(e.verdict("www.example.org"), Verdict::Resolve);
        assert_eq!(e.verdict("registry.npmjs.org"), Verdict::Resolve);
        assert_eq!(e.verdict("evil.io"), Verdict::Refuse);
        assert_eq!(e.verdict("api.openai.com"), Verdict::Refuse, "Codex is off");
        assert_eq!(e.allow_ranges, vec!["10.9.0.0/16".to_string()]);
    }

    #[test]
    fn block_list_mode_refuses_only_its_domains() {
        let fw = Firewall { mode: FirewallMode::Block, block: vec!["tiktok.com".into()], ..Default::default() };
        let e = fw.effective(&[]);
        assert_eq!(e.verdict("www.tiktok.com"), Verdict::Refuse);
        assert_eq!(e.verdict("github.com"), Verdict::Resolve);
        assert!(e.needs_resolver());
        assert!(!Firewall::default().effective(&[]).needs_resolver());
    }

    #[test]
    fn normalizing_drops_duplicates_and_checks_everything() {
        let fw = Firewall {
            allow: vec!["GitHub.com".into(), "*.github.com".into()],
            exceptions: vec![HostException { address: "HOST".into(), port: 5432 }],
            ..Default::default()
        };
        let n = fw.normalized().unwrap();
        assert_eq!(n.allow, vec!["github.com".to_string()]);
        assert_eq!(n.exceptions[0].address, "host");
        let bad = Firewall { presets: vec!["nope".into()], ..Default::default() };
        assert!(bad.normalized().is_err());
        for e in [("host", 0), ("127.0.0.1", 1), ("x", 1), ("0.0.0.0", 1)] {
            let fw = Firewall { exceptions: vec![HostException { address: e.0.into(), port: e.1 }], ..Default::default() };
            assert!(fw.validate().is_err(), "{e:?}");
        }
    }
}
