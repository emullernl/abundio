// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from "vitest";

const {
	check,
	download,
	installNow,
	status,
	setAutoCheck,
	setBeta,
	provision,
	releaseNotes,
} = vi.hoisted(() => ({
	releaseNotes: vi.fn(),
	check: vi.fn(),
	download: vi.fn(),
	installNow: vi.fn(),
	status: vi.fn(),
	setAutoCheck: vi.fn(() => Promise.resolve()),
	setBeta: vi.fn(() => Promise.resolve()),
	provision: vi.fn(() => Promise.resolve()),
}));

vi.mock("../../lib/ipc", () => ({
	// updateStore + settingsStore both import from ipc; provide both surfaces.
	updates: {
		check,
		download,
		installNow,
		status,
		setAutoCheck,
		setBeta,
		releaseNotes,
		onUpdateAvailable: vi.fn(),
		onDownloadProgress: vi.fn(),
	},
	agentSkill: {
		provision: vi.fn(() => Promise.resolve()),
		provisionStartup: vi.fn(() => Promise.resolve()),
		status: vi.fn(() => Promise.resolve([])),
	},
	agentHooks: { provision },
}));

import { useSettingsStore } from "../settingsStore";
import {
	isDownloadingElsewhere,
	OPEN_CHECK_THROTTLE_MS,
	useUpdateStore,
} from "../updateStore";

/** The exact string the frontend receives: `AbundioError` serializes through
 *  `Display`. Pinned on the Rust side by `update_downloading_display_carries_its_code`. */
const DOWNLOADING_REFUSAL =
	"E_UPDATE_DOWNLOADING: an update is already downloading";

const info = (version: string) => ({
	version,
	currentVersion: "1.0.0",
	body: null,
	date: null,
	beta: false,
});

const NOTHING = { staged: null, available: null };
const stagedOnly = (version: string) => ({
	staged: info(version),
	available: null,
});
const availableOnly = (version: string) => ({
	staged: null,
	available: info(version),
});

function reset() {
	useUpdateStore.setState({
		status: "idle",
		info: null,
		staged: null,
		downloaded: 0,
		total: null,
		error: null,
		dismissed: false,
		lastCheckedAt: null,
		notes: null,
		notesStatus: "idle",
		notesRefreshedFor: null,
	});
	useSettingsStore.setState({
		skippedUpdateVersion: null,
		updateSnoozedUntil: null,
	});
	vi.clearAllMocks();
}

const HOUR_MS = 60 * 60 * 1000;

