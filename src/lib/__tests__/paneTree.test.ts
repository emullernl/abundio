import { describe, expect, it } from "vitest";
import {
	clearAgentSessions,
	collectAgentPanes,
	collectFilePaneIds,
	collectPaneIds,
	collectTerminalIds,
	collectTerminals,
	containsPane,
	extractNode,
	findDerivedForSource,
	findNode,
	findOrphanDerived,
	findOrphanPreviews,
	findPreviewForSource,
	insertBesideNode,
	parseTabLayout,
	pruneOrphanDerived,
	pruneOrphanPreviews,
	removeNode,
	replaceNode,
	setAgentId,
	setAgentSessionId,
	setFileNodePdfPosition,
} from "../paneTree";
import type { PaneNode } from "../types";

const leafA: PaneNode = { type: "terminal", id: "a", ptyId: "pty-a" };
const leafB: PaneNode = { type: "terminal", id: "b", ptyId: "pty-b" };
const leafC: PaneNode = { type: "terminal", id: "c", ptyId: "pty-c" };

const simpleSplit: PaneNode = {
	type: "split",
	id: "s1",
	direction: "horizontal",
	ratio: 0.5,
	first: leafA,
	second: leafB,
};

const nestedSplit: PaneNode = {
	type: "split",
	id: "s2",
	direction: "vertical",
	ratio: 0.5,
	first: simpleSplit,
	second: leafC,
};

describe("findNode", () => {
	it("finds a terminal node by id", () => {
		expect(findNode(simpleSplit, "a")).toBe(leafA);
		expect(findNode(simpleSplit, "b")).toBe(leafB);
	});

	it("finds a split node by id", () => {
		expect(findNode(simpleSplit, "s1")).toBe(simpleSplit);
	});

	it("returns null for non-existent id", () => {
		expect(findNode(simpleSplit, "nonexistent")).toBeNull();
	});

	it("works in deeply nested trees", () => {
		expect(findNode(nestedSplit, "a")).toBe(leafA);
		expect(findNode(nestedSplit, "c")).toBe(leafC);
		expect(findNode(nestedSplit, "s1")).toBe(simpleSplit);
	});

	it("finds a single leaf", () => {
		expect(findNode(leafA, "a")).toBe(leafA);
		expect(findNode(leafA, "b")).toBeNull();
	});
});

describe("containsPane", () => {
	it("returns true for a leaf present in the tree", () => {
		expect(containsPane(simpleSplit, "a")).toBe(true);
		expect(containsPane(simpleSplit, "b")).toBe(true);
	});

	it("returns true for a split node's own id", () => {
		expect(containsPane(simpleSplit, "s1")).toBe(true);
	});

	it("returns false for a non-existent id", () => {
		expect(containsPane(simpleSplit, "nonexistent")).toBe(false);
	});

	it("works in deeply nested trees", () => {
		expect(containsPane(nestedSplit, "c")).toBe(true);
		expect(containsPane(nestedSplit, "nonexistent")).toBe(false);
	});

	it("works on a single leaf", () => {
		expect(containsPane(leafA, "a")).toBe(true);
		expect(containsPane(leafA, "b")).toBe(false);
	});
});

describe("replaceNode", () => {
	it("replaces a leaf node", () => {
		const newLeaf: PaneNode = { type: "terminal", id: "x", ptyId: "pty-x" };
		const result = replaceNode(simpleSplit, "a", newLeaf);
		expect(result.type === "split" && result.first).toEqual(newLeaf);
	});

	it("replaces in second branch", () => {
		const newLeaf: PaneNode = { type: "terminal", id: "x", ptyId: "pty-x" };
		const result = replaceNode(simpleSplit, "b", newLeaf);
		expect(result.type === "split" && result.second).toEqual(newLeaf);
	});

	it("leaves tree unchanged for non-matching id", () => {
		const newLeaf: PaneNode = { type: "terminal", id: "x", ptyId: "pty-x" };
		const result = replaceNode(simpleSplit, "nonexistent", newLeaf);
		expect(result).toEqual(simpleSplit);
	});

	it("replaces in nested tree", () => {
		const newLeaf: PaneNode = { type: "terminal", id: "x", ptyId: "pty-x" };
		const result = replaceNode(nestedSplit, "a", newLeaf);
		expect(findNode(result, "x")).toEqual(newLeaf);
		expect(findNode(result, "a")).toBeNull();
	});
});

