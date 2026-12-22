// @vitest-environment jsdom
import { describe, expect, it } from "vitest";
import { useHostLinkStore } from "../../stores/hostLinkStore";
import { useJoinedStore } from "../../stores/joinedStore";
import { useProfileStore } from "../../stores/profileStore";
import { useWorkspaceStore } from "../../stores/workspaceStore";
import {
	assertWorkspaceReachable,
	tabUnreachable,
	UnreachableError,
	unreachableReason,
	workspaceUnreachable,
} from "../workspaceReach";

describe("unreachableReason (ADR-0097)", () => {
	it("is nothing for this computer's own Workspaces", () => {
		expect(unreachableReason({ remote: null, joined: null })).toBeNull();
	});

	it("names a remote Window's Host while its link is down or not caught up", () => {
		expect(
			unreachableReason({
				remote: { hostName: "box", online: false },
				joined: null,
			}),
		).toBe("Not connected to box");
		expect(
			unreachableReason({
				remote: { hostName: "box", online: true },
				joined: null,
			}),
		).toBeNull();
	});

	it("names a Joined profile's Host unless its link is online", () => {
		const joined = (link: Parameters<typeof unreachableReason>[0]["joined"]) =>
			unreachableReason({ remote: null, joined: link });
		expect(joined({ hostName: "box", link: undefined })).toBe(
			"Not connected to box",
		);
		expect(joined({ hostName: "box", link: { state: "connecting" } })).toBe(
			"Not connected to box",
		);
		expect(joined({ hostName: "box", link: { state: "online" } })).toBeNull();
	});
});

describe("workspaceUnreachable", () => {
	it("reads a Joined Workspace's link, and its Tabs follow", () => {
		useProfileStore.setState({ remote: null });
		useWorkspaceStore.setState({
			workspaces: [
				{
					id: "j",
					name: "j",
					joined: { hostId: "h" },
					tabs: [{ id: "t", workspaceId: "j", layoutJson: "{}" }],
				},
				{ id: "l", name: "l", tabs: [] },
			] as never,
		});
		useJoinedStore.setState({
			entries: [{ hostId: "h", hostName: "box" }] as never,
			links: { h: { state: "offline", reason: "x", signIn: false } },
		});
		expect(workspaceUnreachable("j")).toBe("Not connected to box");
		expect(tabUnreachable("t")).toBe("Not connected to box");
		expect(workspaceUnreachable("l")).toBeNull();
		expect(() => assertWorkspaceReachable("j")).toThrow(UnreachableError);
		useJoinedStore.setState({ links: { h: { state: "online" } } });
		expect(workspaceUnreachable("j")).toBeNull();
	});

	it('reads a remote Window\'s link, counting "back" as not connected', () => {
		useProfileStore.setState({
			remote: { hostId: "h", hostName: "box" } as never,
		});
		useHostLinkStore.setState({ link: { state: "back" } } as never);
		expect(workspaceUnreachable("l")).toBe("Not connected to box");
		useHostLinkStore.setState({ link: { state: "online" } } as never);
		expect(workspaceUnreachable("l")).toBeNull();
		useProfileStore.setState({ remote: null });
	});
});
