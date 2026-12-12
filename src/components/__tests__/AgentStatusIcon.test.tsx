import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { AgentStatusIcon } from "../AgentStatusIcon";

const html = (ui: React.ReactElement) => {
	const el = document.createElement("div");
	el.innerHTML = renderToStaticMarkup(ui);
	return el;
};
const count = (el: HTMLElement) => el.querySelector("[data-subagent-count]");
const spins = (el: HTMLElement) => el.innerHTML.includes("agent-amber-spin");

describe("AgentStatusIcon — Subagent count", () => {
	it("draws exactly today's icon without subagents", () => {
		for (const status of ["amber", "red", "skyblue", "purple"] as const) {
			const plain = html(<AgentStatusIcon status={status} size={12} />);
			const none = html(
				<AgentStatusIcon status={status} size={12} subagents={0} held />,
			);
			expect(none.innerHTML).toBe(plain.innerHTML);
			expect(count(plain)).toBeNull();
		}
	});

	it("shows the number in every state, and 9+ from ten", () => {
		for (const status of ["amber", "red", "skyblue"] as const) {
			const el = html(<AgentStatusIcon status={status} subagents={4} />);
			expect(count(el)?.querySelectorAll("path")).toHaveLength(1);
		}
		const many = html(<AgentStatusIcon status="amber" subagents={12} />);
		expect(count(many)?.querySelectorAll("path")).toHaveLength(2);
	});

	it("sits at the upper corner", () => {
		const el = html(<AgentStatusIcon status="amber" subagents={2} />);
		const style = (count(el) as HTMLElement).style;
		expect(style.top).not.toBe("");
		expect(style.bottom).toBe("");
	});

	it("turns the ring while the Agent works, with a steady number", () => {
		const el = html(<AgentStatusIcon status="amber" subagents={2} />);
		expect(spins(el)).toBe(true);
		expect(count(el)?.getAttribute("style")).toContain("--subagent-count");
		expect(count(el)?.className).not.toContain("subagent-count-held");
	});

	it("keeps the ring turning and pulses the number when held", () => {
		const el = html(<AgentStatusIcon status="amber" subagents={2} held />);
		expect(spins(el)).toBe(true);
		expect(count(el)?.className).toContain("subagent-count-held");
	});
});
