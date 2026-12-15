import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const { check, status, releaseNotes, setBeta, appVersion } = vi.hoisted(() => ({
	setBeta: vi.fn(),
	appVersion: vi.fn(),
	check: vi.fn(),
	status: vi.fn(),
	releaseNotes: vi.fn(),
}));

vi.mock("../../../lib/ipc", () => ({
	updates: {
		check,
		status,
		releaseNotes: (refresh: boolean) => releaseNotes(refresh),
		markVersionSeen: () => Promise.resolve(),
		setAutoCheck: () => Promise.resolve(),
		setBeta,
		onDownloadProgress: () => Promise.resolve(() => {}),
		appVersion,
	},
	agentSkill: {
		provision: vi.fn(() => Promise.resolve()),
		provisionStartup: vi.fn(() => Promise.resolve()),
		status: vi.fn(() => Promise.resolve([])),
	},
	agentHooks: { provision: () => Promise.resolve() },
}));
vi.mock("@tauri-apps/plugin-shell", () => ({ open: () => Promise.resolve() }));
vi.mock("../../../lib/themes", () => ({
	applyTheme: vi.fn(),
	getTheme: () => ({
		variant: "dark",
		ui: {},
		terminal: { background: "#000" },
	}),
	themeList: () => [],
}));
vi.mock("../ReleaseNotesMarkdown", () => ({
	ReleaseNotesMarkdown: ({ body }: { body: string }) => <div>{body}</div>,
}));

import { useSettingsStore } from "../../../stores/settingsStore";
import { useUpdateStore } from "../../../stores/updateStore";
import { UpdatesSection } from "../UpdatesSection";

const note = (version: string) => ({
	version,
	body: `notes for ${version}`,
	publishedAt: null,
	url: `https://example.test/${version}`,
	beta: version.includes("-beta."),
});

let container: HTMLDivElement;
// biome-ignore lint/suspicious/noExplicitAny: React 19 root handle
let root: any;

async function mount() {
	container = document.createElement("div");
	document.body.appendChild(container);
	root = createRoot(container);
	await act(async () => {
		root.render(<UpdatesSection />);
	});
}

async function unmount() {
	await act(async () => root.unmount());
	container.remove();
}

beforeEach(() => {
	vi.clearAllMocks();
	setBeta.mockResolvedValue(undefined);
	appVersion.mockResolvedValue("1.0.0");
	useSettingsStore.setState({ betaUpdates: null });
	useUpdateStore.setState({
		status: "idle",
		info: null,
		staged: null,
		error: null,
		lastCheckedAt: null,
		notes: null,
		notesStatus: "idle",
		notesRefreshedFor: null,
	});
	status.mockResolvedValue({ staged: null, available: null });
	releaseNotes.mockResolvedValue({ releases: [note("1.0.0")], hasMore: false });
});

afterEach(async () => {
	if (container?.isConnected) await unmount();
});

describe("Get beta versions (ADR-0092)", () => {
	const beta = {
		version: "1.1.0-beta.1",
		currentVersion: "1.0.0",
		body: null,
		date: null,
		beta: true,
	};
	// The switch is the button in the innermost row holding its label.
	const betaSwitch = () =>
		[...container.querySelectorAll("div")]
			.filter((el) => el.textContent?.startsWith("Get beta versions"))
			.map((el) => el.querySelector("button"))
			.filter((el) => el !== null)
			.pop() as HTMLElement;
	const click = (el: HTMLElement) =>
		act(async () => {
			el.click();
		});

	it("marks a running beta in the Version row, and only a beta", async () => {
		check.mockResolvedValue(null);
		await mount();
		expect(container.textContent).not.toContain("(beta)");
		await unmount();
		appVersion.mockResolvedValue("1.1.0-beta.1");
		await mount();
		expect(container.textContent).toContain("v1.1.0-beta.1 (beta)");
	});

	it("switches the channel, then checks at once", async () => {
		check.mockResolvedValue(null);
		await mount();
		check.mockClear();
		check.mockResolvedValue(beta);
		await click(betaSwitch());
		expect(setBeta).toHaveBeenCalledWith(true, true);
		expect(useSettingsStore.getState().betaUpdates).toBe(true);
		expect(check).toHaveBeenCalledTimes(1);
		// A fresh list, not one cached before the beta came out.
		expect(check).toHaveBeenCalledWith(true);
		expect(setBeta.mock.invocationCallOrder[0]).toBeLessThan(
			check.mock.invocationCallOrder[0],
		);
		expect(container.textContent).toContain(
			"Version 1.1.0-beta.1 is available.",
		);
	});

	it("refreshes the release list once, through the check", async () => {
		useSettingsStore.setState({ betaUpdates: true });
		check.mockResolvedValue(null);
		await mount();
		releaseNotes.mockClear();
		const button = [...container.querySelectorAll("button")].find(
			(b) => b.textContent === "Check for updates",
		);
		await click(button as HTMLElement);
		expect(check).toHaveBeenLastCalledWith(true);
		expect(releaseNotes.mock.calls).toEqual([[false]]);
	});

	it("refreshes the notes itself when Rust refused the check", async () => {
		useSettingsStore.setState({ betaUpdates: true });
		check.mockResolvedValue(null);
		await mount();
		releaseNotes.mockClear();
		check.mockRejectedValue("E_UPDATE_DOWNLOADING: already downloading");
		const button = [...container.querySelectorAll("button")].find(
			(b) => b.textContent === "Check for updates",
		);
		await click(button as HTMLElement);
		expect(releaseNotes.mock.calls).toEqual([[true]]);
	});
});

