import { describe, expect, it } from "vitest";
import { ACTIVE_PROFILE_ID } from "../fixtures";
import {
	telemetryDimensions,
	telemetryListTurns,
	telemetryModels,
	telemetryTotals,
} from "../telemetry";

const NOW = Date.now() + 86_400_000;

describe("demo telemetry honours the Statistics filter", () => {
	const all = telemetryListTurns(ACTIVE_PROFILE_ID, 0, NOW);
	const dims = telemetryDimensions(ACTIVE_PROFILE_ID, 0, NOW);

	it("lists several Agents and Workspaces, so filtering shows something", () => {
		expect(dims.agents.length).toBeGreaterThan(1);
		expect(dims.workspaces.length).toBeGreaterThan(1);
	});

	it("filters the Turns and totals by Agent and by Workspace", () => {
		const agent = dims.agents[0];
		const ws = dims.workspaces[0].id as string;
		const byAgent = telemetryListTurns(ACTIVE_PROFILE_ID, 0, NOW, {
			agentIds: [agent],
		});
		expect(byAgent.length).toBeGreaterThan(0);
		expect(byAgent.length).toBeLessThan(all.length);
		expect(byAgent.every((t) => t.agentId === agent)).toBe(true);
		const models = telemetryModels(ACTIVE_PROFILE_ID, 0, NOW);
		const totals = telemetryTotals(ACTIVE_PROFILE_ID, 0, NOW);
		expect(models.reduce((n, m) => n + m.tokensIn, 0)).toBe(
			totals.totalTokensIn,
		);
		expect(totals.tokenTurnCount).toBeGreaterThan(0);
		expect(totals.tokenTurnCount).toBeLessThan(totals.turnCount);
		const both = telemetryTotals(ACTIVE_PROFILE_ID, 0, NOW, {
			agentIds: [agent],
			workspaceIds: [ws],
		});
		expect(both.turnCount).toBe(
			all.filter((t) => t.agentId === agent && t.workspaceId === ws).length,
		);
	});
});
