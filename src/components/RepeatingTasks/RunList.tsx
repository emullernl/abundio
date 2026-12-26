import { ChevronDown, ChevronRight } from "lucide-react";
import { useEffect, useState } from "react";
import { repeatingApi } from "../../lib/ipc";
import {
	momentText,
	type RepeatingRun,
	type RepeatingTask,
	RUN_LABEL,
	refusalText,
	runLengthText,
	timesText,
} from "../../lib/repeatingTasks";
import { RUN_COLOR } from "./runColor";

/** A task's Runs, newest first: when, how long, how each ended, and its
 *  Agent's last words. */
export function RunList({ task, now }: { task: RepeatingTask; now: number }) {
	const [runs, setRuns] = useState<RepeatingRun[] | null>(null);
	const [error, setError] = useState<string | null>(null);
	const [openRun, setOpenRun] = useState<number | null>(null);

	// Read again for each new list: `task` is a new object then.
	useEffect(() => {
		let stale = false;
		repeatingApi
			.runs(task.workspaceId, task.id)
			.then((r) => {
				if (stale) return;
				setRuns(r);
				setError(null);
			})
			.catch((e) => {
				if (!stale) setError(refusalText(e));
			});
		return () => {
			stale = true;
		};
	}, [task]);

	const line = (text: string, color = "var(--fg-secondary)") => (
		<div style={{ padding: "4px 14px 12px 31px", fontSize: 12, color }}>
			{text}
		</div>
	);
	if (error) return line(`Couldn’t read the runs: ${error}`, "var(--error)");
	if (!runs) return line("Loading…");
	if (runs.length === 0) return line("No runs yet.");
	return (
		<ul style={{ listStyle: "none", paddingBottom: 8 }}>
			{runs.map((run) => {
				const open = openRun === run.id;
				const text = run.finalText?.trim();
				const length = runLengthText(run, now);
				const times = timesText(run, now);
				return (
					<li key={run.id} data-run-state={run.state}>
						<button
							type="button"
							disabled={!text}
							aria-expanded={text ? open : undefined}
							onClick={() => setOpenRun(open ? null : run.id)}
							className="w-full flex items-center text-left enabled:hover:bg-[var(--bg-tertiary)] disabled:cursor-default"
							style={{
								gap: 10,
								padding: "5px 14px",
								fontSize: 12,
								color: "var(--fg-secondary)",
								cursor: text ? "pointer" : undefined,
							}}
						>
							<span className="shrink-0" style={{ width: 12 }}>
								{text &&
									(open ? (
										<ChevronDown size={12} />
									) : (
										<ChevronRight size={12} />
									))}
							</span>
							<span
								className="shrink-0"
								style={{
									width: 96,
									fontWeight: 600,
									color: RUN_COLOR[run.state],
								}}
							>
								{RUN_LABEL[run.state]}
							</span>
							<span
								className="shrink-0"
								style={{ width: 130, fontVariantNumeric: "tabular-nums" }}
							>
								{momentText(run.startedAt, now)}
							</span>
							<span className="shrink-0" style={{ width: 70 }}>
								{length}
							</span>
							{times && <span className="shrink-0">{times}</span>}
							<span className="truncate" title={run.reason ?? undefined}>
								{run.reason ?? (open ? "" : text)}
							</span>
						</button>
						{open && text && (
							<pre
								className="rounded-md"
								style={{
									margin: "2px 14px 8px 36px",
									padding: "10px 12px",
									maxHeight: 320,
									overflowY: "auto",
									whiteSpace: "pre-wrap",
									wordBreak: "break-word",
									fontFamily: "inherit",
									fontSize: 12.5,
									lineHeight: 1.55,
									color: "var(--fg-primary)",
									backgroundColor: "var(--bg-primary)",
									border: "1px solid var(--border)",
								}}
							>
								{text}
							</pre>
						)}
					</li>
				);
			})}
		</ul>
	);
}