describe("UpdatesSection (issue #200)", () => {
	it("checks for an update on mount, and not again on a quick remount", async () => {
		check.mockResolvedValue(null);
		await mount();
		expect(check).toHaveBeenCalledTimes(1);
		expect(container.textContent).toContain("You're up to date.");

		await unmount();
		await mount();
		expect(check).toHaveBeenCalledTimes(1);
	});

	it("refreshes the notes once when the found version is missing from them", async () => {
		check.mockResolvedValue({
			version: "1.1.0",
			currentVersion: "1.0.0",
			body: null,
			date: null,
			beta: false,
		});
		await mount();
		expect(container.textContent).toContain("Version 1.1.0 is available.");
		expect(releaseNotes).toHaveBeenCalledWith(false);
		expect(releaseNotes).toHaveBeenCalledWith(true);
		// Still missing after the refresh: no loop.
		expect(releaseNotes).toHaveBeenCalledTimes(2);
	});

	it("does not refresh the notes when they already include the found version", async () => {
		releaseNotes.mockResolvedValue({
			releases: [note("1.1.0"), note("1.0.0")],
			hasMore: false,
		});
		check.mockResolvedValue({
			version: "1.1.0",
			currentVersion: "1.0.0",
			body: null,
			date: null,
			beta: false,
		});
		await mount();
		expect(releaseNotes).toHaveBeenCalledTimes(1);
		expect(releaseNotes).toHaveBeenCalledWith(false);
	});

	it("does not refresh the notes again on a remount", async () => {
		check.mockResolvedValue({
			version: "1.1.0",
			currentVersion: "1.0.0",
			body: null,
			date: null,
			beta: false,
		});
		await mount();
		expect(releaseNotes).toHaveBeenCalledWith(true);
		await unmount();
		releaseNotes.mockClear();
		await mount();
		// Only the child's own (cached) mount fetch.
		expect(releaseNotes).toHaveBeenCalledTimes(1);
		expect(releaseNotes).toHaveBeenCalledWith(false);
	});

	it("refreshes the notes for a downloaded update too", async () => {
		status.mockResolvedValue({
			staged: {
				version: "1.1.0",
				currentVersion: "1.0.0",
				body: null,
				date: null,
				beta: false,
			},
			available: null,
		});
		check.mockResolvedValue(null);
		await mount();
		expect(releaseNotes).toHaveBeenCalledWith(true);
	});

	// ADR-0014 addendum: a newer release may be out while one is downloaded.
	it("checks on open even while an update is downloaded", async () => {
		status.mockResolvedValue({
			staged: {
				version: "1.1.0",
				currentVersion: "1.0.0",
				body: null,
				date: null,
				beta: false,
			},
			available: null,
		});
		check.mockResolvedValue(null);
		await mount();
		expect(check).toHaveBeenCalledTimes(1);
		expect(container.textContent).toContain("Update downloaded.");
	});

	it("offers the newer release and says the downloaded one installs on quit", async () => {
		status.mockResolvedValue({
			staged: {
				version: "1.1.0",
				currentVersion: "1.0.0",
				body: null,
				date: null,
				beta: false,
			},
			available: {
				version: "1.2.0",
				currentVersion: "1.0.0",
				body: null,
				date: null,
				beta: false,
			},
		});
		check.mockResolvedValue(null);
		await mount();
		expect(container.textContent).toContain("Version 1.2.0 is available.");
		expect(container.textContent).toContain(
			"v1.1.0 is downloaded and will install when you quit.",
		);
		expect(container.textContent).toContain("Restart now");
	});

	// Restarting mid-download would install the older bundle.
	it("disables the older release's Restart now while the newer one downloads", async () => {
		check.mockResolvedValue(null);
		status.mockResolvedValue({ staged: null, available: null });
		await mount();
		await act(async () => {
			useUpdateStore.setState({
				status: "downloading",
				info: {
					version: "1.2.0",
					currentVersion: "1.0.0",
					body: null,
					date: null,
					beta: false,
				},
				staged: {
					version: "1.1.0",
					currentVersion: "1.0.0",
					body: null,
					date: null,
					beta: false,
				},
			});
		});
		const restart = [...container.querySelectorAll("button")].find(
			(b) => b.textContent === "Restart now",
		);
		expect(restart?.disabled).toBe(true);
	});

	it("shows a download in another window as a neutral line", async () => {
		check.mockRejectedValue(
			"E_UPDATE_DOWNLOADING: an update is already downloading",
		);
		await mount();
		expect(container.textContent).toContain(
			"A download is already in progress in another window.",
		);
		expect(container.textContent).not.toContain("Update check failed");
	});
});
