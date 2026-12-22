import { AnimatePresence, motion } from "framer-motion";
import { X } from "lucide-react";
import { useEffect } from "react";
import { takeContainerInfo } from "../../lib/containerSync";
import { containersApi } from "../../lib/ipc";
import {
	type CloseNotice,
	useCloseNoticeStore,
} from "../../stores/closeNoticeStore";
import {
	type ForwardNotice,
	type PortAsk,
	useContainerStore,
} from "../../stores/containerStore";
import { useWorkspaceStore } from "../../stores/workspaceStore";

/** How long a notice stays before it goes by itself. */
const NOTICE_MS = 6000;

/** The notice's text. */
export function forwardNoticeText(n: ForwardNotice): string {
	return `Forwarded localhost:${n.forward.localPort} → container port ${n.forward.containerPort}`;
}

function Notice({ notice }: { notice: ForwardNotice }) {
	const workspaceName = useWorkspaceStore(
		(s) => s.workspaces.find((w) => w.id === notice.workspaceId)?.name,
	);
	useEffect(() => {
		const t = setTimeout(
			() => useContainerStore.getState().dismissNotice(notice.id),
			NOTICE_MS,
		);
		return () => clearTimeout(t);
	}, [notice.id]);
	return (
		<motion.div
			layout
			role="status"
			initial={{ opacity: 0, y: 8 }}
			animate={{ opacity: 1, y: 0 }}
			exit={{ opacity: 0 }}
			transition={{ duration: 0.16, ease: [0.2, 0, 0, 1] }}
			className="flex items-start rounded-lg pointer-events-auto"
			style={{
				gap: 10,
				padding: "9px 10px 9px 12px",
				width: 300,
				backgroundColor: "var(--bg-secondary)",
				border: "1px solid var(--border)",
				boxShadow: "0 12px 28px rgba(0,0,0,0.35)",
			}}
		>
			<div className="flex flex-col flex-1 min-w-0" style={{ gap: 2 }}>
				<span style={{ fontSize: 12, color: "var(--fg-primary)" }}>
					{forwardNoticeText(notice)}
				</span>
				{workspaceName && (
					<span
						className="truncate"
						style={{ fontSize: 11, color: "var(--fg-secondary)" }}
					>
						{workspaceName}
					</span>
				)}
			</div>
			<button
				type="button"
				aria-label="Dismiss"
				onClick={() => useContainerStore.getState().dismissNotice(notice.id)}
				className="flex-shrink-0 rounded text-[var(--fg-secondary)] hover:text-[var(--fg-primary)] transition-colors"
				style={{ padding: 2 }}
			>
				<X size={12} />
			</button>
		</motion.div>
	);
}

/** A close that stopped nothing, because another connected Abundio window
 *  has the Workspace open (ADR-0097). Goes by itself, like a forward's. */
function KeptNotice({ notice }: { notice: CloseNotice }) {
	useEffect(() => {
		const t = setTimeout(
			() => useCloseNoticeStore.getState().dismiss(notice.id),
			NOTICE_MS,
		);
		return () => clearTimeout(t);
	}, [notice.id]);
	return (
		<motion.div
			layout
			role="status"
			data-close-notice={notice.workspaceId}
			initial={{ opacity: 0, y: 8 }}
			animate={{ opacity: 1, y: 0 }}
			exit={{ opacity: 0 }}
			transition={{ duration: 0.16, ease: [0.2, 0, 0, 1] }}
			className="flex items-start rounded-lg pointer-events-auto"
			style={{
				gap: 10,
				padding: "9px 10px 9px 12px",
				width: 300,
				backgroundColor: "var(--bg-secondary)",
				border: "1px solid var(--border)",
				boxShadow: "0 12px 28px rgba(0,0,0,0.35)",
			}}
		>
			<span
				className="flex-1 min-w-0"
				style={{ fontSize: 12, color: "var(--fg-primary)" }}
			>
				{notice.text}
			</span>
			<button
				type="button"
				aria-label="Dismiss"
				onClick={() => useCloseNoticeStore.getState().dismiss(notice.id)}
				className="flex-shrink-0 rounded text-[var(--fg-secondary)] hover:text-[var(--fg-primary)] transition-colors"
				style={{ padding: 2 }}
			>
				<X size={12} />
			</button>
		</motion.div>
	);
}

