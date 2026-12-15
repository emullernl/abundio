/** The **Statistics filter**'s key for Turns with no Workspace id, in a
 *  filter and in the overlay's rows. Rust's `UNKNOWN_WORKSPACE_KEY` is the
 *  same string; real Workspace ids are UUIDs, so it never clashes. Kept out of
 *  `ipc.ts` so pure code can use it without loading the stores. */
export const UNKNOWN_WORKSPACE_KEY = "(unknown)";