describe("updateStore", () => {
	beforeEach(reset);

	it("setAvailable surfaces a new update", () => {
		useUpdateStore.getState().setAvailable(info("1.4.0"));
		const s = useUpdateStore.getState();
		expect(s.status).toBe("available");
		expect(s.info?.version).toBe("1.4.0");
		expect(s.dismissed).toBe(false);
	});

	it("setAvailable ignores a skipped version", () => {
		useSettingsStore.setState({ skippedUpdateVersion: "1.4.0" });
		useUpdateStore.getState().setAvailable(info("1.4.0"));
		expect(useUpdateStore.getState().status).toBe("idle");
	});

	it("manual check with no update reports up to date", async () => {
		check.mockResolvedValueOnce(null);
		await useUpdateStore.getState().check({ manual: true });
		expect(useUpdateStore.getState().status).toBe("uptodate");
	});

	it("auto check suppresses a skipped version", async () => {
		useSettingsStore.setState({ skippedUpdateVersion: "1.4.0" });
		check.mockResolvedValueOnce(info("1.4.0"));
		await useUpdateStore.getState().check();
		expect(useUpdateStore.getState().status).toBe("idle");
	});

	it("manual check surfaces even a skipped version", async () => {
		useSettingsStore.setState({ skippedUpdateVersion: "1.4.0" });
		check.mockResolvedValueOnce(info("1.4.0"));
		await useUpdateStore.getState().check({ manual: true });
		expect(useUpdateStore.getState().status).toBe("available");
	});

	it("skipVersion persists the version and dismisses the prompt", () => {
		useUpdateStore.getState().setAvailable(info("1.4.0"));
		useUpdateStore.getState().skipVersion();
		expect(useSettingsStore.getState().skippedUpdateVersion).toBe("1.4.0");
		expect(useUpdateStore.getState().dismissed).toBe(true);
	});

	it("dismissLater snoozes ~24h and dismisses the prompt", () => {
		useUpdateStore.getState().setAvailable(info("1.4.0"));
		const before = Date.now();
		useUpdateStore.getState().dismissLater();
		const until = useSettingsStore.getState().updateSnoozedUntil;
		expect(until).not.toBeNull();
		// ~24h out, allowing a little slack for clock movement during the test.
		expect(until).toBeGreaterThanOrEqual(before + 24 * HOUR_MS - 1000);
		expect(until).toBeLessThanOrEqual(Date.now() + 24 * HOUR_MS + 1000);
		expect(useUpdateStore.getState().dismissed).toBe(true);
	});

	it("setAvailable ignores updates while snoozed", () => {
		useSettingsStore.setState({ updateSnoozedUntil: Date.now() + HOUR_MS });
		useUpdateStore.getState().setAvailable(info("1.4.0"));
		expect(useUpdateStore.getState().status).toBe("idle");
	});

	it("setAvailable surfaces updates once the snooze has expired", () => {
		useSettingsStore.setState({ updateSnoozedUntil: Date.now() - HOUR_MS });
		useUpdateStore.getState().setAvailable(info("1.4.0"));
		expect(useUpdateStore.getState().status).toBe("available");
	});

	it("auto check suppresses while snoozed", async () => {
		useSettingsStore.setState({ updateSnoozedUntil: Date.now() + HOUR_MS });
		check.mockResolvedValueOnce(info("1.4.0"));
		await useUpdateStore.getState().check();
		expect(useUpdateStore.getState().status).toBe("idle");
	});

	it("manual check surfaces even while snoozed", async () => {
		useSettingsStore.setState({ updateSnoozedUntil: Date.now() + HOUR_MS });
		check.mockResolvedValueOnce(info("1.4.0"));
		await useUpdateStore.getState().check({ manual: true });
		expect(useUpdateStore.getState().status).toBe("available");
	});

	it("download transitions available → downloading → ready", async () => {
		let resolveDownload: () => void = () => {};
		download.mockImplementationOnce(
			() =>
				new Promise<void>((r) => {
					resolveDownload = r;
				}),
		);
		useUpdateStore.getState().setAvailable(info("1.4.0"));
		const p = useUpdateStore.getState().download();
		expect(useUpdateStore.getState().status).toBe("downloading");
		resolveDownload();
		await p;
		expect(useUpdateStore.getState().status).toBe("ready");
		expect(useUpdateStore.getState().staged?.version).toBe("1.4.0");
	});

	it("setAvailable keeps an older downloaded release", () => {
		useUpdateStore.setState({
			status: "ready",
			info: info("1.4.0"),
			staged: info("1.4.0"),
		});
		useUpdateStore.getState().setAvailable(info("1.5.0"));
		const s = useUpdateStore.getState();
		expect(s.status).toBe("available");
		expect(s.info?.version).toBe("1.5.0");
		expect(s.staged?.version).toBe("1.4.0");
	});

	// The prompt's Window may not have seen a download that finished
	// elsewhere, so it asks Rust which release is staged.
	it("setAvailable adopts the staged release Rust holds", async () => {
		useUpdateStore.setState({ staged: info("1.4.0") });
		status.mockResolvedValueOnce({
			staged: info("1.4.1"),
			available: info("1.5.0"),
		});
		useUpdateStore.getState().setAvailable(info("1.5.0"));
		await vi.waitFor(() =>
			expect(useUpdateStore.getState().staged?.version).toBe("1.4.1"),
		);
	});

	// A check swapped the offer for a newer release just before Install.
	it("download records the release Rust downloaded, not the one shown", async () => {
		useUpdateStore.setState({ status: "available", info: info("1.4.0") });
		download.mockResolvedValueOnce(undefined);
		status.mockResolvedValueOnce(stagedOnly("1.5.0"));
		await useUpdateStore.getState().download();
		const s = useUpdateStore.getState();
		expect(s.status).toBe("ready");
		expect(s.staged?.version).toBe("1.5.0");
		expect(s.info?.version).toBe("1.5.0");
	});

	// The download may have finished in another Window; Rust knows.
	it("a check that finds nothing newer asks Rust what is downloaded", async () => {
		check.mockResolvedValueOnce(null);
		status.mockResolvedValueOnce(stagedOnly("1.4.0"));
		await useUpdateStore.getState().check({ manual: true });
		const s = useUpdateStore.getState();
		expect(s.status).toBe("ready");
		expect(s.info?.version).toBe("1.4.0");
	});

	it("a check that finds nothing newer offers the downloaded release", async () => {
		useUpdateStore.setState({ status: "error", staged: info("1.4.0") });
		check.mockResolvedValueOnce(null);
		status.mockResolvedValueOnce(stagedOnly("1.4.0"));
		await useUpdateStore.getState().check({ manual: true });
		const s = useUpdateStore.getState();
		expect(s.status).toBe("ready");
		expect(s.info?.version).toBe("1.4.0");
	});
});

