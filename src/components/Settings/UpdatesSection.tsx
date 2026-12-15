import { useEffect, useState } from "react";
import { updates, updates as updatesIpc } from "../../lib/ipc";
import { betaUpdatesOn, isBetaVersion } from "../../lib/releaseNotes";
import { useSettingsStore } from "../../stores/settingsStore";
import {
	isDownloadingElsewhere,
	useUpdateStore,
} from "../../stores/updateStore";
import { ConfirmDialog } from "../ConfirmDialog";
import { secondaryButtonClass } from "../PromptActions/fieldStyles";
import { SectionLabel, ToggleRow } from "./primitives";
import { ReleaseNotesSection } from "./ReleaseNotesSection";

export function UpdatesSection() {
	const status = useUpdateStore((s) => s.status);
	const info = useUpdateStore((s) => s.info);
	const error = useUpdateStore((s) => s.error);
	const downloaded = useUpdateStore((s) => s.downloaded);
	const total = useUpdateStore((s) => s.total);
	const check = useUpdateStore((s) => s.check);
	const download = useUpdateStore((s) => s.download);
	const installNow = useUpdateStore((s) => s.installNow);
	const checkOnOpen = useUpdateStore((s) => s.checkOnOpen);
	const fetchNotes = useUpdateStore((s) => s.fetchNotes);
	const refreshNotesIfStale = useUpdateStore((s) => s.refreshNotesIfStale);
	const notes = useUpdateStore((s) => s.notes);
	const notesStatus = useUpdateStore((s) => s.notesStatus);
	const staged = useUpdateStore((s) => s.staged);
	const [confirmRestart, setConfirmRestart] = useState(false);
	const autoCheck = useSettingsStore((s) => s.autoCheckUpdatesEnabled);
	const setAutoCheck = useSettingsStore((s) => s.setAutoCheckUpdatesEnabled);
	const betaChoice = useSettingsStore((s) => s.betaUpdates);
	const setBetaUpdates = useUpdateStore((s) => s.setBetaUpdates);

	const setProgress = useUpdateStore((s) => s.setProgress);

	const [currentVersion, setCurrentVersion] = useState<string>("");
	useEffect(() => {
		updates
			.appVersion()
			.then(setCurrentVersion)
			.catch(() => setCurrentVersion(""));
	}, []);

	const betaOn = betaUpdatesOn(betaChoice, currentVersion);

	// The Settings window is its own JS context and its store starts empty, so
	// adopt the app-global Rust updater state on mount — otherwise a download
	// started from a Profile Window's prompt is invisible here, and clicking
	// "Check for updates" would re-download a bundle we already have staged.
	// Unlike the prompt, this hydrate ignores skip/snooze: this is a status
	// display, and it already renders its own "Snoozed until…" row.
	//
	// When Rust holds nothing, it also checks, as if "Check for updates" had
	// been clicked. Rust only learns of a release from the background loop (every
	// 6h, and only with auto-check on), while the notes below are fetched on
	// every visit — so without this the page could list a release in its notes
	// yet never offer it (issue #200).
	useEffect(() => {
		checkOnOpen();
	}, [checkOnOpen]);

	// A check can find a release newer than the hourly-cached notes list. The
	// deps only say *when* to look again; the store decides from live state,
	// which matters because ReleaseNotesSection's mount fetch (a child effect,
	// so it runs first) has already moved `notesStatus` past this render's value.
	// biome-ignore lint/correctness/useExhaustiveDependencies: re-run triggers
	useEffect(() => {
		refreshNotesIfStale();
	}, [status, info, notes, notesStatus, refreshNotesIfStale]);

	// The Settings window is its own JS context, so it needs its own progress
	// listener for downloads kicked off from here (the Rust emit is global).
	useEffect(() => {
		const unlisten = updatesIpc.onDownloadProgress(({ downloaded, total }) => {
			setProgress(downloaded, total);
		});
		return () => {
			unlisten.then((fn) => fn()).catch(() => {});
		};
	}, [setProgress]);

	const pct =
		total && total > 0
			? Math.min(100, Math.round((downloaded / total) * 100))
			: null;

	// Rust refuses a check while another Window downloads and never reports
	// that download, so say so plainly rather than as a red failure.
	const downloadingElsewhere =
		status === "error" && isDownloadingElsewhere(error);

	const statusText = (() => {
		switch (status) {
			case "checking":
				return "Checking for updates…";
			case "uptodate":
				return "You're up to date.";
			case "available":
				return info
					? `Version ${info.version} is available.`
					: "Update available.";
			case "downloading":
				return `Downloading…${pct != null ? ` ${pct}%` : ""}`;
			case "ready":
				return "Update downloaded. It installs the next time you quit Abundio — or restart now.";
			case "error":
				if (downloadingElsewhere) {
					return "A download is already in progress in another window.";
				}
				return error ? `Update check failed: ${error}` : "Update check failed.";
			default:
				return "";
		}
	})();

	const busy = status === "checking" || status === "downloading";

	// An older release can stay downloaded while a newer one is offered: it
	// still installs on quit until the newer one finishes downloading
	// (ADR-0014 addendum). In "ready" it is the release on offer, so the main
	// row already covers it.
	const olderStaged =
		staged && status !== "ready" && staged.version !== info?.version
			? staged
			: null;

	// Update-prompt suppression (ADR-0014) was set-only: "Skip this version" and
	// "Later" had no undo anywhere in the UI. Evaluated at render — the page
	// mounts on a nav click, so a snooze that lapses while it is open simply
	// disappears the next time you come back. No timer.
	const skippedVersion = useSettingsStore((s) => s.skippedUpdateVersion);
	const snoozedUntil = useSettingsStore((s) => s.updateSnoozedUntil);
	const setSkippedVersion = useSettingsStore((s) => s.setSkippedUpdateVersion);
	const setSnoozedUntil = useSettingsStore((s) => s.setUpdateSnoozedUntil);
	const snoozeActive = snoozedUntil != null && snoozedUntil > Date.now();
	const suppression = skippedVersion
		? `Skipping v${skippedVersion}`
		: snoozeActive && snoozedUntil != null
			? `Snoozed until ${new Date(snoozedUntil).toLocaleString()}`
			: null;

	return (
		<>
			<div className="flex flex-col gap-5 flex-1 min-h-0 overflow-y-auto">
				<div>
					<SectionLabel>Version</SectionLabel>
					<div
						className="flex items-center justify-between rounded-lg"
						style={{
							padding: "12px 14px",
							backgroundColor: "var(--bg-primary)",
							border: "1px solid var(--border)",
						}}
					>
						<div>
							<div style={{ fontSize: 13, color: "var(--fg-primary)" }}>
								Abundio
							</div>
							<div
								className="font-mono"
								style={{
									fontSize: 11,
									color: "var(--fg-secondary)",
									marginTop: 2,
								}}
							>
								{currentVersion
									? `v${currentVersion}${isBetaVersion(currentVersion) ? " (beta)" : ""}`
									: "—"}
							</div>
						</div>
						{status === "ready" ? (
							<button
								type="button"
								onClick={() => setConfirmRestart(true)}
								className="rounded-md transition-colors font-medium"
								style={{
									fontSize: 12,
									padding: "7px 12px",
									color: "var(--fg-primary)",
									backgroundColor: "var(--bg-tertiary)",
									border: "1px solid var(--border)",
								}}
							>
								Restart now
							</button>
						) : status === "available" ? (
							<button
								type="button"
								onClick={() => download()}
								className="rounded-md transition-colors font-medium"
								style={{
									fontSize: 12,
									padding: "7px 12px",
									color: "white",
									backgroundColor: "var(--accent)",
								}}
							>
								Install update
							</button>
						) : (
							<button
								type="button"
								onClick={() => {
									// A manual check is the user asking for the current
									// truth, so spend a request rather than serving the
									// hourly cache. On the Beta channel the check reads
									// the same list: refresh it there, once, and let the
									// notes share it. Rust refuses the check while another
									// Window downloads, before reading the list.
									const checked = check({ manual: true, refresh: true });
									if (betaOn)
										checked.then(() =>
											fetchNotes({
												refresh: isDownloadingElsewhere(
													useUpdateStore.getState().error,
												),
											}),
										);
									else fetchNotes({ refresh: true });
								}}
								disabled={busy}
								className="rounded-md transition-colors"
								style={{
									fontSize: 12,
									padding: "7px 12px",
									color: busy ? "var(--fg-secondary)" : "var(--fg-primary)",
									backgroundColor: "var(--bg-tertiary)",
									border: "1px solid var(--border)",
									cursor: busy ? "default" : "pointer",
									opacity: busy ? 0.6 : 1,
								}}
							>
								{status === "checking" ? "Checking…" : "Check for updates"}
							</button>
						)}
					</div>
					{statusText && (
						<div
							style={{
								fontSize: 12,
								color:
									status === "error" && !downloadingElsewhere
										? "var(--error)"
										: "var(--fg-secondary)",
								marginTop: 8,
								lineHeight: 1.5,
							}}
						>
							{statusText}
						</div>
					)}
					{olderStaged && (
						<div
							className="flex items-center justify-between gap-3"
							style={{ marginTop: 8 }}
						>
							<div
								style={{
									fontSize: 12,
									color: "var(--fg-secondary)",
									lineHeight: 1.5,
								}}
							>
								v{olderStaged.version} is downloaded and will install when you
								quit.
							</div>
							{/* Disabled while busy: restarting mid-download would install
							    the older bundle and abandon the newer one. Rust refuses
							    it too (`updater_install_now`). */}
							<button
								type="button"
								onClick={() => setConfirmRestart(true)}
								disabled={busy}
								className={`${secondaryButtonClass} rounded-md flex-shrink-0`}
								style={{ fontSize: 12, padding: "5px 10px" }}
							>
								Restart now
							</button>
						</div>
					)}
					{status === "downloading" && (
						<div
							className="rounded-full overflow-hidden"
							style={{
								height: 4,
								marginTop: 8,
								backgroundColor: "var(--bg-tertiary)",
							}}
						>
							<div
								style={{
									height: "100%",
									width: pct != null ? `${pct}%` : "40%",
									backgroundColor: "var(--accent)",
									borderRadius: 999,
									transition: "width 0.2s",
								}}
							/>
						</div>
					)}
				</div>

				<div>
					<SectionLabel>Automatic Updates</SectionLabel>
					<ToggleRow
						checked={autoCheck}
						onChange={setAutoCheck}
						label="Automatically check for updates"
						description="Checks on launch and periodically. Updates download in the background and install the next time you quit — your running terminals and agents are never interrupted."
					/>
				</div>

				<div>
					<SectionLabel>Beta Versions</SectionLabel>
					<ToggleRow
						checked={betaOn}
						onChange={setBetaUpdates}
						label="Get beta versions"
						description="Try new versions before everyone else. Betas may have bugs. If you turn this off, you keep your version until a newer normal release comes out."
					/>
				</div>

				{suppression && (
					<div>
						<SectionLabel>Notifications</SectionLabel>
						<div
							className="flex items-center gap-3 rounded-lg"
							style={{
								padding: "10px 12px",
								backgroundColor: "var(--bg-primary)",
								border: "1px solid var(--border)",
							}}
						>
							<div className="flex-1 min-w-0">
								<div
									style={{
										fontSize: 13,
										color: "var(--fg-primary)",
										lineHeight: 1.3,
									}}
								>
									{suppression}
								</div>
								<div
									style={{
										fontSize: 11,
										color: "var(--fg-secondary)",
										marginTop: 2,
										lineHeight: 1.4,
									}}
								>
									Update prompts are suppressed. Abundio still checks and
									downloads in the background.
								</div>
							</div>
							<button
								type="button"
								onClick={() => {
									setSkippedVersion(null);
									setSnoozedUntil(null);
								}}
								className="rounded-md transition-colors flex-shrink-0"
								style={{
									fontSize: 12,
									padding: "7px 12px",
									color: "var(--fg-primary)",
									backgroundColor: "var(--bg-tertiary)",
									border: "1px solid var(--border)",
								}}
							>
								Resume update prompts
							</button>
						</div>
					</div>
				)}

				{/* Last on the page: the notes are unbounded in length, and putting
				    them here keeps the controls above reachable without scrolling.
				    See ADR-0036. */}
				<ReleaseNotesSection currentVersion={currentVersion} />

				<div
					style={{
						fontSize: 11,
						color: "var(--fg-secondary)",
						lineHeight: 1.5,
						marginTop: "auto",
						paddingTop: 4,
					}}
				>
					© 2026 Emil Müller and contributors · MIT OR Apache-2.0
				</div>
			</div>
			{confirmRestart && (
				<ConfirmDialog
					title="Restart to install update?"
					message="Restarting will close all windows and terminate any running terminals and agents. Unsaved work in editors will prompt to save."
					confirmLabel="Restart now"
					confirmVariant="danger"
					onConfirm={() => {
						setConfirmRestart(false);
						installNow();
					}}
					onCancel={() => setConfirmRestart(false)}
				/>
			)}
		</>
	);
}
