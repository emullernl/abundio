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
	skillsOffered: false,
	forwards: [],
	...over,
});

beforeEach(() => {
	useContainerStore.setState({
		byWorkspace: {},
		logs: {},
		skillsOffers: [],
		notices: [],
	});
});

describe("containerStore", () => {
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

	it("holds one skills offer per Workspace until it is answered", () => {
		const s = useContainerStore.getState();
		s.offerSkills("a");
		s.offerSkills("a");
		s.offerSkills("b");
		expect(useContainerStore.getState().skillsOffers).toEqual(["a", "b"]);
		s.answerSkills("a");
		expect(useContainerStore.getState().skillsOffers).toEqual(["b"]);
	});

	it("forgets a Workspace that is gone", () => {
		const s = useContainerStore.getState();
		s.apply(info());
		s.appendLog("w", "x");
		s.offerSkills("w");
		s.forget("w");
		const after = useContainerStore.getState();
		expect(after.byWorkspace.w).toBeUndefined();
		expect(after.logs.w).toBeUndefined();
		expect(after.skillsOffers).toEqual([]);
	});
});
