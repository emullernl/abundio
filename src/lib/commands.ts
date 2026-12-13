/**
 * Every backend command, from the one table that declares them
 * (`src-tauri/crates/abundio-core/commands.json`, ADR-0089). Rust reads the
 * same file for which commands may block, and its tests hold the table to
 * the code that answers each command.
 *
 * The table has four sections, by how a command is reached:
 *
 * - **desktop**: always on the computer the app runs on, whatever the Host:
 *   windows, the app badge, the updater, the clipboard, launching apps.
 * - **ownCommand**: about a Profile's own data, with a Tauri command of its
 *   own, so always this computer's for now.
 * - **handler**: runs on the Host of the Workspace or Profile it is about,
 *   through the one host-command handler (`host_api.rs`). `route` says which
 *   argument decides the backend (`hostRouting.ts`); `blocks` that it must
 *   stay off the async runtime.
 * - **namedHost**: only ever sent to a Host by name (`joinedApi.callOn`).
 *
 * `args` names the arguments, `?` at the end for an optional one, as keys:
 * TypeScript keeps a JSON file's keys but not its values. The value is
 * `"routing"` when only the router reads the argument, else `true`. `demo`
 * says what demo mode does: `answer` (a case in `demo/mockInvoke.ts`) or
 * `inert` (nothing, and `undefined` comes back).
 */
import table from "../../src-tauri/crates/abundio-core/commands.json";

type Table = typeof table;
type Section = keyof Table;

/** Commands a Window may send without naming a Host. */
export type Command =
	| keyof Table["desktop"]
	| keyof Table["ownCommand"]
	| keyof Table["handler"];
/** Commands that may be sent to a Host by name. */
export type HostCommand = keyof Table["handler"] | keyof Table["namedHost"];

type Entries = Table["desktop"] &
	Table["ownCommand"] &
	Table["handler"] &
	Table["namedHost"];
type ArgKey<C extends keyof Entries> = Entries[C] extends { args: infer A }
	? keyof A & string
	: never;
type Optional<K extends string> = K extends `${infer N}?` ? N : never;
type Needed<K extends string> = K extends `${string}?` ? never : K;

/** The arguments of one command: the needed ones, and the optional ones. */
export type CommandArgs<C extends keyof Entries> = [ArgKey<C>] extends [never]
	? Record<string, never>
	: { [K in Needed<ArgKey<C>>]: unknown } & {
			[K in Optional<ArgKey<C>>]?: unknown;
		};

/** A command with its arguments, as the parameters of a function: an
 *  undeclared command or argument, or a missing one, fails the type check. */
export type CallOf<C extends keyof Entries> = {
	[K in C]: [Needed<ArgKey<K>>] extends [never]
		? [command: K, args?: CommandArgs<K>]
		: [command: K, args: CommandArgs<K>];
}[C];
/** A call that leaves the choice of backend to the router. */
export type Call = CallOf<Command>;
/** A call the host handler answers, on whichever backend. */
export type HandlerCall = CallOf<keyof Table["handler"]>;
/** A call to a Host by name. */
export type HostCall = CallOf<HostCommand>;

/** What decides the backend of a call. */
export type RouteBy = "workspace" | "tab" | "pane" | "pty" | "path" | "profile";

/** How one command is routed. `arg` may be a dotted path into the
 *  arguments (`params.rootPath`); `split` names a list argument whose items
 *  may belong to different backends, each by its `key` (no `key`: the item
 *  itself). */
export type Route =
	/** The Window's own backend. */
	| { by: "own" }
	/** Always this computer, whatever the Window's own backend. */
	| { by: "local" }
	| { by: RouteBy; arg: string; or?: { by: RouteBy; arg: string } }
	| { split: string; by: RouteBy; key?: string };

export type CommandScope = "host" | "desktop";

export interface CommandEntry {
	args?: Record<string, true | "routing">;
	demo: "answer" | "inert";
	note?: string;
	/** `handler` commands only. */
	route?: Route;
	blocks?: boolean;
}

/** The table, looked up by any name. */
export const COMMANDS = table as unknown as Record<
	Section,
	Record<string, CommandEntry>
>;

const ENTRIES: ReadonlyMap<string, CommandEntry & { section: Section }> =
	new Map(
		(Object.keys(COMMANDS) as Section[]).flatMap((section) =>
			Object.entries(COMMANDS[section]).map(
				([name, entry]) => [name, { ...entry, section }] as const,
			),
		),
	);

export function commandEntry(
	command: string,
): (CommandEntry & { section: Section }) | undefined {
	return ENTRIES.get(command);
}

/** Whether `command` runs through the one host-command handler. */
export function isHandlerCommand(command: string): boolean {
	return ENTRIES.get(command)?.section === "handler";
}

/** Where `command` runs. Unknown commands are host: the safe default for a
 *  command that touches a Workspace. */
export function commandScope(command: string): CommandScope {
	return ENTRIES.get(command)?.section === "desktop" ? "desktop" : "host";
}
