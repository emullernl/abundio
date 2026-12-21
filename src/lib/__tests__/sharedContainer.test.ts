// @vitest-environment jsdom
import { describe, expect, it } from "vitest";
import { containerPanelShown, containerTooltip } from "../containerInfo";
import { homeRemoved, sharedContainerTransition } from "../containerSync";
import { containerSpawnBlock } from "../containerUnavailable";
import {
	GROUP_COLORS,
	groupColor,
	impactLine,
	offersProfileContainer,
	otherMemberNames,
	restartImpact,
	runInChoices,
} from "../sharedContainer";
import type { ContainerInfo } from "../types";

function info(id: string, extra: Partial<ContainerInfo> = {}): ContainerInfo {
	return {
		workspaceId: id,
		enabled: true,
		phase: "ready",
		container: `abundio-${id}`,
		source: "default",
		image: null,
		newerImage: false,
		message: null,
		copySkills: true,
		forwards: [],
		ownerId: id,
		members: [id],
		groupKey: id,
		...extra,
	};
}

const ws = (id: string, profileId = "p") => ({
	id,
	name: id.toUpperCase(),
	profileId,
});

describe("runInChoices", () => {
	const infos = {
		a: info("a", { members: ["a", "b"] }),
		b: info("b", { ownerId: "a", members: ["a", "b"], groupKey: "a" }),
		c: info("c"),
		off: info("off", { enabled: false }),
		other: info("other"),
	};
	const all = [ws("a"), ws("b"), ws("c"), ws("off"), ws("other", "q")];

	it("lists the same Profile's Container workspaces that own their container", () => {
		expect(runInChoices("x", "p", all, infos).map((w) => w.id)).toEqual([
			"a",
			"c",
		]);
	});

	it("never offers itself, and an owner others share with joins nothing", () => {
		expect(runInChoices("c", "p", all, infos).map((w) => w.id)).toEqual(["a"]);
		expect(runInChoices("a", "p", all, infos)).toEqual([]);
	});

	it("a new Workspace (no id yet) sees every owner", () => {
		expect(runInChoices(null, "p", all, infos).map((w) => w.id)).toEqual([
			"a",
			"c",
		]);
	});
});

describe("groupColor", () => {
	it("is none for a container of its own", () => {
		expect(groupColor(info("a"))).toBeNull();
		expect(groupColor(undefined)).toBeNull();
	});

	it("is the same for every member and stable across a hand-over", () => {
		const a = info("a", { members: ["a", "b"], groupKey: "k1" });
		const b = info("b", { ownerId: "a", members: ["a", "b"], groupKey: "k1" });
		const afterHandOver = info("b", {
			ownerId: "b",
			members: ["b"],
			groupKey: "k1",
		});
		expect(groupColor(a)).toBe(groupColor(b));
		expect(GROUP_COLORS).toContain(groupColor(a));
		expect(groupColor({ ...afterHandOver, members: ["b", "c"] })).toBe(
			groupColor(a),
		);
	});
});

describe("restart impact", () => {
	it("lists each Workspace with live terminals here and its Agents", () => {
		const impact = restartImpact(["a", "b", "c"], { a: "api", b: "web" }, [
			{ workspaceId: "a", agent: "Claude Code" },
			{ workspaceId: "a", agent: null },
			{ workspaceId: "b", agent: null },
		]);
		expect(impact.map(impactLine)).toEqual([
			"api: 2 terminals (Claude Code)",
			"web: 1 terminal",
		]);
	});

	it("names the other members", () => {
		const b = info("b", { ownerId: "a", members: ["a", "b", "z"] });
		expect(otherMemberNames(b, { a: "api" })).toEqual([
			"api",
			"a workspace of another window",
		]);
		expect(containerTooltip(b, ["api"])).toContain("Shared with api");
	});
});

describe("a member that joined while the container ran", () => {
	const waiting = info("b", {
		ownerId: "a",
		members: ["a", "b"],
		needsRestart: true,
	});

	it("keeps its panes refused and shows the panel", () => {
		expect(containerSpawnBlock(waiting)).toMatch(/restart the container/);
		expect(containerPanelShown(waiting)).toBe(true);
		expect(containerSpawnBlock({ ...waiting, needsRestart: false })).toBeNull();
	});
});

describe("sharedContainerTransition", () => {
	const shared = (phase: ContainerInfo["phase"]) =>
		info("b", { ownerId: "a", members: ["a", "b"], phase });

	it("sees a shared container stop and run again", () => {
		expect(
			sharedContainerTransition(shared("ready"), shared("preparing")),
		).toBe("stopped");
		expect(
			sharedContainerTransition(shared("preparing"), shared("ready")),
		).toBe("running");
		expect(
			sharedContainerTransition(shared("ready"), shared("ready")),
		).toBeNull();
	});

	it("leaves a container of its own alone", () => {
		expect(
			sharedContainerTransition(info("a"), info("a", { phase: "stopped" })),
		).toBeNull();
	});
});

describe("homeRemoved", () => {
	it("is a Reset: the container had one and now has none", () => {
		expect(homeRemoved(info("a"), info("a", { container: null }))).toBe(true);
		expect(homeRemoved(info("a"), info("a"))).toBe(false);
		expect(homeRemoved(undefined, info("a", { container: null }))).toBe(false);
		expect(
			homeRemoved(info("a"), info("a", { enabled: false, container: null })),
		).toBe(false);
	});
});

describe("Run in and the Profile container (ADR-0086)", () => {
	const refs = [
		{ id: "a", name: "a", profileId: "p" },
		{ id: "b", name: "b", profileId: "p" },
	];

	it("never lists the Profile container by its owner", () => {
		const infos = {
			a: info("a", { profileContainer: true }),
			b: info("b"),
		};
		expect(runInChoices("x", "p", refs, infos).map((w) => w.id)).toEqual(["b"]);
	});

	it("offers it while the switch is on, except to an owner others share with", () => {
		expect(offersProfileContainer("a", false, info("a"))).toBe(false);
		expect(offersProfileContainer("a", true, undefined)).toBe(true);
		expect(offersProfileContainer("a", true, info("a"))).toBe(true);
		const owner = info("a", { members: ["a", "b"] });
		expect(offersProfileContainer("a", true, owner)).toBe(false);
		expect(
			offersProfileContainer(
				"a",
				true,
				info("a", { members: ["a", "b"], profileContainer: true }),
			),
		).toBe(true);
	});
});