describe("updateStore.hydrate", () => {
	beforeEach(reset);

	it("adopts a staged update as ready", async () => {
		status.mockResolvedValueOnce(stagedOnly("1.4.0"));
		await useUpdateStore.getState().hydrate();
		expect(useUpdateStore.getState().status).toBe("ready");
		expect(useUpdateStore.getState().info?.version).toBe("1.4.0");
	});

	it("adopts a checked-but-undownloaded update as available", async () => {
		status.mockResolvedValueOnce(availableOnly("1.4.0"));
		await useUpdateStore.getState().hydrate();
		expect(useUpdateStore.getState().status).toBe("available");
	});

	it("adopts both a downloaded and a newer available release", async () => {
		status.mockResolvedValueOnce({
			staged: info("1.4.0"),
			available: info("1.5.0"),
		});
		await useUpdateStore.getState().hydrate();
		const s = useUpdateStore.getState();
		expect(s.status).toBe("available");
		expect(s.info?.version).toBe("1.5.0");
		expect(s.staged?.version).toBe("1.4.0");
	});

	// A later check found nothing newer (the release was pulled), so Rust
	// dropped it. The offer on screen must go too.
	it("clears an offer Rust no longer holds", async () => {
		useUpdateStore.setState({ status: "available", info: info("1.4.0") });
		status.mockResolvedValueOnce(NOTHING);
		await useUpdateStore.getState().hydrate();
		const s = useUpdateStore.getState();
		expect(s.status).toBe("idle");
		expect(s.info).toBeNull();
	});

	it("leaves the store alone when Rust holds nothing", async () => {
		status.mockResolvedValueOnce(NOTHING);
		await useUpdateStore.getState().hydrate();
		expect(useUpdateStore.getState().status).toBe("idle");
	});

	// The prompt is a notification: "Skip this version" and "Later" must survive
	// a hydrate, or opening a new Window would silently defeat them.
	it("respects a skipped version when suppression is on", async () => {
		status.mockResolvedValueOnce(stagedOnly("1.4.0"));
		useSettingsStore.setState({ skippedUpdateVersion: "1.4.0" });
		await useUpdateStore.getState().hydrate({ respectSuppression: true });
		expect(useUpdateStore.getState().status).toBe("idle");
	});

	// A skipped newer release must not hide a downloaded one that still
	// installs on quit.
	it("falls back to the staged release when only the newer one is skipped", async () => {
		status.mockResolvedValueOnce({
			staged: info("1.4.0"),
			available: info("1.5.0"),
		});
		useSettingsStore.setState({ skippedUpdateVersion: "1.5.0" });
		await useUpdateStore.getState().hydrate({ respectSuppression: true });
		const s = useUpdateStore.getState();
		expect(s.status).toBe("ready");
		expect(s.info?.version).toBe("1.4.0");
	});

	it("shows nothing when the newer release is skipped and nothing is staged", async () => {
		status.mockResolvedValueOnce(availableOnly("1.5.0"));
		useSettingsStore.setState({ skippedUpdateVersion: "1.5.0" });
		await useUpdateStore.getState().hydrate({ respectSuppression: true });
		expect(useUpdateStore.getState().status).toBe("idle");
	});

	it("respects an active snooze when suppression is on", async () => {
		status.mockResolvedValueOnce(stagedOnly("1.4.0"));
		useSettingsStore.setState({ updateSnoozedUntil: Date.now() + HOUR_MS });
		await useUpdateStore.getState().hydrate({ respectSuppression: true });
		expect(useUpdateStore.getState().status).toBe("idle");
	});

	// The Settings section is a status display, not a notification — it must
	// report the truth even while the prompt is silenced.
	it("ignores suppression when asked to", async () => {
		status.mockResolvedValueOnce(stagedOnly("1.4.0"));
		useSettingsStore.setState({
			skippedUpdateVersion: "1.4.0",
			updateSnoozedUntil: Date.now() + HOUR_MS,
		});
		await useUpdateStore.getState().hydrate({ respectSuppression: false });
		expect(useUpdateStore.getState().status).toBe("ready");
	});

	// A snapshot is staler than work this Window is already doing.
	// No queued `status` value on purpose: these two must not reach the IPC at
	// all, and an unconsumed `...Once` would spill into the next test.
	it("does not clobber a download already in flight", async () => {
		useUpdateStore.setState({ status: "downloading", info: info("1.4.0") });
		await useUpdateStore.getState().hydrate();
		expect(useUpdateStore.getState().status).toBe("downloading");
		expect(status).not.toHaveBeenCalled();
	});

	it("does not clobber a check already in flight", async () => {
		useUpdateStore.setState({ status: "checking" });
		await useUpdateStore.getState().hydrate();
		expect(useUpdateStore.getState().status).toBe("checking");
		expect(status).not.toHaveBeenCalled();
	});

	// The guard has to hold across the IPC round-trip too: a download started
	// while `updates.status()` was still in flight must survive the reply.
	it("does not clobber a download started during the round-trip", async () => {
		let resolveStatus: (v: unknown) => void = () => {};
		status.mockImplementationOnce(
			() =>
				new Promise((r) => {
					resolveStatus = r;
				}),
		);
		download.mockImplementationOnce(() => new Promise<void>(() => {}));

		useUpdateStore.setState({ status: "available", info: info("1.4.0") });
		const hydrating = useUpdateStore.getState().hydrate();
		// The user clicks Install before the status reply lands.
		useUpdateStore.getState().download();
		expect(useUpdateStore.getState().status).toBe("downloading");

		resolveStatus(availableOnly("1.4.0"));
		await hydrating;
		expect(useUpdateStore.getState().status).toBe("downloading");
	});

	it("swallows a failed status call", async () => {
		status.mockRejectedValueOnce(new Error("no updater"));
		await useUpdateStore.getState().hydrate();
		expect(useUpdateStore.getState().status).toBe("idle");
		expect(useUpdateStore.getState().error).toBeNull();
	});
});