describe("removeNode", () => {
	it("removes a leaf from a split, returns sibling", () => {
		expect(removeNode(simpleSplit, "a")).toEqual(leafB);
	});

	it("removes the other leaf, returns sibling", () => {
		expect(removeNode(simpleSplit, "b")).toEqual(leafA);
	});

	it("returns null when removing the root terminal", () => {
		expect(removeNode(leafA, "a")).toBeNull();
	});

	it("returns tree unchanged for non-matching id", () => {
		expect(removeNode(simpleSplit, "nonexistent")).toEqual(simpleSplit);
	});

	it("removes from nested tree, parent collapses", () => {
		// Remove leafA from nestedSplit: s1 collapses to leafB
		const result = removeNode(nestedSplit, "a");
		expect(result).not.toBeNull();
		// biome-ignore lint/style/noNonNullAssertion: test assertion after toBeNull check
		expect(findNode(result!, "a")).toBeNull();
		// biome-ignore lint/style/noNonNullAssertion: test assertion after toBeNull check
		expect(findNode(result!, "b")).toEqual(leafB);
		// biome-ignore lint/style/noNonNullAssertion: test assertion after toBeNull check
		expect(findNode(result!, "c")).toEqual(leafC);
	});
});

describe("collectTerminals", () => {
	it("returns single terminal in array", () => {
		expect(collectTerminals(leafA)).toEqual([{ id: "a", ptyId: "pty-a" }]);
	});

	it("returns both terminals from a split", () => {
		expect(collectTerminals(simpleSplit)).toEqual([
			{ id: "a", ptyId: "pty-a" },
			{ id: "b", ptyId: "pty-b" },
		]);
	});

	it("returns all terminals depth-first from nested tree", () => {
		expect(collectTerminals(nestedSplit)).toEqual([
			{ id: "a", ptyId: "pty-a" },
			{ id: "b", ptyId: "pty-b" },
			{ id: "c", ptyId: "pty-c" },
		]);
	});

	it("includes cwd when present on the terminal node", () => {
		const leafWithCwd: PaneNode = {
			type: "terminal",
			id: "a",
			ptyId: "pty-a",
			cwd: "/Users/dev/project",
		};
		expect(collectTerminals(leafWithCwd)).toEqual([
			{ id: "a", ptyId: "pty-a", cwd: "/Users/dev/project" },
		]);
	});
});

describe("collectPaneIds", () => {
	it("returns single id for a leaf", () => {
		expect(collectPaneIds(leafA)).toEqual(["a"]);
	});

	it("returns ids from a split", () => {
		expect(collectPaneIds(simpleSplit)).toEqual(["a", "b"]);
	});

	it("returns all ids depth-first from a nested tree", () => {
		expect(collectPaneIds(nestedSplit)).toEqual(["a", "b", "c"]);
	});
});

describe("parseTabLayout", () => {
	it("round-trips valid JSON into a PaneNode", () => {
		expect(parseTabLayout(JSON.stringify(nestedSplit))).toEqual(nestedSplit);
	});

	it("returns null for malformed JSON instead of throwing", () => {
		expect(parseTabLayout("{not json")).toBeNull();
	});

	it("returns null for an empty string", () => {
		expect(parseTabLayout("")).toBeNull();
	});
});

describe("setAgentId", () => {
	it("stamps agentId on the matching terminal leaf", () => {
		const result = setAgentId(leafA, "a", "claude");
		expect(result).toEqual({
			type: "terminal",
			id: "a",
			ptyId: "pty-a",
			agentId: "claude",
		});
	});

	it("returns the original leaf when paneId does not match", () => {
		const result = setAgentId(leafA, "z", "claude");
		expect(result).toBe(leafA);
	});

	it("clears agentId when undefined is passed", () => {
		const stamped: PaneNode = {
			type: "terminal",
			id: "a",
			ptyId: "pty-a",
			agentId: "claude",
		};
		const result = setAgentId(stamped, "a", undefined);
		expect(result).toEqual({ type: "terminal", id: "a", ptyId: "pty-a" });
	});

	it("descends into splits and structurally shares unchanged branches", () => {
		const result = setAgentId(nestedSplit, "c", "copilot");
		expect(result).not.toBe(nestedSplit);
		const found = findNode(result, "c");
		expect(found).toMatchObject({ id: "c", agentId: "copilot" });
		// Untouched branch is shared by reference
		if (result.type === "split") {
			expect(result.first).toBe(nestedSplit.first);
		}
	});

	it("returns the same leaf when the agentId is unchanged", () => {
		const stamped: PaneNode = {
			type: "terminal",
			id: "a",
			ptyId: "pty-a",
			agentId: "claude",
		};
		expect(setAgentId(stamped, "a", "claude")).toBe(stamped);
	});

	it("returns the same leaf when clearing an already-unstamped leaf", () => {
		expect(setAgentId(leafA, "a", undefined)).toBe(leafA);
	});

	it("returns the same tree when a nested stamp is a no-op", () => {
		const stamped = setAgentId(nestedSplit, "c", "copilot");
		// Re-stamping the same agentId must not allocate a new tree.
		expect(setAgentId(stamped, "c", "copilot")).toBe(stamped);
	});
});

