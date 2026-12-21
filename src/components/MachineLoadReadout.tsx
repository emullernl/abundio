import { Cloud, Cpu, MemoryStick } from "lucide-react";
import {
	type ReactNode,
	useEffect,
	useId,
	useLayoutEffect,
	useMemo,
	useRef,
	useState,
} from "react";
import { createPortal } from "react-dom";
import { useEscapeKey } from "../hooks/useEscapeKey";
import {
	chooseMachineLoad,
	describeMachineLoad,
	type MachineLoadLine,
} from "../lib/machineLoad";
import {
	cpuColor,
	formatMemoryUsage,
	formatPercent,
	memoryPercent,
} from "../lib/metricsFormat";
import { useHostLinkStore } from "../stores/hostLinkStore";
import { useJoinedStore } from "../stores/joinedStore";
import { useMachineLoadStore } from "../stores/machineLoadStore";
import { useProfileStore } from "../stores/profileStore";

const POPOVER_WIDTH = 480;
const HOVER_OPEN_MS = 150;
/** Gives the pointer time to cross from the readout into the popover. */
const HOVER_CLOSE_MS = 120;
/** How often "now" moves so a silent Host goes stale at 5 seconds. */
const STALE_TICK_MS = 500;

function stopTimer(ref: { current: number | null }) {
	if (ref.current !== null) {
		window.clearTimeout(ref.current);
		ref.current = null;
	}
}

/** Escape belongs to a popover keyboard focus opened; one opened by hover
 *  takes no keys, so Escape still reaches the terminal. `useEscapeKey` is
 *  registered by a component that exists only while that is so. */
function EscapeCloser({ onEscape }: { onEscape: () => void }) {
	useEscapeKey(onEscape);
	return null;
}

function MetricValue({
	icon,
	value,
	color,
	minWidth,
}: {
	icon: ReactNode;
	value: string;
	color: string;
	minWidth: number;
}) {
	return (
		<span className="flex items-center gap-1.5">
			{icon}
			<span
				style={{
					color,
					fontFamily: "var(--font-mono)",
					fontVariantNumeric: "tabular-nums",
					minWidth,
					textAlign: "right",
					transition: "color var(--transition-fast)",
				}}
			>
				{value}
			</span>
		</span>
	);
}

function MachineLoadRow({ line }: { line: MachineLoadLine }) {
	const cpu = line.metrics ? formatPercent(line.metrics.cpuPercent) : "—";
	const memory = line.metrics
		? formatMemoryUsage(
				line.metrics.memoryUsedBytes,
				line.metrics.memoryTotalBytes,
			)
		: "—";
	const cpuColour = line.metrics
		? cpuColor(line.metrics.cpuPercent)
		: "var(--fg-secondary)";
	return (
		<div className="flex items-center gap-3" style={{ whiteSpace: "nowrap" }}>
			<span
				style={{
					color: "var(--fg-primary)",
					fontWeight: 500,
					minWidth: 0,
					maxWidth: 150,
					overflow: "hidden",
					textOverflow: "ellipsis",
					flexShrink: 1,
				}}
			>
				{line.name}
			</span>
			{line.status && (
				<span style={{ color: "var(--fg-secondary)", flexShrink: 0 }}>
					{line.status}
				</span>
			)}
			<span
				className="flex items-center gap-3"
				style={{
					marginLeft: "auto",
					flexShrink: 0,
					fontFamily: "var(--font-mono)",
					fontVariantNumeric: "tabular-nums",
				}}
			>
				<span style={{ color: cpuColour }}>CPU {cpu}</span>
				<span style={{ color: "var(--fg-secondary)" }}>Memory {memory}</span>
			</span>
		</div>
	);
}

/**
 * The Status bar's **Machine load** readout (ADR-0011 amendment): the CPU and
 * memory of the machine this Window's Profile lives on, with a cloud icon for
 * a Host. Hovering (after a moment) or keyboard focus opens a popover listing
 * every machine the Window shows. A click does nothing and leaves focus in
 * the terminal.
 */
