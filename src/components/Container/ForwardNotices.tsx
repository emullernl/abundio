import { AnimatePresence, motion } from "framer-motion";
import { X } from "lucide-react";
import { useEffect } from "react";
import {
	type ForwardNotice,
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

/**
 * The notices for **Port forwards** that just appeared (ABIO-16), stacked
 * at the bottom right above the status bar. Each goes after a few seconds.
 */
export function ForwardNotices() {
	const notices = useContainerStore((s) => s.notices);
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
				{notices.slice(-3).map((n) => (
					<Notice key={n.id} notice={n} />
				))}
			</AnimatePresence>
		</div>
	);
}
