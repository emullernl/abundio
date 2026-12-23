// Telling the user what a Host did after its server restarted (ADR-0101): one
// notice in the first focused Window that shows a Profile of that Host, and
// one desktop notification when nobody is looking. The Host keeps it until a
// Window takes it, and says who may show what.

import { useJoinedStore } from "../stores/joinedStore";
import { useProfileStore } from "../stores/profileStore";
import { useServerRestartStore } from "../stores/serverRestartStore";
import {
	type RestartNotStarted,
	type ServerRestart,
	serverRestart,
} from "./ipc";
import { popUp } from "./popUp";
import { addWindowFocusListener, isAppWindowFocused } from "./windowFocus";

const agents = (n: number) => (n === 1 ? "1 agent" : `${n} agents`);

/** When it restarted, on this computer's clock: the time, with the day when
 *  it was not today. Pure. */
export function restartTime(at: number, now: number): string {
	const d = new Date(at);
	const time = d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
	if (d.toDateString() === new Date(now).toDateString()) return time;
	return `${time} on ${d.toLocaleDateString([], { day: "numeric", month: "short" })}`;
}

/** The notice's sentence. Pure. */
export function restartTitle(
	hostName: string,
	r: ServerRestart,
	now: number,
): string {
	const parts: string[] = [];
	if (r.cameBack > 0) parts.push(`${agents(r.cameBack)} came back`);
	if (r.continued > 0) parts.push(`${r.continued} continued their work`);
	const need = r.needsYou.length;
	if (need > 0) parts.push(need === 1 ? "1 needs you" : `${need} need you`);
	const what = parts.length > 0 ? ` ${parts.join(", ")}.` : "";
	const crash = r.crashLimit
		? " It stopped unexpectedly several times in a row, so it started no agents."
		: "";
	return `${hostName} restarted at ${restartTime(r.at, now)}.${crash}${what}`;
}

/** Who shows which Profile of the Host, and the rest by Profile. Pure. */
export function splitNeedsYou(
	r: ServerRestart,
	shownProfiles: ReadonlySet<string>,
): {
	here: ServerRestart["needsYou"];
	elsewhere: { profileId: string; profileName: string; count: number }[];
} {
	const here = r.needsYou.filter((n) => shownProfiles.has(n.profileId));
	const elsewhere = new Map<
		string,
		{ profileId: string; profileName: string; count: number }
	>();
	for (const n of r.needsYou) {
		if (shownProfiles.has(n.profileId)) continue;
		const { profileId, profileName } = n;
		const e = elsewhere.get(profileId) ?? { profileId, profileName, count: 0 };
		e.count++;
		elsewhere.set(profileId, e);
	}
	return { here, elsewhere: [...elsewhere.values()] };
}

/** One line for a Workspace whose Agents did not start. Pure. */
export function notStartedText(
	n: RestartNotStarted,
	retrying: boolean,
): string {
	return retrying
		? `${n.workspaceName}: ${agents(n.agents)} waiting, ${n.why}. Trying again for a while.`
		: `${n.workspaceName}: ${agents(n.agents)} did not start, ${n.why}.`;
}

/** The desktop notification, with the Attention flags raised while no app
 *  was connected. Pure. */
export function restartNotification(
	hostName: string,
	r: ServerRestart,
	flags: string | null,
	now: number,
): string {
	const failed = r.notStarted.reduce((n, w) => n + w.agents, 0);
	const text = restartTitle(hostName, r, now);
	return [text, failed > 0 && `${agents(failed)} did not start.`, flags]
		.filter(Boolean)
		.join(" ");
}

export interface FlagsToTell {
	text: string;
	/** Pop them on their own. */
	show: () => void;
}

/** The flags of a Host waiting to go with the news of its restart. */
const waiting = new Map<string | null, FlagsToTell>();
/** Counts reads per Host: a newer one wins. */
const reads = new Map<string | null, number>();

/** How long an unfocused Window lets a focused one take the news first. */
export const FOCUSED_FIRST_MS = 1000;

/** The Host's name, or `null` when this Window shows nothing of it. */
function nameOf(hostId: string | null): string | null {
	if (hostId === null)
		return useProfileStore.getState().remote?.hostName ?? null;
	const entry = useJoinedStore
		.getState()
		.entries.find((e) => e.hostId === hostId);
	return entry?.hostName ?? null;
}

/**
 * This Window is on a Host (again), and `flags` were raised there while no
 * app was connected: tell of both.
 */
export function tellOfRestart(
	hostId: string | null,
	flags: FlagsToTell | null,
): void {
	// This computer's own terminals never outlive the app.
	if (nameOf(hostId) === null) {
		flags?.show();
		return;
	}
	if (flags) waiting.set(hostId, flags);
	void check(hostId);
}

async function check(hostId: string | null): Promise<void> {
	const hostName = nameOf(hostId);
	if (hostName === null) return;
	const read = (reads.get(hostId) ?? 0) + 1;
	reads.set(hostId, read);
	const get = () => serverRestart.get(hostId).catch(() => null);
	let news = await get();
	if (reads.get(hostId) !== read) return;
	// Its Agents are still being started: `onChanged` says when they are.
	if (news?.phase === "starting") return;
	if (news && isAppWindowFocused()) {
		const { id } = news;
		const mine = await serverRestart.claim(hostId, id).catch(() => null);
		if (mine)
			useServerRestartStore
				.getState()
				.show({ hostId, hostName, restart: mine });
		news = null;
	}
	const flags = waiting.get(hostId);
	waiting.delete(hostId);
	if (news && !news.notified) {
		const { id } = news;
		await new Promise((r) => setTimeout(r, FOCUSED_FIRST_MS));
		const still = await get();
		if (
			still?.id === id &&
			(await serverRestart.notify(hostId, id).catch(() => false))
		) {
			popUp(
				restartNotification(hostName, still, flags?.text ?? null, Date.now()),
				{ type: "pty" },
			);
			return;
		}
	}
	flags?.show();
}

/** Every Host this Window shows a Profile of. */
function hosts(): (string | null)[] {
	const joined = useJoinedStore.getState();
	return [
		...(useProfileStore.getState().remote ? [null] : []),
		...joined.entries
			.map((e) => e.hostId)
			.filter((id) => joined.links[id]?.state === "online"),
	];
}

/** Hear of restarts on every Host, and tell of them once the user is here.
 *  Returns the stop. */
export function startRestartNews(): () => void {
	const unlisten = serverRestart.onChanged((from) => {
		const own = useProfileStore.getState().remote?.hostId;
		if (from) void check(from === own ? null : from);
	});
	const stopFocus = addWindowFocusListener((focused) => {
		if (focused) for (const hostId of hosts()) void check(hostId);
	});
	return () => {
		stopFocus();
		Promise.resolve(unlisten)
			.then((stop) => stop?.())
			.catch(() => {});
	};
}
