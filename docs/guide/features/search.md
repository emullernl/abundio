---
title: Search
description: Search the text of every file in a Workspace, and find text in a terminal's output.
sidebar:
  order: 7
---

Abundio has two kinds of search:

- **Search workspace** looks through the contents of every file in the Active workspace's folder.
- **Find in terminal** looks through one terminal's output, including what has scrolled out of sight.

To find a file by its name instead, use quick open, **Cmd+P** (macOS) / **Ctrl+P** (Windows/Linux). See [Navigator and Command palette](navigator-and-command-palette.md).

## Search workspace

Press **Cmd+Shift+F** (macOS) / **Ctrl+Shift+F** (Windows/Linux), or open the right sidebar and click its **Search** tab. Type what you are looking for; results appear while the search runs.

Next to the search box are three switches:

- **Match Case**: tell capital and small letters apart.
- **Match Whole Word**: only match whole words, so `log` does not match `login`.
- **Use Regular Expression**: treat the text as a regular expression, a pattern language for text (for example `fn \w+_test` finds every function name ending in `_test`).

Click the **⋯** below the box to show two more fields:

- **files to include**, for example `*.ts, src/**`
- **files to exclude**, for example `node_modules, dist`

Separate several patterns with commas.

### Results

Results are grouped by file, with a count at the top ("120 results in 14 files"). Click a file's header to fold it. Click a match to open the file in the editor at that line. See [Files and editor](files-and-editor.md).

**Esc** stops a search that is still running and keeps what it found so far. Press **Esc** again, or click the **×**, to clear the search.

### What is searched

- In a git repository, files your `.gitignore` leaves out are skipped. The `.git` folder is always skipped. Hidden files such as `.env` are searched.
- Files larger than 5 MB and binary files (images, compiled programs) are skipped.
- A search stops after 5,000 matches and says "result limit reached". Make the search narrower if you hit that.

The search follows the Active workspace: switch Workspace and it searches there.

## Find in terminal

Press **Cmd+F** (macOS) / **Ctrl+F** (Windows/Linux) in a terminal pane, or choose **Find** from the pane's **⋯** menu. A small search box appears in the pane's top right corner.

- Type to search. Every match is highlighted, and the current one stands out.
- **Enter** jumps to the next match, **Shift+Enter** to the previous one. The up and down arrow buttons do the same.
- **Esc** or the **×** closes the box and removes the highlights.

Find in terminal ignores capital and small letters, and searches the terminal's whole history, not only what is on screen.

It also works in a [Fleet Console](fleet-console.md) tile and in the Orchestrator's Peek. In a markdown file shown rendered, the same shortcut finds text in the rendered page.

All shortcuts on this page are defaults and can be changed in **Settings ▸ Keyboard**. See [Keyboard shortcuts](../reference/keyboard-shortcuts.md).
