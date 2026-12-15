/**
 * A multi-select menu of the **Statistics filter** (Agents or Workspaces).
 *
 * Built like `PromptActions/Select.tsx` (never a native `<select>`, which
 * ignores the theme): a button, and a list portalled to `document.body` so no
 * ancestor's `overflow` clips it. Unlike Select it stays open while rows are
 * ticked; the first row, "All", unticks everything.
 */

import { useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { useEscapeKey } from "../../hooks/useEscapeKey";
import { Check, ChevronDown } from "../Icons";
import { CONTROL_HEIGHT } from "./StatsRangeControls";
import { type FilterOption, menuLabel, toggleKey } from "./statsFilter";

const ROW_HEIGHT = 28;
const MAX_LIST_HEIGHT = 320;
const LIST_WIDTH = 260;
const GAP = 4;

/** The open list; owns the Escape registration, so it exists only while the
 *  list is on screen (see the note at the top of `Select.tsx`). */
function MenuList({
	onEscape,
	listRef,
	children,
	...rest
}: {
	onEscape: () => void;
	listRef: React.RefObject<HTMLDivElement | null>;
	children: React.ReactNode;
} & React.HTMLAttributes<HTMLDivElement>) {
	useEscapeKey(onEscape);
	return (
		<div {...rest} ref={listRef}>
			{children}
		</div>
	);
}

export function StatsFilterMenu({
	name,
	options,
	picked,
	onChange,
}: {
	/** "agents" or "workspaces". */
	name: string;
	options: FilterOption[];
	picked: readonly string[];
	onChange: (keys: string[]) => void;
}) {
	const uid = useId();
	const triggerRef = useRef<HTMLButtonElement>(null);
	const listRef = useRef<HTMLDivElement>(null);
	const [open, setOpen] = useState(false);
	const [rect, setRect] = useState<DOMRect | null>(null);
	// 0 is the "All" row; option i is row i + 1.
	const [active, setActive] = useState(0);
	const rowCount = options.length + 1;

	function openList() {
		const el = triggerRef.current;
		if (!el) return;
		setRect(el.getBoundingClientRect());
		setActive(0);
		setOpen(true);
	}

	function close() {
		setOpen(false);
		triggerRef.current?.focus();
	}

	function toggleRow(row: number) {
		if (row === 0) onChange([]);
		else {
			const option = options[row - 1];
			if (option) onChange(toggleKey(picked, option.key));
		}
	}

	useEffect(() => {
		if (!open) return;
		const dismiss = (e: Event) => {
			// Only a scroll that moves the trigger closes the list. Ticking a row
			// reloads the page behind it, and a page that got shorter scrolls by
			// itself; that must not end a multi-pick.
			const target = e.target;
			if (target instanceof Node && !target.contains(triggerRef.current))
				return;
			setOpen(false);
		};
		const onPointerDown = (e: MouseEvent) => {
			const target = e.target as Node;
			if (triggerRef.current?.contains(target)) return;
			if (listRef.current?.contains(target)) return;
			setOpen(false);
		};
		window.addEventListener("resize", dismiss);
		window.addEventListener("scroll", dismiss, true);
		document.addEventListener("mousedown", onPointerDown, true);
		return () => {
			window.removeEventListener("resize", dismiss);
			window.removeEventListener("scroll", dismiss, true);
			document.removeEventListener("mousedown", onPointerDown, true);
		};
	}, [open]);

	useLayoutEffect(() => {
		if (open) listRef.current?.focus();
	}, [open]);

	useLayoutEffect(() => {
		if (!open) return;
		listRef.current
			?.querySelector(`[data-row="${active}"]`)
			?.scrollIntoView?.({ block: "nearest" });
	}, [open, active]);

	function onListKeyDown(e: React.KeyboardEvent) {
		if (e.key === "ArrowDown") {
			e.preventDefault();
			setActive((i) => Math.min(rowCount - 1, i + 1));
		} else if (e.key === "ArrowUp") {
			e.preventDefault();
			setActive((i) => Math.max(0, i - 1));
		} else if (e.key === "Home") {
			e.preventDefault();
			setActive(0);
		} else if (e.key === "End") {
			e.preventDefault();
			setActive(rowCount - 1);
		} else if (e.key === "Enter" || e.key === " ") {
			e.preventDefault();
			toggleRow(active);
		} else if (e.key === "Tab") {
			close();
		}
	}

	const viewportH = typeof window === "undefined" ? 0 : window.innerHeight;
	const wanted = Math.min(MAX_LIST_HEIGHT, rowCount * ROW_HEIGHT + 8);
	const listTop = rect
		? Math.min(rect.bottom + GAP, Math.max(GAP, viewportH - wanted - GAP))
		: 0;
	const filtered = picked.length > 0;

	const row = (
		index: number,
		label: string,
		ticked: boolean,
		hint?: string,
	) => {
		const isActive = index === active;
		return (
			// biome-ignore lint/a11y/useKeyWithClickEvents: the listbox owns the keyboard; rows are pointer targets only
			<div
				key={index}
				id={`${uid}-row-${index}`}
				data-row={index}
				role="option"
				tabIndex={-1}
				aria-selected={ticked}
				className="flex items-center gap-2 rounded-md"
				style={{
					padding: "0 8px",
					height: ROW_HEIGHT - 2,
					fontSize: 12,
					cursor: "pointer",
					color: isActive ? "var(--bg-primary)" : "var(--fg-primary)",
					backgroundColor: isActive ? "var(--accent)" : "transparent",
				}}
				onMouseEnter={() => setActive(index)}
				onClick={() => toggleRow(index)}
			>
				<span
					className="shrink-0 flex items-center justify-center"
					style={{
						width: 13,
						height: 13,
						borderRadius: 3,
						border: `1px solid ${isActive ? "var(--bg-primary)" : "var(--border)"}`,
						lineHeight: 0,
					}}
				>
					{ticked && <Check />}
				</span>
				<span className="truncate">{label}</span>
				{hint && (
					<span
						className="shrink-0 truncate"
						style={{
							marginLeft: "auto",
							maxWidth: 120,
							fontSize: 10.5,
							fontFamily: "var(--font-mono)",
							color: isActive ? "var(--bg-primary)" : "var(--fg-secondary)",
						}}
						title={hint}
					>
						{hint}
					</span>
				)}
			</div>
		);
	};

	return (
		<>
			<button
				ref={triggerRef}
				type="button"
				aria-haspopup="listbox"
				aria-expanded={open}
				aria-controls={open ? `${uid}-list` : undefined}
				className={`flex items-center gap-1.5 rounded-md border bg-[var(--bg-secondary)] text-[var(--fg-primary)] hover:bg-[var(--bg-tertiary)] ${
					filtered ? "border-[var(--accent)]" : "border-[var(--border)]"
				}`}
				style={{
					height: CONTROL_HEIGHT,
					maxWidth: 220,
					padding: "0 8px 0 10px",
					fontSize: 12,
					cursor: "pointer",
					whiteSpace: "nowrap",
				}}
				onClick={() => (open ? close() : openList())}
				onKeyDown={(e) => {
					if (e.key === "ArrowDown" || e.key === "ArrowUp") {
						e.preventDefault();
						openList();
					}
				}}
			>
				<span className="truncate">{menuLabel(name, options, picked)}</span>
				<span
					aria-hidden="true"
					className="shrink-0 text-[var(--fg-secondary)]"
					style={{ lineHeight: 0 }}
				>
					<ChevronDown />
				</span>
			</button>
			{open &&
				rect &&
				createPortal(
					<MenuList
						listRef={listRef}
						onEscape={close}
						id={`${uid}-list`}
						role="listbox"
						aria-multiselectable="true"
						aria-label={`Filter by ${name}`}
						aria-activedescendant={`${uid}-row-${active}`}
						tabIndex={0}
						className="fixed rounded-lg overflow-y-auto"
						style={{
							left: Math.max(
								GAP,
								Math.min(rect.left, window.innerWidth - LIST_WIDTH - GAP),
							),
							top: listTop,
							width: LIST_WIDTH,
							maxHeight: Math.min(MAX_LIST_HEIGHT, viewportH - 2 * GAP),
							padding: 4,
							zIndex: 400,
							backgroundColor: "var(--bg-secondary)",
							border: "1px solid var(--border)",
							boxShadow: "0 12px 32px rgba(0,0,0,0.45)",
							outline: "none",
						}}
						onKeyDown={onListKeyDown}
					>
						{row(0, `All ${name}`, !filtered)}
						{options.map((o, i) =>
							row(i + 1, o.label, picked.includes(o.key), o.hint),
						)}
					</MenuList>,
					document.body,
				)}
		</>
	);
}
