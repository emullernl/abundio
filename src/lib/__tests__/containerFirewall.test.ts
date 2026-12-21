import { describe, expect, it } from "vitest";
import {
	agentSites,
	allowBlocked,
	blockedWhen,
	normalizeRule,
	OPEN_FIREWALL,
	parseException,
	ruleCovers,
	withDefaults,
} from "../containerFirewall";

describe("Container firewall rules (ADR-0077)", () => {
	it("are written in their canonical form, like the Host's", () => {
		expect(normalizeRule("GitHub.com.")).toEqual({ rule: "github.com" });
		expect(normalizeRule("*.github.com")).toEqual({ rule: "github.com" });
		expect(normalizeRule("https://api.github.com:443/x?y")).toEqual({
			rule: "api.github.com",
		});
		expect(normalizeRule("=api.github.com")).toEqual({
			rule: "=api.github.com",
		});
		expect(normalizeRule("140.82.112.3")).toEqual({ rule: "140.82.112.3" });
		expect(normalizeRule("140.82.112.0/20")).toEqual({
			rule: "140.82.112.0/20",
		});
		for (const bad of [
			"",
			"localhost",
			"a..b",
			"-a.com",
			"1.2.3.4/0",
			"300.1.1.1",
		]) {
			expect(normalizeRule(bad)).toHaveProperty("error");
		}
	});

	it("cover a domain's subdomains, and =name only that name", () => {
		expect(ruleCovers("github.com", "api.github.com")).toBe(true);
		expect(ruleCovers("github.com", "evilgithub.com")).toBe(false);
		expect(ruleCovers("=github.com", "api.github.com")).toBe(false);
	});

	it("let a Blocked site be allowed in one click", () => {
		const allow = { ...OPEN_FIREWALL, mode: "allow" as const };
		expect(allowBlocked(allow, "pypi.org")?.allow).toEqual(["pypi.org"]);
		const block = {
			...OPEN_FIREWALL,
			mode: "block" as const,
			block: ["tiktok.com", "x.com"],
		};
		expect(allowBlocked(block, "www.tiktok.com")?.block).toEqual(["x.com"]);
		expect(allowBlocked(block, "github.com")).toBeNull();
		expect(allowBlocked(OPEN_FIREWALL, "a.com")).toBeNull();
	});

	it("always allow the agents' sites and npm", () => {
		expect(agentSites([])).toEqual(["registry.npmjs.org"]);
		expect(agentSites(["claude"])).toContain("anthropic.com");
	});

	it("allow Vibe's install sites only while Vibe is on", () => {
		const sites = [
			"mistral.ai",
			"astral.sh",
			"github.com",
			"githubusercontent.com",
			"pypi.org",
			"pythonhosted.org",
		];
		expect(agentSites(["claude", "vibe"])).toEqual(
			expect.arrayContaining(sites),
		);
		for (const s of sites) expect(agentSites(["claude"])).not.toContain(s);
	});

	it("take Host exceptions as host:port or address:port", () => {
		expect(parseException("host:5432")).toEqual({
			address: "host",
			port: 5432,
		});
		expect(parseException("192.168.1.20 : 6379")).toEqual({
			address: "192.168.1.20",
			port: 6379,
		});
		expect(parseException("host")).toHaveProperty("error");
		expect(parseException("host:70000")).toHaveProperty("error");
		expect(parseException("db.local:5432")).toHaveProperty("error");
	});

	it("fill in what an older Host left out, and say when a site was blocked", () => {
		expect(withDefaults(undefined)).toEqual(OPEN_FIREWALL);
		expect(blockedWhen({ name: "a", count: 3, last: 100 }, 220)).toBe(
			"3 times, 2 min ago",
		);
		expect(blockedWhen({ name: "a", count: 1, last: 100 }, 110)).toBe(
			"once, just now",
		);
	});
});
