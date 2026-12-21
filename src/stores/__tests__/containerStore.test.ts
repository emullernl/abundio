// @vitest-environment jsdom
import { beforeEach, describe, expect, it } from "vitest";
import type { ContainerInfo } from "../../lib/types";
import { CONTAINER_LOG_CAP, useContainerStore } from "../containerStore";

const info = (over: Partial<ContainerInfo> = {}): ContainerInfo => ({
	workspaceId: "w",
	enabled: true,
	phase: "ready",
	container: "abundio-w",
	source: "default",
	image: "img",
	newerImage: false,
	message: null,
	copySkills: true,
	forwards: [],
	...over,
});

beforeEach(() => {
	useContainerStore.setState({
		byWorkspace: {},
		logs: {},
		notices: [],
		asks: [],
	});
});

describe("containerStore", () => {
	it("drops a port ask once nothing waits for its answer", () => {
		const s = useContainerStore.getState();
		const waiting = info({
			portPolicy: "ask",
			ports: [
				{ port: 8080, forwarded: null },
				{ port: 9000, forwarded: null },
			],
		});
		s.apply(waiting);
		s.addAsk({ workspaceId: "w", port: 8080 });
		s.addAsk({ workspaceId: "w", port: 9000 });
		s.addAsk({ workspaceId: "other", port: 8080 });
		s.apply(
			info({
				portPolicy: "ask",
				ports: [{ port: 8080, forwarded: null }],
			}),
		);
		expect(useContainerStore.getState().asks).toEqual([
			{ workspaceId: "w", port: 8080 },
			{ workspaceId: "other", port: 8080 },
		]);
		s.apply(
			info({ portPolicy: "forward", ports: [{ port: 8080, forwarded: true }] }),
		);
		expect(useContainerStore.getState().asks).toEqual([
			{ workspaceId: "other", port: 8080 },
		]);
		s.addAsk({ workspaceId: "w", port: 8080 });
		s.apply({ ...waiting, phase: "stopped" });
		expect(useContainerStore.getState().asks).toEqual([
			{ workspaceId: "other", port: 8080 },
		]);
	});

	it("keeps the latest info per Workspace", () => {
		const s = useContainerStore.getState();
		s.apply(info({ phase: "preparing" }));
		s.apply(info({ phase: "ready" }));
		expect(useContainerStore.getState().byWorkspace.w.phase).toBe("ready");
	});

	it("queues a notice for a forward that appears, not for ones seen first", () => {
		const s = useContainerStore.getState();
		s.apply(info({ forwards: [{ containerPort: 3000, localPort: 3000 }] }));
		expect(useContainerStore.getState().notices).toEqual([]);
		s.apply(
			info({
				forwards: [
					{ containerPort: 3000, localPort: 3000 },
					{ containerPort: 5173, localPort: 5174 },
				],
			}),
		);
		const notices = useContainerStore.getState().notices;
		expect(notices).toHaveLength(1);
		expect(notices[0]).toMatchObject({
			workspaceId: "w",
			forward: { containerPort: 5173, localPort: 5174 },
		});
		useContainerStore.getState().dismissNotice(notices[0].id);
		expect(useContainerStore.getState().notices).toEqual([]);
	});

	it("caps the log, keeping the newest lines", () => {
		const s = useContainerStore.getState();
		for (let i = 0; i < CONTAINER_LOG_CAP + 5; i++) s.appendLog("w", `l${i}`);
		const log = useContainerStore.getState().logs.w;
		expect(log).toHaveLength(CONTAINER_LOG_CAP);
		expect(log[log.length - 1]).toBe(`l${CONTAINER_LOG_CAP + 4}`);
		expect(log[0]).toBe("l5");
	});

	it("starts a new log when a new build begins", () => {
		const s = useContainerStore.getState();
		s.apply(info({ phase: "failed" }));
		s.appendLog("w", "old");
		s.apply(info({ phase: "preparing" }));
		expect(useContainerStore.getState().logs.w).toEqual([]);
	});

	it("forgets a Workspace that is gone", () => {
		const s = useContainerStore.getState();
		s.apply(info());
		s.appendLog("w", "x");
		s.forget("w");
		const after = useContainerStore.getState();
		expect(after.byWorkspace.w).toBeUndefined();
		expect(after.logs.w).toBeUndefined();
	});
});
