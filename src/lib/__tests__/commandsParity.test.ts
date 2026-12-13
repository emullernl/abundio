import { describe, expect, it } from "vitest";
import { COMMAND_SCOPE } from "../commandScope";
import { COMMANDS, commandScope, type Route } from "../commands";
import { HOST_API_COMMANDS } from "../hostApiCommands";
import { HOST_ROUTES } from "../hostRouting";

// The table equals the hand-written lists it replaces. Goes with them.
describe("the command table and today's lists", () => {
	const { desktop, ownCommand, handler } = COMMANDS;

	it("has the same commands with the same scope", () => {
		const mine = Object.keys({ ...desktop, ...ownCommand, ...handler });
		expect(mine.sort()).toEqual([...COMMAND_SCOPE.keys()].sort());
		for (const [name, scope] of COMMAND_SCOPE) {
			expect(commandScope(name), name).toBe(scope);
		}
	});

	it("has the same handler commands", () => {
		expect(Object.keys(handler).sort()).toEqual([...HOST_API_COMMANDS].sort());
	});

	it("has the same routes", () => {
		for (const [name, old] of Object.entries(HOST_ROUTES)) {
			const route = handler[name].route as Route;
			if (!("split" in old)) {
				expect(route, name).toEqual(old);
				continue;
			}
			if (!("split" in route)) throw new Error(name);
			expect(route.split, name).toBe(old.split);
			const item = route.key ? { [route.key]: "id" } : "id";
			expect(old.item(item), name).toEqual([route.by, "id"]);
		}
	});
});
