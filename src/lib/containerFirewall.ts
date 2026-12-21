/**
 * Pure helpers for the **Container firewall** (ADR-0077) and **Port
 * forward** choices. The Host checks every rule again (`container_firewall.rs`);
 * the checks here only give quick feedback while typing.
 */
import type { BlockedSite, Firewall, FirewallMode, PortPolicy } from "./types";

/** A firewall with nothing set: Open. */
export const OPEN_FIREWALL: Firewall = {
	mode: "open",
	allow: [],
	block: [],
	presets: [],
	exceptions: [],
};

/** A firewall as received, every list present (an older Host may omit). */
export function withDefaults(
	f: Partial<Firewall> | null | undefined,
): Firewall {
	return {
		mode: f?.mode ?? "open",
		allow: f?.allow ?? [],
		block: f?.block ?? [],
		presets: f?.presets ?? [],
		exceptions: f?.exceptions ?? [],
	};
}

export const MODES: { value: FirewallMode; label: string; hint: string }[] = [
	{
		value: "open",
		label: "Open",
		hint: "The container reaches any site on the internet.",
	},
	{
		value: "block",
		label: "Block list",
		hint: "Every site except the ones you list. A program can still get around it (with DNS over HTTPS or a fixed address), so use Allow list to keep a container in.",
	},
	{
		value: "allow",
		label: "Allow list",
		hint: "Only the sites you list, the agents' own sites and the groups you tick.",
	},
];

/** The preset groups, as `container_firewall.rs`'s `PRESETS`. */
export const PRESETS: { id: string; label: string; domains: string[] }[] = [
	{
		id: "github",
		label: "GitHub",
		domains: [
			"github.com",
			"githubusercontent.com",
			"githubassets.com",
			"ghcr.io",
		],
	},
	{
		id: "npm",
		label: "npm",
		domains: ["npmjs.org", "npmjs.com", "yarnpkg.com", "nodejs.org"],
	},
	{
		id: "pypi",
		label: "PyPI",
		domains: ["pypi.org", "pythonhosted.org", "python.org"],
	},
	{
		id: "crates",
		label: "crates.io",
		domains: ["crates.io", "rust-lang.org", "rustup.rs"],
	},
	{
		id: "apt",
		label: "Debian and Ubuntu packages",
		domains: ["debian.org", "ubuntu.com", "launchpad.net"],
	},
	{ id: "docker", label: "Docker Hub", domains: ["docker.io", "docker.com"] },
];

/** Each Agent's own sites, as `container_firewall.rs`'s `agent_sites`. */
export const AGENT_SITES: Record<string, string[]> = {
	claude: ["anthropic.com", "claude.ai", "claude.com"],
	copilot: ["github.com", "githubcopilot.com", "githubusercontent.com"],
	gemini: ["googleapis.com", "google.com", "gstatic.com"],
	agy: ["googleapis.com", "google.com", "gstatic.com"],
	codex: ["openai.com", "chatgpt.com"],
	opencode: ["opencode.ai", "models.dev"],
	qwen: ["qwen.ai", "qwenlm.ai", "aliyuncs.com", "alibabacloud.com"],
	kimi: ["moonshot.ai", "moonshot.cn", "kimi.com"],
	grok: ["x.ai"],
	vibe: [
		"mistral.ai",
		"astral.sh",
		"github.com",
		"githubusercontent.com",
		"pypi.org",
		"pythonhosted.org",
	],
	lumo: ["proton.me", "protondownload.com"],
};

/** The sites always allowed in Allow list mode for these Agents. */
export function agentSites(agents: string[]): string[] {
	const out = new Set<string>(["registry.npmjs.org"]);
	for (const a of agents) for (const d of AGENT_SITES[a] ?? []) out.add(d);
	return [...out];
}

const LABEL = /^[a-z0-9_](?:[a-z0-9_-]{0,61}[a-z0-9_])?$/;

/**
 * A rule as typed, in its canonical form, or why it is not one. Mirrors
 * `parse_rule`: a pasted URL keeps only its host, `*.` is dropped, `=name`
 * is that name only, an address or range is `a.b.c.d[/n]`.
 */