describe("collectAgentPanes", () => {
	it("returns nothing for a layout with no agentIds", () => {
		expect(collectAgentPanes(nestedSplit)).toEqual([]);
	});

	it("collects all panes that carry an agentId", () => {
		const stamped = setAgentId(
			setAgentId(nestedSplit, "a", "claude"),
			"c",
			"copilot",
		);
		expect(collectAgentPanes(stamped)).toEqual([
			{ paneId: "a", agentId: "claude" },
			{ paneId: "c", agentId: "copilot" },
		]);
	});
});

describe("extractNode", () => {
	it("returns removed leaf and remaining sibling", () => {
		const { remaining, removed } = extractNode(simpleSplit, "a");
		expect(removed).toEqual(leafA);
		expect(remaining).toEqual(leafB);
	});

	it("returns null remaining when extracting the only node", () => {
		const { remaining, removed } = extractNode(leafA, "a");
		expect(removed).toEqual(leafA);
		expect(remaining).toBeNull();
	});

	it("returns original tree and null removed when id not found", () => {
		const { remaining, removed } = extractNode(simpleSplit, "nonexistent");
		expect(remaining).toEqual(simpleSplit);
		expect(removed).toBeNull();
	});

	it("preserves all ids in the removed subtree", () => {
		const { removed } = extractNode(nestedSplit, "s1");
		expect(removed).toEqual(simpleSplit);
	});

	it("remaining tree still contains untouched nodes", () => {
		const { remaining } = extractNode(nestedSplit, "a");
		if (!remaining) throw new Error("expected a remaining tree");
		expect(findNode(remaining, "b")).toEqual(leafB);
		expect(findNode(remaining, "c")).toEqual(leafC);
		expect(findNode(remaining, "a")).toBeNull();
	});
});

describe("insertBesideNode", () => {
	const leafX: PaneNode = { type: "terminal", id: "x", ptyId: "pty-x" };

	it("inserts above target with top edge (horizontal split, new node first)", () => {
		const result = insertBesideNode(leafA, "a", leafX, "top");
		expect(result.type).toBe("split");
		if (result.type === "split") {
			expect(result.direction).toBe("horizontal");
			expect(result.first).toEqual(leafX);
			expect(result.second).toEqual(leafA);
		}
	});

	it("inserts below target with bottom edge (horizontal split, target first)", () => {
		const result = insertBesideNode(leafA, "a", leafX, "bottom");
		expect(result.type).toBe("split");
		if (result.type === "split") {
			expect(result.direction).toBe("horizontal");
			expect(result.first).toEqual(leafA);
			expect(result.second).toEqual(leafX);
		}
	});

	it("inserts left of target with left edge (vertical split, new node first)", () => {
		const result = insertBesideNode(leafA, "a", leafX, "left");
		expect(result.type).toBe("split");
		if (result.type === "split") {
			expect(result.direction).toBe("vertical");
			expect(result.first).toEqual(leafX);
			expect(result.second).toEqual(leafA);
		}
	});

	it("inserts right of target with right edge (vertical split, target first)", () => {
		const result = insertBesideNode(leafA, "a", leafX, "right");
		expect(result.type).toBe("split");
		if (result.type === "split") {
			expect(result.direction).toBe("vertical");
			expect(result.first).toEqual(leafA);
			expect(result.second).toEqual(leafX);
		}
	});

	it("inserts beside a nested node, preserving all other nodes", () => {
		const result = insertBesideNode(nestedSplit, "c", leafX, "right");
		expect(findNode(result, "a")).toEqual(leafA);
		expect(findNode(result, "b")).toEqual(leafB);
		expect(findNode(result, "c")).toEqual(leafC);
		expect(findNode(result, "x")).toEqual(leafX);
	});

	it("inserts with ratio 0.5 on the new split", () => {
		const result = insertBesideNode(leafA, "a", leafX, "top");
		if (result.type === "split") {
			expect(result.ratio).toBe(0.5);
		}
	});

	it("returns original tree when targetPaneId not found", () => {
		const result = insertBesideNode(leafA, "nonexistent", leafX, "top");
		expect(result).toEqual(leafA);
	});

	it("preserves stable ids: existing node ids unchanged after insert", () => {
		const result = insertBesideNode(nestedSplit, "b", leafX, "left");
		expect(findNode(result, "a")?.id).toBe("a");
		expect(findNode(result, "b")?.id).toBe("b");
		expect(findNode(result, "c")?.id).toBe("c");
	});
});