describe("updateStore.checkOnOpen (issue #200)", () => {
	beforeEach(() => {
		reset();
		vi.useRealTimers();
	});

	it("checks when Rust holds nothing, and reports up to date", async () => {
		status.mockResolvedValue(NOTHING);
		check.mockResolvedValue(null);
		await useUpdateStore.getState().checkOnOpen();
		expect(check).toHaveBeenCalledTimes(1);
		expect(useUpdateStore.getState().status).toBe("uptodate");
	});

	// ADR-0014 addendum: the Update is the newest release, so a held one does
	// not stop the check. It stays on screen while the check runs.
	it.each([
		["available", availableOnly("1.4.0")],
		["ready", stagedOnly("1.4.0")],
	] as const)("still checks when Rust holds an update %s", async (state, held) => {
		status.mockResolvedValue(held);
		let resolveCheck: (v: unknown) => void = () => {};
		check.mockImplementationOnce(
			() =>
				new Promise((r) => {
					resolveCheck = r;
				}),
		);
		const opening = useUpdateStore.getState().checkOnOpen();
		await vi.waitFor(() => expect(check).toHaveBeenCalledTimes(1));
		expect(useUpdateStore.getState().status).toBe(state);
		resolveCheck(null);
		await opening;
		expect(useUpdateStore.getState().status).toBe(state);
		expect(useUpdateStore.getState().lastCheckedAt).not.toBeNull();
	});

	it("adopts a newer release found while one is downloaded", async () => {
		status.mockResolvedValueOnce(stagedOnly("1.4.0")).mockResolvedValueOnce({
			staged: info("1.4.0"),
			available: info("1.5.0"),
		});
		check.mockResolvedValueOnce(info("1.5.0"));
		await useUpdateStore.getState().checkOnOpen();
		const s = useUpdateStore.getState();
		expect(s.status).toBe("available");
		expect(s.info?.version).toBe("1.5.0");
		expect(s.staged?.version).toBe("1.4.0");
	});

	it("reports up to date when the held release was pulled", async () => {
		status
			.mockResolvedValueOnce(availableOnly("1.4.0"))
			.mockResolvedValueOnce(NOTHING);
		check.mockResolvedValueOnce(null);
		await useUpdateStore.getState().checkOnOpen();
		expect(useUpdateStore.getState().status).toBe("uptodate");
	});

	it("keeps the held update when the check fails", async () => {
		status.mockResolvedValue(availableOnly("1.4.0"));
		check.mockRejectedValueOnce("offline");
		await useUpdateStore.getState().checkOnOpen();
		const s = useUpdateStore.getState();
		expect(s.status).toBe("available");
		expect(s.error).toBeNull();
		expect(s.lastCheckedAt).not.toBeNull();
	});

	it("respects the throttle while an update is held", async () => {
		status.mockResolvedValue(availableOnly("1.4.0"));
		useUpdateStore.setState({ lastCheckedAt: Date.now() });
		await useUpdateStore.getState().checkOnOpen();
		expect(check).not.toHaveBeenCalled();
	});

	it("checks and shows a skipped or snoozed version", async () => {
		useSettingsStore.setState({
			skippedUpdateVersion: "1.4.0",
			updateSnoozedUntil: Date.now() + HOUR_MS,
		});
		status.mockResolvedValue(NOTHING);
		check.mockResolvedValue(info("1.4.0"));
		await useUpdateStore.getState().checkOnOpen();
		const s = useUpdateStore.getState();
		expect(s.status).toBe("available");
		expect(s.info?.version).toBe("1.4.0");
	});

	it("skips a repeat check within the throttle, checks after it", async () => {
		vi.useFakeTimers();
		vi.setSystemTime(new Date("2026-01-01T00:00:00Z"));
		status.mockResolvedValue(NOTHING);
		check.mockResolvedValue(null);
		await useUpdateStore.getState().checkOnOpen();
		expect(check).toHaveBeenCalledTimes(1);

		vi.setSystemTime(Date.now() + OPEN_CHECK_THROTTLE_MS - 1);
		await useUpdateStore.getState().checkOnOpen();
		expect(check).toHaveBeenCalledTimes(1);

		vi.setSystemTime(Date.now() + 1);
		await useUpdateStore.getState().checkOnOpen();
		expect(check).toHaveBeenCalledTimes(2);
		vi.useRealTimers();
	});

	it("records the download refusal without throttling the next visit", async () => {
		status.mockResolvedValue(NOTHING);
		check.mockRejectedValue(DOWNLOADING_REFUSAL);
		await useUpdateStore.getState().checkOnOpen();
		const s = useUpdateStore.getState();
		expect(isDownloadingElsewhere(s.error)).toBe(true);
		// Not throttled: the next visit must pick up the staged update.
		expect(s.lastCheckedAt).toBeNull();
	});

	it("surfaces any other check failure", async () => {
		status.mockResolvedValue(NOTHING);
		check.mockRejectedValue("offline");
		await useUpdateStore.getState().checkOnOpen();
		const s = useUpdateStore.getState();
		expect(s.status).toBe("error");
		expect(s.error).toBe("offline");
	});

	it("isDownloadingElsewhere matches only the refusal", () => {
		expect(isDownloadingElsewhere(DOWNLOADING_REFUSAL)).toBe(true);
		expect(isDownloadingElsewhere("offline")).toBe(false);
		expect(isDownloadingElsewhere(null)).toBe(false);
	});
});