export function normalizeRule(
	text: string,
): { rule: string } | { error: string } {
	let t = text.trim();
	if (!t) return { error: "Type a site, like github.com, or an address." };
	if (/^[0-9./]+$/.test(t) && t.includes(".")) {
		const [addr, prefix, extra] = t.split("/");
		const parts = addr.split(".");
		const ok =
			extra === undefined &&
			parts.length === 4 &&
			parts.every((p) => /^\d{1,3}$/.test(p) && Number(p) <= 255) &&
			(prefix === undefined ||
				(/^\d{1,2}$/.test(prefix) &&
					Number(prefix) >= 1 &&
					Number(prefix) <= 32));
		if (!ok) return { error: `${t} is not an address or range.` };
		return { rule: prefix === undefined || prefix === "32" ? addr : t };
	}
	const exact = t.startsWith("=");
	if (exact) t = t.slice(1);
	t = t.replace(/^https?:\/\//i, "").split(/[/?#]/)[0];
	t = t.replace(/:\d+$/, "").replace(/^\*\./, "").replace(/\.$/, "");
	const name = t.toLowerCase();
	const labels = name.split(".");
	if (
		name.length > 253 ||
		labels.length < 2 ||
		!labels.every((l) => LABEL.test(l))
	) {
		return { error: `${text.trim()} is not a site name.` };
	}
	return { rule: exact ? `=${name}` : name };
}

/** `list` with `rule` added once. */
export function addRule(list: string[], rule: string): string[] {
	return list.includes(rule) ? list : [...list, rule];
}

/** Whether a rule covers the site name `name` (a domain covers its
 *  subdomains, `=name` only itself). */
export function ruleCovers(rule: string, name: string): boolean {
	const n = name.toLowerCase().replace(/\.$/, "");
	if (rule.startsWith("=")) return n === rule.slice(1);
	return n === rule || n.endsWith(`.${rule}`);
}

/**
 * What one click on a Blocked site does: in Allow list mode it adds the site
 * to the allow list; in Block list mode it takes the rules that block it off
 * the block list. `null` when the site is not blocked by the rules now.
 */
export function allowBlocked(
	firewall: Firewall,
	name: string,
): Firewall | null {
	if (firewall.mode === "allow") {
		return { ...firewall, allow: addRule(firewall.allow, name) };
	}
	if (firewall.mode === "block") {
		const block = firewall.block.filter((r) => !ruleCovers(r, name));
		return block.length === firewall.block.length
			? null
			: { ...firewall, block };
	}
	return null;
}

/** "3 times, 2 minutes ago". */
export function blockedWhen(site: BlockedSite, nowSecs: number): string {
	const times = site.count === 1 ? "once" : `${site.count} times`;
	const ago = Math.max(0, nowSecs - site.last);
	const when =
		ago < 60
			? "just now"
			: ago < 3600
				? `${Math.floor(ago / 60)} min ago`
				: ago < 86400
					? `${Math.floor(ago / 3600)} h ago`
					: `${Math.floor(ago / 86400)} d ago`;
	return `${times}, ${when}`;
}

/** A Host exception as typed: `host:5432` or `192.168.1.20:6379`. */
export function parseException(
	text: string,
): { address: string; port: number } | { error: string } {
	const m = /^\s*([^\s:]+)\s*:\s*(\d{1,5})\s*$/.exec(text);
	if (!m) return { error: "Write host:5432, or an address and port." };
	const port = Number(m[2]);
	if (port < 1 || port > 65535) return { error: "A port is 1 to 65535." };
	const address = m[1].toLowerCase();
	if (address === "host" || address === "this-computer") {
		return { address: "host", port };
	}
	const parts = address.split(".");
	const ok =
		parts.length === 4 &&
		parts.every((p) => /^\d{1,3}$/.test(p) && Number(p) <= 255);
	if (!ok) return { error: `${m[1]} is not "host" or an address.` };
	return { address, port };
}

export const PORT_POLICIES: {
	value: PortPolicy;
	label: string;
	hint: string;
}[] = [
	{
		value: "forward",
		label: "Forward automatically",
		hint: "Every new port is reachable here at once.",
	},
	{
		value: "ask",
		label: "Ask me",
		hint: "A new port waits until you choose Forward.",
	},
	{
		value: "never",
		label: "Never",
		hint: "New ports stay closed until you switch them on.",
	},
];