describe("preview panes", () => {
	const fileLeaf: PaneNode = {
		type: "file",
		id: "f1",
		filePath: "/a/README.md",
	};
	const previewLeaf: PaneNode = {
		type: "preview",
		id: "p1",
		sourcePaneId: "f1",
	};
	// File pane + its bound preview, side by side.
	const editorWithPreview: PaneNode = {
		type: "split",
		id: "sp",
		direction: "vertical",
		ratio: 0.5,
		first: fileLeaf,
		second: previewLeaf,
	};

	it("treats a preview as a leaf for tree traversal", () => {
		expect(findNode(editorWithPreview, "p1")).toBe(previewLeaf);
		expect(collectPaneIds(editorWithPreview)).toEqual(["f1", "p1"]);
		expect(collectTerminals(editorWithPreview)).toEqual([]);
		expect(collectTerminalIds(editorWithPreview)).toEqual([]);
		expect(collectFilePaneIds(editorWithPreview)).toEqual(["f1"]);
	});

	it("does not crash collectTerminals on a tree mixing terminals and previews", () => {
		const mixed: PaneNode = {
			type: "split",
			id: "m",
			direction: "horizontal",
			ratio: 0.5,
			first: editorWithPreview,
			second: leafA,
		};
		expect(collectTerminals(mixed)).toEqual([{ id: "a", ptyId: "pty-a" }]);
	});

	it("findPreviewForSource locates the preview bound to a source pane", () => {
		expect(findPreviewForSource(editorWithPreview, "f1")).toBe(previewLeaf);
		expect(findPreviewForSource(editorWithPreview, "nonexistent")).toBeNull();
		expect(findPreviewForSource(simpleSplit, "a")).toBeNull();
	});

	it("findOrphanPreviews returns nothing when the source resolves", () => {
		expect(findOrphanPreviews(editorWithPreview)).toEqual([]);
	});

	it("findOrphanPreviews flags a preview whose source is gone", () => {
		const orphaned: PaneNode = {
			type: "split",
			id: "o",
			direction: "vertical",
			ratio: 0.5,
			first: leafA,
			second: previewLeaf, // sourcePaneId "f1" not present
		};
		expect(findOrphanPreviews(orphaned)).toEqual([previewLeaf]);
	});

	it("pruneOrphanPreviews drops orphans and collapses the split", () => {
		const orphaned: PaneNode = {
			type: "split",
			id: "o",
			direction: "vertical",
			ratio: 0.5,
			first: leafA,
			second: previewLeaf,
		};
		expect(pruneOrphanPreviews(orphaned)).toEqual(leafA);
	});

	it("pruneOrphanPreviews returns the original tree when there are no orphans", () => {
		expect(pruneOrphanPreviews(editorWithPreview)).toBe(editorWithPreview);
	});

	it("removeNode of a source file pane leaves the preview as an orphan to prune", () => {
		const afterFileClose = removeNode(editorWithPreview, "f1");
		expect(afterFileClose).toEqual(previewLeaf);
		expect(findOrphanPreviews(afterFileClose as PaneNode)).toEqual([
			previewLeaf,
		]);
	});
});

describe("derived panes cover more than previews", () => {
	const mergeSide = (id: string, sourcePaneId: string): PaneNode => ({
		type: "mergeSide",
		id,
		sourcePaneId,
		side: "current",
	});

	it("prunes preview and mergeSide orphans from one mixed tree", () => {
		const tree: PaneNode = {
			type: "split",
			id: "s1",
			direction: "vertical",
			ratio: 0.5,
			first: leafA,
			second: {
				type: "split",
				id: "s2",
				direction: "vertical",
				ratio: 0.5,
				first: { type: "preview", id: "prev", sourcePaneId: "gone-1" },
				second: mergeSide("side", "gone-2"),
			},
		};
		expect(
			findOrphanDerived(tree)
				.map((n) => n.id)
				.sort(),
		).toEqual(["prev", "side"]);
		expect(pruneOrphanDerived(tree)).toEqual(leafA);
	});

	it("keeps a mergeSide whose source resolves", () => {
		const tree: PaneNode = {
			type: "split",
			id: "s1",
			direction: "vertical",
			ratio: 0.5,
			first: leafA,
			second: mergeSide("side", leafA.id),
		};
		expect(findOrphanDerived(tree)).toEqual([]);
		expect(pruneOrphanDerived(tree)).toBe(tree);
	});

	it("findDerivedForSource discriminates by type", () => {
		const tree: PaneNode = {
			type: "split",
			id: "s1",
			direction: "vertical",
			ratio: 0.5,
			first: leafA,
			second: mergeSide("side", leafA.id),
		};
		expect(findDerivedForSource(tree, leafA.id, "mergeSide")?.id).toBe("side");
		expect(findDerivedForSource(tree, leafA.id, "preview")).toBeNull();
	});
});

