import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { useEscapeKey } from "../hooks/useEscapeKey";
import { orderAfterStep } from "../lib/tabOrder";

export type TabMenuItem =
	| {
			label: string;
			shortcut?: string;
			disabled?: boolean;
			onClick: () => void;
	  }
	| "separator";

/** **Move Left** and **Move Right** for the tab `id`: off at the ends, and
 *  while its backend is not connected (`off` says why). */
export function moveTabItems(opts: {
	ids: string[];
	id: string;
	off: string | null;
	onReorder: (ids: string[]) => void;
}): TabMenuItem[] {
	const item = (label: string, step: -1 | 1): TabMenuItem => {
		const order = orderAfterStep(opts.ids, opts.id, step);
		return {
			label: opts.off ? `${label} (${opts.off})` : label,
			disabled: !!opts.off || !order,
			onClick: () => {
				if (order) opts.onReorder(order);
			},
		};
	};
	return [item("Move Left", -1), item("Move Right", 1)];
}

/** The right-click menu of a tab: a Workspace's **Tab**, or a file
 *  **Orchestrator tab**. On `<body>`, so no layer of a view covers it. */
export function TabMenu({
	x,
	y,
	items,
	onClose,
}: {
	x: number;
	y: number;
	items: TabMenuItem[];
	onClose: () => void;
}) {
	const ref = useRef<HTMLDivElement>(null);
	const [at, setAt] = useState({ x, y });
	useEscapeKey(onClose);

	const close = useRef(onClose);
	close.current = onClose;
	useEffect(() => {
		const onMouseDown = (e: MouseEvent) => {
			if (!ref.current?.contains(e.target as Node)) close.current();
		};
		// A Shortcut can change what is on screen under the menu.
		const onKeyDown = (e: KeyboardEvent) => {
			const modifier = ["Control", "Meta", "Alt", "Shift"].includes(e.key);
			if (!modifier && (e.ctrlKey || e.metaKey || e.altKey)) close.current();
		};
		document.addEventListener("mousedown", onMouseDown, true);
		window.addEventListener("keydown", onKeyDown, true);
		return () => {
			document.removeEventListener("mousedown", onMouseDown, true);
			window.removeEventListener("keydown", onKeyDown, true);
		};
	}, []);

	// Keep it inside the Window.
	useLayoutEffect(() => {
		const rect = ref.current?.getBoundingClientRect();
		if (!rect) return;
		setAt({
			x:
				x + rect.width > window.innerWidth
					? window.innerWidth - rect.width - 8
					: x,
			y:
				y + rect.height > window.innerHeight
					? window.innerHeight - rect.height - 8
					: y,
		});
	}, [x, y]);

	return createPortal(
		<div
			ref={ref}
			role="menu"
			tabIndex={-1}
			data-tab-menu
			className="fixed z-[300] rounded-xl shadow-2xl"
			style={{
				left: at.x,
				top: at.y,
				minWidth: 200,
				padding: 5,
				backgroundColor: "var(--bg-secondary)",
				border: "1px solid var(--border)",
			}}
			// A click in the menu leaves keyboard focus in the terminal.
			onMouseDown={(e) => e.preventDefault()}
			onContextMenu={(e) => e.preventDefault()}
		>
			{items.map((item, i) =>
				item === "separator" ? (
					<div
						// biome-ignore lint/suspicious/noArrayIndexKey: a separator has no other identity, and the menu's shape is fixed
						key={`separator-${i}`}
						style={{
							height: 1,
							backgroundColor: "var(--border)",
							margin: "4px 8px",
						}}
					/>
				) : (
					<TabMenuButton
						key={item.label}
						label={item.label}
						shortcut={item.shortcut}
						disabled={item.disabled}
						onClick={() => {
							item.onClick();
							onClose();
						}}
					/>
				),
			)}
		</div>,
		document.body,
	);
}

function TabMenuButton({
	label,
	shortcut,
	onClick,
	disabled,
}: {
	label: string;
	shortcut?: string;
	onClick: () => void;
	disabled?: boolean;
}) {
	const [hover, setHovered] = useState(false);
	const hovered = hover && !disabled;

	return (
		<button
			type="button"
			role="menuitem"
			disabled={disabled}
			className="w-full text-left flex items-center justify-between rounded-md"
			style={{
				opacity: disabled ? 0.4 : 1,
				cursor: disabled ? "default" : undefined,
				color: hovered ? "var(--bg-primary)" : "var(--fg-primary)",
				backgroundColor: hovered ? "var(--accent)" : "transparent",
				fontSize: 13,
				padding: "7px 12px",
				transition: "all 80ms ease-out",
			}}
			onMouseEnter={() => setHovered(true)}
			onMouseLeave={() => setHovered(false)}
			onClick={onClick}
		>
			<span>{label}</span>
			{shortcut && (
				<span
					style={{
						color: hovered
							? "color-mix(in srgb, var(--bg-primary) 60%, transparent)"
							: "var(--fg-secondary)",
						fontSize: 12,
						fontFamily: "var(--font-mono)",
						transition: "color 80ms ease-out",
					}}
				>
					{shortcut}
				</span>
			)}
		</button>
	);
}