describe("updateStore.check sets lastCheckedAt", () => {
	beforeEach(reset);

	it.each([
		["up to date", () => check.mockResolvedValue(null)],
		["available", () => check.mockResolvedValue(info("1.4.0"))],
		["error", () => check.mockRejectedValue("offline")],
	])("on %s", async (_label, arrange) => {
		arrange();
		const before = Date.now();
		await useUpdateStore.getState().check({ manual: true });
		expect(useUpdateStore.getState().lastCheckedAt).toBeGreaterThanOrEqual(
			before,
		);
	});
});

describe("updateStore.setBetaUpdates (ADR-0092)", () => {
	beforeEach(() => {
		reset();
		check.mockReset();
		status.mockReset();
		setBeta.mockClear();
	});

	it("takes a beta off offer when the channel is left", async () => {
		useUpdateStore.setState({
			status: "available",
			info: info("1.4.0-beta.1"),
			lastCheckedAt: Date.now(),
		});
		// Rust drops it as soon as it hears the choice.
		status.mockResolvedValue(NOTHING);
		check.mockResolvedValue(null);
		await useUpdateStore.getState().setBetaUpdates(false);
		expect(setBeta).toHaveBeenCalledWith(false, true);
		// The 5-minute limit on opening the page does not apply.
		expect(check).toHaveBeenCalledTimes(1);
		expect(useUpdateStore.getState().status).toBe("uptodate");
	});

	it("keeps a downloaded beta, which still installs on quit", async () => {
		status.mockResolvedValue(stagedOnly("1.4.0-beta.1"));
		check.mockResolvedValue(null);
		await useUpdateStore.getState().setBetaUpdates(false);
		expect(useUpdateStore.getState().status).toBe("ready");
	});

	it("leaves a download in progress alone", async () => {
		useUpdateStore.setState({ status: "downloading" });
		await useUpdateStore.getState().setBetaUpdates(false);
		expect(setBeta).toHaveBeenCalledWith(false, true);
		expect(check).not.toHaveBeenCalled();
	});
});

