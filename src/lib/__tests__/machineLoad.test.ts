import { describe, expect, it } from "vitest";
import type { HostLink } from "../../stores/hostLinkStore";
import type { JoinedLink } from "../../stores/joinedStore";
import {
	chooseMachineLoad,
	describeMachineLoad,
	HOST_STALE_MS,
	LOCAL_MACHINE,
	type MachineSample,
	parseMetricsEvent,
	sanitizeSample,
} from "../machineLoad";
import type { AppMetrics } from "../types";

const GB = 1024 ** 3;
const load = (cpu: number, used: number, total: number): AppMetrics => ({
	cpuPercent: cpu,
	memoryUsedBytes: used,
	memoryTotalBytes: total,
});
const sample = (metrics: AppMetrics, at: number): MachineSample => ({
	metrics,
	at,
});
const online: HostLink = { state: "online" };
const offline = (
	over: Partial<Extract<HostLink, { state: "offline" }>> = {},
): HostLink => ({
	state: "offline",
	signIn: false,
	reason: null,
	retryAt: null,
	...over,
});

describe("sanitizeSample", () => {
	it("accepts a sample and clamps CPU and used memory", () => {
		expect(sanitizeSample(load(42, 2 * GB, 8 * GB))).toEqual(
			load(42, 2 * GB, 8 * GB),
		);
		expect(sanitizeSample(load(-5, -1, 8 * GB))).toEqual(load(0, 0, 8 * GB));
		expect(sanitizeSample(load(140, 20 * GB, 8 * GB))).toEqual(
			load(100, 8 * GB, 8 * GB),
		);
	});

	it("refuses non-finite numbers, a non-positive total and bad shapes", () => {
		expect(sanitizeSample(load(Number.NaN, 1, 2))).toBeNull();
		expect(sanitizeSample(load(1, Number.POSITIVE_INFINITY, 2))).toBeNull();
		expect(sanitizeSample(load(1, 1, Number.NaN))).toBeNull();
		expect(sanitizeSample(load(1, 1, 0))).toBeNull();
		expect(sanitizeSample(load(1, 1, -1))).toBeNull();
		expect(sanitizeSample(null)).toBeNull();
		expect(sanitizeSample("text")).toBeNull();
		expect(
			sanitizeSample({
				cpuPercent: "5",
				memoryUsedBytes: 1,
				memoryTotalBytes: 2,
			}),
		).toBeNull();
	});
});

describe("parseMetricsEvent", () => {
	it("keeps an unmarked sample for this computer and a marked one for its Host", () => {
		expect(parseMetricsEvent(load(10, 1, 2))).toEqual({
			machine: LOCAL_MACHINE,
			metrics: load(10, 1, 2),
		});
		expect(parseMetricsEvent({ ...load(10, 1, 2), fromHost: "box" })).toEqual({
			machine: "box",
			metrics: load(10, 1, 2),
		});
	});

	it("refuses a bad mark or bad numbers", () => {
		expect(parseMetricsEvent({ ...load(10, 1, 2), fromHost: 7 })).toBeNull();
		expect(parseMetricsEvent({ ...load(10, 1, 2), fromHost: "" })).toBeNull();
		expect(
			parseMetricsEvent({ ...load(Number.NaN, 1, 2), fromHost: "box" }),
		).toBeNull();
	});
});