/**
 * A port the **Port policy** asks about: Forward, Not now (asked again the
 * next time it appears) or Never. Stays until answered here or elsewhere.
 */
function AskNotice({ ask }: { ask: PortAsk }) {
	const workspaceName = useWorkspaceStore(
		(s) => s.workspaces.find((w) => w.id === ask.workspaceId)?.name,
	);
	const answer = (forwarded: boolean | null) => {
		useContainerStore.getState().removeAsk(ask);
		containersApi
			.setPort(ask.workspaceId, ask.port, forwarded)
			.then(takeContainerInfo)
			.catch((e) => console.warn("[container] port answer failed", e));
	};
	const button =
		"rounded transition-colors text-[var(--fg-secondary)] enabled:hover:text-[var(--fg-primary)] enabled:hover:bg-[var(--bg-tertiary)]";
	return (
		<motion.div
			layout
			role="alertdialog"
			aria-label={`Forward container port ${ask.port}?`}
			data-port-ask={ask.port}
			initial={{ opacity: 0, y: 8 }}
			animate={{ opacity: 1, y: 0 }}
			exit={{ opacity: 0 }}
			transition={{ duration: 0.16, ease: [0.2, 0, 0, 1] }}
			className="flex flex-col rounded-lg pointer-events-auto"
			style={{
				gap: 8,
				padding: "10px 12px",
				width: 300,
				backgroundColor: "var(--bg-secondary)",
				border: "1px solid var(--border)",
				boxShadow: "0 12px 28px rgba(0,0,0,0.35)",
			}}
		>
			<div className="flex flex-col min-w-0" style={{ gap: 2 }}>
				<span style={{ fontSize: 12, color: "var(--fg-primary)" }}>
					Container port {ask.port} is listening. Make it reachable here?
				</span>
				{workspaceName && (
					<span
						className="truncate"
						style={{ fontSize: 11, color: "var(--fg-secondary)" }}
					>
						{workspaceName}
					</span>
				)}
			</div>
			<div className="flex items-center justify-end" style={{ gap: 4 }}>
				<button
					type="button"
					onClick={() => answer(false)}
					className={button}
					style={{ padding: "3px 8px", fontSize: 12 }}
				>
					Never
				</button>
				<button
					type="button"
					onClick={() => answer(null)}
					className={button}
					style={{ padding: "3px 8px", fontSize: 12 }}
				>
					Not now
				</button>
				<button
					type="button"
					onClick={() => answer(true)}
					className="rounded transition-colors bg-[var(--accent)] text-[var(--bg-primary)] enabled:hover:opacity-90"
					style={{ padding: "3px 10px", fontSize: 12 }}
				>
					Forward
				</button>
			</div>
		</motion.div>
	);
}

/**
 * The notices for **Port forwards** that just appeared (ABIO-16), stacked
 * at the bottom right above the status bar, and those of a close that kept
 * its terminals running (ADR-0097). Each goes after a few seconds. Ports the
 * Port policy asks about stay until answered.
 */
export function ForwardNotices() {
	const notices = useContainerStore((s) => s.notices);
	const asks = useContainerStore((s) => s.asks);
	const closeNotices = useCloseNoticeStore((s) => s.notices);
	return (
		<div
			className="fixed flex flex-col items-end pointer-events-none"
			style={{
				right: 14,
				bottom: "calc(var(--statusbar-height, 24px) + 12px)",
				gap: 8,
				zIndex: 150,
			}}
		>
			<AnimatePresence initial={false}>
				{asks.slice(0, 3).map((a) => (
					<AskNotice key={`ask-${a.workspaceId}-${a.port}`} ask={a} />
				))}
				{notices.slice(-3).map((n) => (
					<Notice key={n.id} notice={n} />
				))}
				{closeNotices.slice(-3).map((n) => (
					<KeptNotice key={`close-${n.id}`} notice={n} />
				))}
			</AnimatePresence>
		</div>
	);
}
