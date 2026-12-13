# Backend commands are declared once, in a data file both languages read

Facts about one host command were written by hand in up to seven places: the `ipc.ts` wrapper, the handler list, the routing table, the scope list, the demo's answers, the Rust branch and the rule for which commands may block. Forgetting one was easy, and the worst case was silent: a misspelled routing argument sent an action on a remote Workspace to the wrong computer.

So every command is declared in one JSON file, `src-tauri/crates/abundio-core/commands.json`: how it is reached, its arguments, its route, whether it may block, and what demo mode does. The frontend imports it (`src/lib/commands.ts`) and derives the routing, the scope and the types of every call; the core crate embeds it and reads the blocking flag at run time. The wrappers, the Rust branches and the demo's answers stay hand-written and are checked against it.

## Considered Options

- **A TypeScript table that Rust tests parse.** Rejected: Rust needs the blocking flag at run time, not only in tests, and cannot read TypeScript then.
- **Declaring commands in Rust and generating the TypeScript.** Rejected: it needs a build step and a generated file to keep fresh, and the routes are the frontend's business.
- **One flat list with a field for how each command is reached.** Rejected: TypeScript keeps the keys of an imported JSON file but widens its values to `string`, so it could not refuse a desktop command sent to a Host. Hence the four sections, and arguments as keys (`"baseBranch?"` for an optional one).

## Consequences

- An undeclared command or argument, a missing required argument, or a command sent where it may not go fails the type check.
- Rust tests hold the table to the code: each host command's arguments are asked of serde without running the command (`arg_probe.rs`), and each Tauri command's are read from its signature (`command_table_scan.rs`).
- A routing argument that is still missing at run time goes to the Window's own backend, as before, with one warning per command, also while nothing is joined.
- The file lives under `src-tauri/` because the Linux server build mounts only that folder. Vite ignores `src-tauri/` except for this file.
- Commands the server only answers for its own tests (`server_ping`) are not in the table: the app never sends them.