export function MachineLoadReadout() {
	const profilesLoaded = useProfileStore((s) => s.profilesLoaded);
	const remote = useProfileStore((s) => s.remote);
	const joinedEntries = useJoinedStore((s) => s.entries);
	const joinedLinks = useJoinedStore((s) => s.links);
	const hostLink = useHostLinkStore((s) => s.link);
	const samples = useMachineLoadStore((s) => s.samples);

	const [now, setNow] = useState(() => Date.now());
	// Only a Host can go stale; a local Window needs no clock.
	const hasHost = remote !== null || joinedEntries.length > 0;
	useEffect(() => {
		if (!hasHost) return;
		setNow(Date.now());
		const timer = window.setInterval(() => setNow(Date.now()), STALE_TICK_MS);
		return () => window.clearInterval(timer);
	}, [hasHost]);

	const view = useMemo(
		() =>
			chooseMachineLoad({
				profilesLoaded,
				remote,
				joinedEntries,
				joinedLinks,
				hostLink,
				samples,
				now,
			}),
		[
			profilesLoaded,
			remote,
			joinedEntries,
			joinedLinks,
			hostLink,
			samples,
			now,
		],
	);
	const { bar } = view;

	const readoutId = useId();
	const popoverId = `${readoutId}-popover`;
	const triggerRef = useRef<HTMLDivElement>(null);
	const [openBy, setOpenBy] = useState<"hover" | "focus" | null>(null);
	const open = openBy !== null;
	const hoverTimer = useRef<number | null>(null);
	const closeTimer = useRef<number | null>(null);

	useEffect(
		() => () => {
			if (hoverTimer.current !== null) window.clearTimeout(hoverTimer.current);
			if (closeTimer.current !== null) window.clearTimeout(closeTimer.current);
		},
		[],
	);

	const [pos, setPos] = useState<{
		left: number;
		bottom: number;
		width: number;
		maxHeight: number;
	} | null>(null);
	useLayoutEffect(() => {
		if (!open) {
			setPos(null);
			return;
		}
		const update = () => {
			const r = triggerRef.current?.getBoundingClientRect();
			if (!r) return;
			const width = Math.min(POPOVER_WIDTH, window.innerWidth - 16);
			setPos({
				left: Math.max(
					8,
					Math.min(r.right - width, window.innerWidth - width - 8),
				),
				bottom: Math.max(8, window.innerHeight - r.top + 6),
				width,
				maxHeight: Math.max(60, r.top - 16),
			});
		};
		update();
		window.addEventListener("resize", update);
		return () => window.removeEventListener("resize", update);
	}, [open]);

	const readoutEnter = () => {
		stopTimer(closeTimer);
		if (openBy === null && hoverTimer.current === null) {
			hoverTimer.current = window.setTimeout(() => {
				hoverTimer.current = null;
				setOpenBy((o) => o ?? "hover");
			}, HOVER_OPEN_MS);
		}
	};
	const scheduleHoverClose = () => {
		if (openBy !== "hover") return;
		stopTimer(closeTimer);
		closeTimer.current = window.setTimeout(() => {
			closeTimer.current = null;
			setOpenBy((o) => (o === "hover" ? null : o));
		}, HOVER_CLOSE_MS);
	};
	const readoutLeave = () => {
		stopTimer(hoverTimer);
		scheduleHoverClose();
	};
	const popoverEnter = () => {
		stopTimer(closeTimer);
	};
	const popoverLeave = () => {
		scheduleHoverClose();
	};
	const onFocus = () => {
		stopTimer(hoverTimer);
		stopTimer(closeTimer);
		setOpenBy("focus");
	};
	const onBlur = () => {
		stopTimer(hoverTimer);
		stopTimer(closeTimer);
		setOpenBy(null);
	};

	const cpuValue = bar.metrics ? formatPercent(bar.metrics.cpuPercent) : "—";
	const memoryValue = bar.metrics
		? formatPercent(
				memoryPercent(
					bar.metrics.memoryUsedBytes,
					bar.metrics.memoryTotalBytes,
				),
			)
		: "—";
	const cpuColour = bar.metrics
		? cpuColor(bar.metrics.cpuPercent)
		: "var(--fg-secondary)";

	return (
		<>
			{/* biome-ignore lint/a11y/useSemanticElements: the readout is a status group, not a form group */}
			<div
				ref={triggerRef}
				role="group"
				// biome-ignore lint/a11y/noNoninteractiveTabindex: keyboard focus opens the popover; a click does nothing
				tabIndex={0}
				aria-label={describeMachineLoad(bar)}
				aria-describedby={open ? popoverId : undefined}
				className="flex items-center gap-1.5 rounded outline-none focus-visible:outline focus-visible:outline-1 focus-visible:outline-[var(--accent)]"
				onMouseEnter={readoutEnter}
				onMouseLeave={readoutLeave}
				onFocus={onFocus}
				onBlur={onBlur}
				onMouseDown={(e) => e.preventDefault()}
			>
				{bar.host && (
					<Cloud
						size={12}
						aria-hidden="true"
						className="flex-shrink-0"
						style={{ color: "var(--fg-secondary)" }}
					/>
				)}
				<MetricValue
					icon={<Cpu size={12} aria-hidden="true" />}
					value={cpuValue}
					color={cpuColour}
					minWidth={32}
				/>
				<MetricValue
					icon={<MemoryStick size={12} aria-hidden="true" />}
					value={memoryValue}
					color="var(--fg-secondary)"
					minWidth={32}
				/>
			</div>
			{open &&
				createPortal(
					<div
						id={popoverId}
						role="tooltip"
						onMouseEnter={popoverEnter}
						onMouseLeave={popoverLeave}
						className="rounded-lg flex flex-col"
						style={{
							position: "fixed",
							left: pos?.left ?? 0,
							bottom: pos?.bottom ?? 0,
							width: pos?.width ?? POPOVER_WIDTH,
							maxHeight: pos?.maxHeight,
							overflowY: "auto",
							zIndex: 240,
							padding: "10px 12px",
							gap: 8,
							fontSize: 12,
							color: "var(--fg-secondary)",
							backgroundColor: "var(--bg-secondary)",
							border: "1px solid var(--border)",
							boxShadow: "0 12px 32px rgba(0,0,0,0.45)",
							visibility: pos ? "visible" : "hidden",
						}}
					>
						{view.lines.map((line) => (
							<MachineLoadRow key={line.id} line={line} />
						))}
					</div>,
					document.body,
				)}
			{openBy === "focus" && <EscapeCloser onEscape={() => setOpenBy(null)} />}
		</>
	);
}