describe("updateStore.refreshNotesIfStale", () => {
	const note = (version: string) => ({
		version,
		body: "",
		publishedAt: null,
		url: "",
		beta: false,
	});

	beforeEach(() => {
		reset();
		releaseNotes.mockResolvedValue({ releases: [], hasMore: false });
	});

	function offer(state: "available" | "ready", versions: string[]) {
		useUpdateStore.setState({
			status: state,
			info: info("1.4.0"),
			notes: { releases: versions.map(note), hasMore: false },
			notesStatus: "loaded",
		});
	}

	it.each([
		"available",
		"ready",
	] as const)("refreshes once when a %s version is missing, and not again", (state) => {
		offer(state, ["1.3.0"]);
		useUpdateStore.getState().refreshNotesIfStale();
		expect(releaseNotes).toHaveBeenCalledWith(true);
		// A remount (or a list GitHub still lacks it in) does not refresh again.
		useUpdateStore.setState({ notesStatus: "loaded" });
		useUpdateStore.getState().refreshNotesIfStale();
		expect(releaseNotes).toHaveBeenCalledTimes(1);
	});

	it("does nothing when the notes include the version", () => {
		offer("available", ["1.4.0", "1.3.0"]);
		useUpdateStore.getState().refreshNotesIfStale();
		expect(releaseNotes).not.toHaveBeenCalled();
	});

	it("waits while a fetch is in flight", () => {
		offer("available", ["1.3.0"]);
		useUpdateStore.setState({ notesStatus: "loading" });
		useUpdateStore.getState().refreshNotesIfStale();
		expect(releaseNotes).not.toHaveBeenCalled();
	});

	it("does nothing without an offer", () => {
		offer("available", ["1.3.0"]);
		useUpdateStore.setState({ status: "uptodate" });
		useUpdateStore.getState().refreshNotesIfStale();
		expect(releaseNotes).not.toHaveBeenCalled();
	});
});