describe("setAgentSessionId", () => {
	const running: PaneNode = {
		type: "terminal",
		id: "a",
		ptyId: "pty-a",
		agentId: "claude",
	};
	const tree: PaneNode = {
		type: "split",
		id: "s",
		direction: "horizontal",
		ratio: 0.5,
		first: running,
		second: leafB,
	};

	it("stamps the id on a pane running that Agent", () => {
		const result = setAgentSessionId(tree, "a", "claude", "sid");
		expect(result.type === "split" && result.first).toEqual({
			...running,
			agentSessionId: "sid",
		});
		expect(result.type === "split" && result.second).toBe(leafB);
	});

	it("returns the same tree when nothing changes", () => {
		const once = setAgentSessionId(tree, "a", "claude", "sid");
		expect(setAgentSessionId(once, "a", "claude", "sid")).toBe(once);
	});

	it("follows a new session (latest wins)", () => {
		const once = setAgentSessionId(running, "a", "claude", "old");
		expect(setAgentSessionId(once, "a", "claude", "new")).toEqual({
			...running,
			agentSessionId: "new",
		});
	});

	it("ignores a pane that runs no Agent, or another one", () => {
		expect(setAgentSessionId(leafA, "a", "claude", "sid")).toBe(leafA);
		expect(setAgentSessionId(running, "a", "codex", "sid")).toBe(running);
	});
});

describe("setAgentId and the Agent session id", () => {
	const withSession: PaneNode = {
		type: "terminal",
		id: "a",
		ptyId: "pty-a",
		agentId: "claude",
		agentSessionId: "sid",
	};

	it("drops the session when the Agent is forgotten", () => {
		expect(setAgentId(withSession, "a", undefined)).toEqual({
			type: "terminal",
			id: "a",
			ptyId: "pty-a",
		});
	});

	it("drops the session when another Agent replaces it", () => {
		expect(setAgentId(withSession, "a", "codex")).toEqual({
			type: "terminal",
			id: "a",
			ptyId: "pty-a",
			agentId: "codex",
		});
	});

	it("keeps the session when the same Agent is stamped again", () => {
		expect(setAgentId(withSession, "a", "claude")).toBe(withSession);
	});
});

describe("setFileNodePdfPosition", () => {
	const file = (id: string): PaneNode => ({
		type: "file",
		id,
		filePath: `/ws/${id}.pdf`,
	});
	const tree: PaneNode = {
		type: "split",
		id: "s",
		direction: "vertical",
		ratio: 0.5,
		first: file("a"),
		second: file("b"),
	};

	it("sets the position on that pane only", () => {
		const next = setFileNodePdfPosition(tree, "b", { page: 4, zoom: 1.5 });
		expect(next).not.toBe(tree);
		const split = next as PaneNode & { type: "split" };
		expect(split.first).toBe(tree.type === "split" ? tree.first : null);
		expect(split.second).toMatchObject({ pdfPosition: { page: 4, zoom: 1.5 } });
	});

	it("returns the same tree when the position is unchanged", () => {
		const once = setFileNodePdfPosition(tree, "a", {
			page: 2,
			zoom: "page-width",
		});
		expect(
			setFileNodePdfPosition(once, "a", { page: 2, zoom: "page-width" }),
		).toBe(once);
		expect(setFileNodePdfPosition(tree, "zzz", { page: 2, zoom: 1 })).toBe(
			tree,
		);
	});
});

describe("clearAgentSessions", () => {
	it("drops every pane's session and keeps its Agent", () => {
		const tree: PaneNode = {
			type: "split",
			id: "s",
			direction: "horizontal",
			ratio: 0.5,
			first: {
				type: "terminal",
				id: "a",
				ptyId: "",
				agentId: "claude",
				agentSessionId: "s1",
			},
			second: {
				type: "terminal",
				id: "b",
				ptyId: "",
				agentId: "codex",
				agentSessionId: "s2",
			},
		};
		const cleared = clearAgentSessions(tree);
		expect(JSON.stringify(cleared)).not.toContain("agentSessionId");
		expect(cleared.type === "split" && cleared.first).toMatchObject({
			agentId: "claude",
		});
		expect(clearAgentSessions(cleared)).toBe(cleared);
	});
});
