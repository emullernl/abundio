# A Turn's tokens come from the Agent's own session files, all or nothing

Statistics shows how many tokens each **Turn** used: in, out and cached, per model, Subagents included. No Agent tells its hooks this in a usable way, and Abundio does not sit between an Agent and its provider. But every Agent we support except Gemini CLI writes the usage of each model call into its own session file or database, for its own use.

So when a Turn ends, the **Host** that runs the pane reads that record, in Rust, in the background (`turn_tokens` in the core crate). The hooks only say *which* session the pane is in and *when* a Turn started. There is one reader per Agent behind one interface, and nothing else in Abundio knows the formats.

**All or nothing.** These formats are nobody's public contract and change without notice. If a line cannot be parsed, a Subagent's file is missing, a check fails (the parts do not add up to the total the Agent wrote) or the session is not certain, the whole Turn is **not measured**. A number shown is always complete; it is never a guess, a part, or a 0 that means "unknown". A Turn with no usage records at all is not measured either.

**Four numbers per model.** Fresh input, cache write, cache read, output (thinking included). Shown as **Tokens in** (fresh input + cache write), **Tokens out** and **Cached tokens** (cache read). Writing to the cache counts as "in" because those tokens are new to the model in that call, and Agents that cache most of their prompt would otherwise seem to read almost nothing. Shares, sorting and the chart use in + out: one long conversation reads the same cached text again at every call, and would drown everything else.

**Selected by time.** A Turn is everything recorded from its start until the pane's next Turn start, on the Host's clock; a container is asked in "ms ago", and not believed when Docker took over a second to start the question. What an Agent writes just after its turn-finished hook still counts, and so does what a cancelled Turn had used. Antigravity's and Vibe's usage has no time, so a **mark** (how far the record was) is taken as each Turn starts, and a mark taken over 3 s late is refused. Grok names the prompt with each total.

**Saved later.** The Turn is saved at once, as before, and its tokens follow when two readings in a row agree: after a few seconds, for Grok after up to two minutes. No hook reply and no Agent ever waits for it. Some Agents work on after the hook that ended their Turn (Antigravity does, when a Subagent it did not wait for is done), so the record is read again after half a minute, two minutes and five minutes more, until the pane's next Turn starts, and the saved numbers follow. Work that goes on longer than that in an idle pane is missed.

**The Window says which starts are one Turn.** It owns the Turn (ADR-0018), so it sends the first and the last Turn start its Turn took in. Every start Rust sees must therefore reach the Window, also one that changes no status: a prompt sent while the Agent still works. A start the Window missed would end the reading too early.

## Considered Options

- **Add the usage up from hook payloads.** Rejected: most Agents send none, and none covers Subagents.
- **OpenTelemetry or a proxy between Agent and provider.** Rejected: it changes how the user's Agent runs, and a proxy would see the conversation.
- **Read the Agent's screen.** Rejected: rounded, different per version, and absent when the pane is narrow.
- **A hook for Codex.** Rejected: its rollout file has the records already, with Subagents in files of their own.
- **Show what could be read, marked as partial.** Rejected: partial numbers cannot be added up or compared.
- **Read inside a container with `docker cp` or a mount.** Rejected: SQLite needs its WAL file beside it. The `abundio-server` Abundio already installs in the container runs there with `turn-tokens` instead, and its answer is checked like any other untrusted input.
- **Fill in Turns from before.** Rejected: which session and which moments belong to them was never recorded.

## Consequences

- Paths in hook payloads are not trusted: a file is read only inside the Agent's own folder, under the session's own name, never over a network path or through a symbolic link. Databases are opened read-only.
- Only numbers and model names are kept. No conversation text is stored or logged, and the recorded test fixtures have theirs removed.
- When an Agent changes its format, its Turns turn to "not measured" and everything else keeps working. The reader's test fixture is the place to start.
- Two sessions in one Turn (an Agent that runs another Agent in its own pane, or `/clear` in the middle) are not measured, because whose tokens are whose cannot be told.
- What an Agent does not write down cannot be counted, such as the small call that gives a session its title. What it does write down counts, such as a compaction, so a total can differ a little from the one an Agent shows.
- Vibe does not write down which model a Subagent ran. It runs its parent's, unless it was started as one of the user's agent types, which can name another: such a Turn is not measured. A Lumo Subagent is named only by the result of the call that ran it, so a Turn cancelled while one was running is not measured either.
- A Turn still at work when the app quits or its Window closes is not measured: the Agent is stopped in the middle of a reply it never writes down or, on a remote Host, goes on with nobody there to see its end.
- Gemini CLI, custom Agents and OpenCode before version 2 are not measured.
