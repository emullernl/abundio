import { create } from "zustand";
import { listenToThisWindow, metrics } from "../lib/ipc";
import {
	LOCAL_MACHINE,
	type MachineSample,
	parseMetricsEvent,
} from "../lib/machineLoad";

/**
 * The latest **Machine load** sample per machine (ADR-0011 amendment): this
 * computer under `LOCAL_MACHINE`, each Host under its host id. A Remote
 * Window receives both its Host's marked samples and this computer's
 * unmarked ones, so the two are kept apart. In memory only; this Window's own.
 */
interface MachineLoadState {
	samples: Record<string, MachineSample>;
	/** Take one pushed sample: a marked one belongs to its Host, an unmarked
	 *  one to this computer. A sample with bad numbers is refused. */
	receive: (payload: unknown, now?: number) => void;
	/** Drop one machine's sample (a Host whose connection was lost or left). */
	clear: (machine: string) => void;
	/** Drop every Host's sample, keeping this computer's. */
	clearHosts: () => void;
}

export const useMachineLoadStore = create<MachineLoadState>((set) => ({
	samples: {},
	receive: (payload, now = Date.now()) => {
		const parsed = parseMetricsEvent(payload);
		if (!parsed) return;
		set((s) => ({
			samples: {
				...s.samples,
				[parsed.machine]: { metrics: parsed.metrics, at: now },
			},
		}));
	},
	clear: (machine) =>
		set((s) => {
			if (!(machine in s.samples)) return s;
			const { [machine]: _, ...samples } = s.samples;
			return { samples };
		}),
	clearHosts: () =>
		set((s) => {
			const samples: Record<string, MachineSample> = {};
			if (s.samples[LOCAL_MACHINE]) {
				samples[LOCAL_MACHINE] = s.samples[LOCAL_MACHINE];
			}
			return { samples };
		}),
}));

/**
 * Hear the machine-load samples and drop a Host's sample when its connection
 * is lost or failed (so "—" shows at once and no old number returns on
 * reconnect). Profile windows only (`App.tsx`). Returns a stop function.
 */
export function startMachineLoad(): () => void {
	const clearHost = (host: string | undefined) => {
		if (host) useMachineLoadStore.getState().clear(host);
	};
	const stops: Promise<() => void>[] = [
		metrics.onAppMetrics((payload) =>
			useMachineLoadStore.getState().receive(payload),
		),
		...(
			[
				[
					"host-connection-lost",
					(e: { payload: { host?: string } }) => clearHost(e.payload.host),
				],
				[
					"host-reconnecting",
					(e: { payload: { host?: string } }) => clearHost(e.payload.host),
				],
				[
					"host-connect-failed",
					(e: { payload: { host?: string } }) => clearHost(e.payload.host),
				],
			] as const
		).map(([event, cb]) => listenToThisWindow<{ host?: string }>(event, cb)),
	];
	return () => {
		for (const p of stops) void p.then((stop) => stop()).catch(() => {});
	};
}