describe("chooseMachineLoad", () => {
	const base = {
		profilesLoaded: true,
		remote: null,
		joinedEntries: [],
		joinedLinks: {} as Record<string, JoinedLink>,
		hostLink: online,
		samples: {},
		now: 2_000,
	};

	it("shows this computer in a local Window with no Joined profiles", () => {
		const local = load(12, 4 * GB, 8 * GB);
		const view = chooseMachineLoad({
			...base,
			samples: { [LOCAL_MACHINE]: sample(local, 1_000) },
		});
		expect(view.bar).toMatchObject({
			name: "This computer",
			host: false,
			metrics: local,
		});
		expect(view.lines.map((l) => l.name)).toEqual(["This computer"]);
	});

	it("lists this computer first, then each Joined profile's Host in section order", () => {
		const local = load(10, 1 * GB, 8 * GB);
		const box = load(50, 4 * GB, 16 * GB);
		const gpu = load(90, 7 * GB, 8 * GB);
		const view = chooseMachineLoad({
			...base,
			joinedEntries: [
				{ hostId: "box", hostName: "Build box" },
				{ hostId: "gpu", hostName: "GPU box" },
			],
			joinedLinks: {
				box: { state: "online" },
				gpu: { state: "offline", reason: "gone", signIn: false },
			},
			samples: {
				[LOCAL_MACHINE]: sample(local, 1_000),
				box: sample(box, 1_000),
				// An offline Host's old sample is never shown.
				gpu: sample(gpu, 1_000),
			},
		});
		expect(view.lines.map((l) => l.name)).toEqual([
			"This computer",
			"Build box",
			"GPU box",
		]);
		expect(view.lines[0].metrics).toEqual(local);
		expect(view.lines[1].metrics).toEqual(box);
		expect(view.lines[2]).toMatchObject({
			metrics: null,
			status: "Not connected",
		});
		expect(view.bar).toEqual(view.lines[0]);
	});

	it("lists a Host once, and lists one saved under two ssh names twice", () => {
		const twice = chooseMachineLoad({
			...base,
			joinedEntries: [
				{ hostId: "box", hostName: "Build box" },
				{ hostId: "box", hostName: "Build box" },
			],
			joinedLinks: { box: { state: "online" } },
		});
		expect(twice.lines.map((l) => l.id)).toEqual([LOCAL_MACHINE, "box"]);

		const twoNames = chooseMachineLoad({
			...base,
			joinedEntries: [
				{ hostId: "box-a", hostName: "Build box" },
				{ hostId: "box-b", hostName: "Build box" },
			],
			joinedLinks: {
				"box-a": { state: "online" },
				"box-b": { state: "online" },
			},
		});
		expect(twoNames.lines.map((l) => l.id)).toEqual([
			LOCAL_MACHINE,
			"box-a",
			"box-b",
		]);
	});

	it("gives each Joined profile's status text", () => {
		const view = chooseMachineLoad({
			...base,
			joinedEntries: [
				{ hostId: "connecting", hostName: "Connecting" },
				{ hostId: "none", hostName: "No link yet" },
				{ hostId: "signin", hostName: "Sign-in box" },
			],
			joinedLinks: {
				connecting: { state: "connecting" },
				signin: { state: "offline", reason: "denied", signIn: true },
			},
		});
		expect(view.lines.slice(1)).toMatchObject([
			{ status: "Connecting…", metrics: null },
			{ status: "Connecting…", metrics: null },
			{ status: "Sign in needed", metrics: null },
		]);
	});

	it("shows a Remote profile's Host first with a cloud marker, then this computer", () => {
		const local = load(11, 1 * GB, 8 * GB);
		const host = load(72, 12 * GB, 16 * GB);
		const view = chooseMachineLoad({
			...base,
			remote: { hostId: "box", hostName: "Build box" },
			samples: {
				[LOCAL_MACHINE]: sample(local, 1_000),
				box: sample(host, 1_000),
			},
		});
		expect(view.bar).toMatchObject({
			name: "Build box",
			host: true,
			metrics: host,
		});
		expect(view.lines).toMatchObject([
			{ id: "box", name: "Build box", host: true, metrics: host },
			{ id: LOCAL_MACHINE, name: "This computer", host: false, metrics: local },
		]);
	});

	it("treats back as live, and gives the Host's status text while offline", () => {
		const host = load(20, 2 * GB, 8 * GB);
		const samples = { box: sample(host, 1_000) };
		const remote = { hostId: "box", hostName: "Build box" };

		const back = chooseMachineLoad({
			...base,
			remote,
			hostLink: { state: "back" },
			samples,
		});
		expect(back.bar.metrics).toEqual(host);
		expect(back.lines[0].status).toBeNull();

		for (const [link, status] of [
			[offline({ signIn: true }), "Sign in needed"],
			[offline({ retryAt: 5_000 }), "Connecting…"],
			[offline(), "Not connected"],
		] as const) {
			const view = chooseMachineLoad({
				...base,
				remote,
				hostLink: link,
				samples,
			});
			expect(view.bar).toMatchObject({ metrics: null, status });
			expect(view.lines[0]).toMatchObject({ metrics: null, status });
			expect(view.bar.host).toBe(true);
		}
	});

	it("shows — with no status text for a live Host without a sample yet", () => {
		const view = chooseMachineLoad({
			...base,
			remote: { hostId: "box", hostName: "Build box" },
			hostLink: online,
			samples: {},
		});
		expect(view.bar).toMatchObject({ metrics: null, status: null });
		expect(view.lines[0]).toMatchObject({ metrics: null, status: null });
	});

	it("goes stale after 5 seconds for a Host, never for this computer", () => {
		const local = load(10, 1 * GB, 8 * GB);
		const host = load(30, 2 * GB, 8 * GB);
		const at = 1_000;
		const samples = {
			[LOCAL_MACHINE]: sample(local, 0),
			box: sample(host, at),
		};
		const remote = { hostId: "box", hostName: "Build box" };
		const fresh = chooseMachineLoad({
			...base,
			remote,
			samples,
			now: at + HOST_STALE_MS - 1,
		});
		expect(fresh.bar.metrics).toEqual(host);
		const stale = chooseMachineLoad({
			...base,
			remote,
			samples,
			now: at + HOST_STALE_MS,
		});
		expect(stale.bar.metrics).toBeNull();
		expect(stale.bar.status).toBeNull();
		// This computer's old sample is still shown.
		expect(stale.lines[1].metrics).toEqual(local);
	});

	it("shows — in the bar before the Profiles are loaded", () => {
		const view = chooseMachineLoad({
			...base,
			profilesLoaded: false,
			remote: { hostId: "box", hostName: "Build box" },
			samples: {
				[LOCAL_MACHINE]: sample(load(10, 1 * GB, 8 * GB), 1_000),
				box: sample(load(20, 2 * GB, 8 * GB), 1_000),
			},
		});
		expect(view.bar).toMatchObject({
			name: "Build box",
			host: true,
			metrics: null,
		});
		expect(view.lines.every((l) => l.metrics === null)).toBe(true);
	});

	it("never shows the numbers of another Window's Host", () => {
		const other = load(99, 7 * GB, 8 * GB);
		const box = load(20, 2 * GB, 8 * GB);
		const local = load(10, 1 * GB, 8 * GB);
		const samples = {
			[LOCAL_MACHINE]: sample(local, 1_000),
			box: sample(box, 1_000),
			otherHost: sample(other, 1_000),
		};
		const localView = chooseMachineLoad({
			...base,
			joinedEntries: [{ hostId: "box", hostName: "Build box" }],
			joinedLinks: { box: { state: "online" }, otherHost: { state: "online" } },
			samples,
		});
		expect(localView.lines.map((l) => l.id)).toEqual([LOCAL_MACHINE, "box"]);
		expect(localView.lines.some((l) => l.metrics === other)).toBe(false);

		const remoteView = chooseMachineLoad({
			...base,
			remote: { hostId: "box", hostName: "Build box" },
			joinedEntries: [{ hostId: "otherHost", hostName: "Other" }],
			joinedLinks: { otherHost: { state: "online" } },
			samples,
		});
		expect(remoteView.lines.map((l) => l.id)).toEqual(["box", LOCAL_MACHINE]);
		expect(remoteView.lines.some((l) => l.metrics === other)).toBe(false);
	});
});

describe("describeMachineLoad", () => {
	it("names the machine and gives its numbers", () => {
		const label = describeMachineLoad({
			name: "Build box",
			metrics: load(18, 12 * GB, 16 * GB),
			status: null,
		});
		expect(label).toContain("Build box");
		expect(label).toContain("18%");
		expect(label).toContain("75%");
		expect(label).toContain("12.0 GB / 16.0 GB");
	});

	it("says — and the status when there are no numbers", () => {
		const label = describeMachineLoad({
			name: "Build box",
			metrics: null,
			status: "Sign in needed",
		});
		expect(label).toBe("Build box: CPU —, memory —, Sign in needed");
	});
});
