import { beforeEach, describe, expect, it, vi } from "vitest";

const hoisted = vi.hoisted(() => ({
	metricsCb: null as ((payload: unknown) => void) | null,
	windowListeners: new Map<string, (e: { payload: unknown }) => void>(),
	stops: [] as (() => void)[],
}));

vi.mock("../../lib/ipc", () => ({
	metrics: {
		onAppMetrics: (cb: (payload: unknown) => void) => {
			hoisted.metricsCb = cb;
			return Promise.resolve(() => {});
		},
	},
	listenToThisWindow: (
		event: string,
		cb: (e: { payload: unknown }) => void,
	) => {
		hoisted.windowListeners.set(event, cb);
		return Promise.resolve(() => {});
	},
}));

import { LOCAL_MACHINE } from "../../lib/machineLoad";
import { startMachineLoad, useMachineLoadStore } from "../machineLoadStore";

const load = (cpu: number, used = 4, total = 8) => ({
	cpuPercent: cpu,
	memoryUsedBytes: used,
	memoryTotalBytes: total,
});

describe("machineLoadStore", () => {
	beforeEach(() => {
		useMachineLoadStore.setState({ samples: {} });
		hoisted.metricsCb = null;
		hoisted.windowListeners.clear();
	});

	it("keeps a Host's marked sample apart from this computer's unmarked one", () => {
		const store = useMachineLoadStore.getState();
		store.receive(load(12), 100);
		store.receive({ ...load(80), fromHost: "box" }, 200);
		expect(useMachineLoadStore.getState().samples).toEqual({
			[LOCAL_MACHINE]: { metrics: load(12), at: 100 },
			box: { metrics: load(80), at: 200 },
		});
		// A marked sample never replaces the local one, nor the other way round.
		store.receive({ ...load(30), fromHost: "box" }, 300);
		store.receive(load(11), 400);
		expect(useMachineLoadStore.getState().samples[LOCAL_MACHINE]).toEqual({
			metrics: load(11),
			at: 400,
		});
		expect(useMachineLoadStore.getState().samples.box).toEqual({
			metrics: load(30),
			at: 300,
		});
	});

	it("clamps a sample and refuses one with non-finite numbers", () => {
		const store = useMachineLoadStore.getState();
		store.receive(load(150, 99, 16), 10);
		expect(
			useMachineLoadStore.getState().samples[LOCAL_MACHINE].metrics,
		).toEqual(load(100, 16, 16));
		store.receive(load(Number.NaN), 20);
		store.receive({ ...load(Number.POSITIVE_INFINITY), fromHost: "box" }, 30);
		expect(useMachineLoadStore.getState().samples.box).toBeUndefined();
		expect(useMachineLoadStore.getState().samples[LOCAL_MACHINE].at).toBe(10);
	});

	it("clears a Host's sample and leaves this computer's", () => {
		const store = useMachineLoadStore.getState();
		store.receive(load(12), 100);
		store.receive({ ...load(80), fromHost: "box" }, 200);
		store.clear("box");
		expect(Object.keys(useMachineLoadStore.getState().samples)).toEqual([
			LOCAL_MACHINE,
		]);
		store.receive({ ...load(80), fromHost: "gpu" }, 200);
		store.clearHosts();
		expect(Object.keys(useMachineLoadStore.getState().samples)).toEqual([
			LOCAL_MACHINE,
		]);
	});

	it("hears samples and drops a Host's when its connection is lost", async () => {
		const stop = startMachineLoad();
		expect(hoisted.metricsCb).not.toBeNull();
		hoisted.metricsCb?.(load(15));
		hoisted.metricsCb?.({ ...load(70), fromHost: "box" });
		hoisted.windowListeners.get("host-connection-lost")?.({
			payload: { host: "box" },
		});
		expect(useMachineLoadStore.getState().samples).toEqual({
			[LOCAL_MACHINE]: { metrics: load(15), at: expect.any(Number) },
		});
		// Another Host's loss leaves the remaining samples alone.
		hoisted.metricsCb?.({ ...load(60), fromHost: "gpu" });
		hoisted.windowListeners.get("host-connection-lost")?.({
			payload: { host: "box" },
		});
		expect(useMachineLoadStore.getState().samples.gpu).toBeDefined();
		hoisted.windowListeners.get("host-connect-failed")?.({ payload: {} });
		stop();
	});
});
