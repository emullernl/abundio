import { ArrowDownNarrowWide, ArrowUpNarrowWide } from "lucide-react";
import {
	TASK_SORTS,
	type TaskSort,
	type TaskSortBy,
} from "../../lib/repeatingTasks";
import { Select } from "../PromptActions/Select";
import { StatsFilterMenu } from "../Statistics/StatsFilterMenu";
import type { FilterOption } from "../Statistics/statsFilter";
import { directionLabel, SORT_LABEL } from "./taskList";

const HEIGHT = 28;
const SORT_OPTIONS = TASK_SORTS.map((value) => ({
	value,
	label: SORT_LABEL[value],
}));

/** The Repeating tasks overview's Workspace filter and its order. */
export function TaskListControls({
	options,
	picked,
	onPick,
	sort,
	onSort,
}: {
	options: FilterOption[];
	picked: readonly string[];
	onPick: (workspaceIds: string[]) => void;
	sort: TaskSort;
	onSort: (sort: TaskSort) => void;
}) {
	const direction = `Sorted ${directionLabel(sort)}. Reverse the order`;
	const DirectionIcon = sort.reversed ? ArrowUpNarrowWide : ArrowDownNarrowWide;
	return (
		<div
			role="toolbar"
			aria-label="Filter and sort"
			className="flex flex-wrap items-center"
			style={{ gap: 8 }}
		>
			<StatsFilterMenu
				name="workspaces"
				options={options}
				picked={picked}
				onChange={onPick}
			/>
			{picked.length > 0 && <ClearFilterButton onClick={() => onPick([])} />}
			<span className="flex items-center" style={{ gap: 6 }}>
				<span
					aria-hidden="true"
					style={{
						fontSize: 12,
						color: "var(--fg-secondary)",
						whiteSpace: "nowrap",
					}}
				>
					Sort by
				</span>
				<Select
					aria-label={`Sort by: ${SORT_LABEL[sort.by]}`}
					value={sort.by}
					options={SORT_OPTIONS}
					onChange={(by) => {
						// Another sort starts in its usual order.
						if (by !== sort.by)
							onSort({ by: by as TaskSortBy, reversed: false });
					}}
					width={118}
					style={{
						height: HEIGHT,
						fontSize: 12,
						padding: "0 10px",
						borderRadius: 6,
						backgroundColor: "var(--bg-secondary)",
						border: "1px solid var(--border)",
					}}
				/>
				<button
					type="button"
					aria-label={direction}
					title={direction}
					onClick={() => onSort({ ...sort, reversed: !sort.reversed })}
					className="flex items-center justify-center rounded-md border border-[var(--border)] bg-[var(--bg-secondary)] text-[var(--fg-secondary)] hover:bg-[var(--bg-tertiary)] hover:text-[var(--fg-primary)]"
					style={{ width: HEIGHT, height: HEIGHT, cursor: "pointer" }}
				>
					<DirectionIcon size={14} />
				</button>
			</span>
		</div>
	);
}

export function ClearFilterButton({ onClick }: { onClick: () => void }) {
	return (
		<button
			type="button"
			onClick={onClick}
			className="rounded-md bg-transparent text-[var(--accent)] hover:bg-[var(--bg-tertiary)]"
			style={{
				height: HEIGHT,
				padding: "0 8px",
				fontSize: 12,
				border: "none",
				cursor: "pointer",
				whiteSpace: "nowrap",
			}}
		>
			Clear filter
		</button>
	);
}
