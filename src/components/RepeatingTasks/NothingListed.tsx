import { ClearFilterButton } from "./TaskListControls";

/** What the overview says when it lists nothing: there is no task at all, or
 *  the filter hides every one. */
export function NothingListed({
	filtered,
	onClear,
}: {
	filtered: boolean;
	onClear: () => void;
}) {
	return (
		<div
			style={{
				display: "flex",
				flexDirection: "column",
				alignItems: "center",
				justifyContent: "center",
				textAlign: "center",
				minHeight: 280,
				gap: 8,
				fontSize: 14,
				color: "var(--fg-primary)",
			}}
		>
			{filtered ? (
				<>
					No repeating tasks in the chosen workspaces.
					<ClearFilterButton onClick={onClear} />
				</>
			) : (
				<>
					No repeating tasks yet.
					<span style={{ fontSize: 12, color: "var(--fg-secondary)" }}>
						Describe a task in New task and choose how it repeats.
					</span>
				</>
			)}
		</div>
	);
}
