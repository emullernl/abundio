/**
 * **Container workspace** (ABIO-16) spawn refusals, shared by the pane and
 * its restart: the counterpart of `missingFolder.ts`.
 */
import { CONTAINER_UNAVAILABLE_PREFIX } from "./ipc";
import type { ContainerInfo } from "./types";

/** The `Container not ready: <why>` line from a spawn Rust refused because
 *  the Workspace's container is not ready, or `null` for any other failure. */
export function containerUnavailableReason(err: unknown): string | null {
	const text = String(err);
	const at = text.indexOf(CONTAINER_UNAVAILABLE_PREFIX);
	return at === -1 ? null : text.slice(at);
}

/**
 * Whether a pane of this Workspace must not spawn yet, and the line to print:
 * a Container workspace whose container is not ready. `null` when it may
 * spawn (not a Container workspace, ready, or not known here yet, in which
 * case Rust decides). Worded as Rust words its refusal.
 */
export function containerSpawnBlock(
	info: ContainerInfo | undefined,
): string | null {
	if (info?.enabled && info.phase === "ready" && info.needsRestart) {
		return `${CONTAINER_UNAVAILABLE_PREFIX}its shared container was made before this workspace joined; restart the container to add its folder`;
	}
	if (!info?.enabled || info.phase === "ready") return null;
	const why =
		info.phase === "preparing"
			? "it is being prepared"
			: info.phase === "failed"
				? (info.message ?? "it could not be prepared")
				: info.phase === "dockerUnavailable"
					? (info.message ?? "Docker isn't running")
					: info.phase === "dockerMissing"
						? (info.message ?? "Docker isn't installed")
						: "it is not running";
	return `${CONTAINER_UNAVAILABLE_PREFIX}${why}`;
}
