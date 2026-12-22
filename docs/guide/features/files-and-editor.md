---
title: Files and the editor
description: Browse a Workspace's files, edit them in the built-in editor, read markdown, images and PDFs, pop a file out into its own window, or open the Workspace in your own IDE.
sidebar:
  order: 10
---

Abundio has a file explorer and a built-in editor, so you can read and fix what your Agents write without switching apps. It is the same editor as VS Code (Monaco), with syntax colours, find and undo. It is meant for quick reading and edits, not as a full IDE: when you want one, open the Workspace in your own with one click.

## The explorer

The explorer is the **Explorer** tab of the right sidebar. Show or hide it with **Cmd+Shift+E** (macOS) / **Ctrl+Shift+E** (Windows/Linux). It shows the Active workspace's folder as a tree.

- Click a folder to open or close it.
- Click a file to open it.
- **Cmd+click** (macOS) / **Ctrl+click** (Windows/Linux) a file to open it in its own window (see [File windows](#file-windows)).

Right-click a file for:

- **Open in New Tab**, **Open Beside** (a new pane to the right), **Open Below**
- **Open in Separate Window**
- **Open in Diff Viewer**, for `.diff` and `.patch` files
- **Reveal in Finder** (Explorer on Windows, the file manager on Linux)
- **Copy Relative Path** and **Copy Path**
- **Rename** and **Delete**

Right-click a folder, or the empty space below the tree, for **New File…** and **New Folder…**.

To find a file by name instead, press **Cmd+P** (macOS) / **Ctrl+P** (Windows/Linux). To search inside files, see [Search](search.md).

## File panes

An open file lives in a **File pane**, a pane like a terminal pane. By default a file opens in a new Tab. If a Tab already shows that file, Abundio goes to it instead of opening it twice. You can split, move and close File panes like any other pane (see [Panes and tabs](../basics/panes-and-tabs.md)).

Other ways to open a file:

- **From a terminal.** File paths that programs print (compiler errors, test output, an Agent's answer) become links when you hover them. **Cmd+click** (macOS) / **Ctrl+click** (Windows/Linux) opens the file. A path ending in a line number, such as `src/app.ts:42`, jumps to that line.
- **By dragging** files from Finder or Explorer onto the Window. Dropped on the edge of a pane, a file opens beside it; dropped elsewhere, it opens in a new Tab. Dropped in the middle of a terminal, the file's path is typed in instead.
- **From the git panel**, which opens diffs. See [Git changes and worktrees](git-changes-and-worktrees.md).

## Editing

Type to edit. Save with **Cmd+S** (macOS) / **Ctrl+S** (Windows/Linux). Right-click in the editor for copy and paste, **Format Document**, **Toggle Word Wrap**, **Find**, the editor's own **Command Palette**, and pane actions such as **Split Right** and **Close Pane**.

Abundio watches open files:

- If a file changes on disk and you have no unsaved edits, the pane reloads by itself. This is what you want while an Agent edits the file.
- If you do have unsaved edits, a bar asks you to **Reload from disk** or **Keep my edits**.
- If the file is deleted, a bar offers to close the pane, or **Save to re-create** it when you have unsaved edits.

Closing a pane, a Tab or the app with unsaved edits asks you first. If a Workspace is closed from somewhere else, by an Agent or on another computer, [its unsaved text is kept for you](remote-hosts.md#unsaved-text-of-a-workspace-that-closed).

In **Settings ▸ Editor**, **Wrap long lines in the editor** turns on line wrapping for every file and diff.

## Markdown

A markdown file shows one view at a time:

- **Rendered**: the formatted document, with tables, code blocks and Mermaid diagrams. It shows your unsaved edits as well.
- **Source**: the text, to edit.

Switch with the switch in the pane's title bar, or press **Cmd+Shift+M** (macOS) / **Ctrl+Shift+M** (Windows/Linux). Each pane remembers its view. A markdown file opens rendered, unless you turn off **Open markdown rendered** in **Settings ▸ Editor**. While a file has merge conflicts it shows source only.

In the rendered view, the title bar also has **Find**, **Print**, and a button that switches between following your theme's colours and a white "printed paper" look. A link to another markdown file in the Workspace opens it in a new Tab; **Cmd+click** (macOS) / **Ctrl+click** (Windows/Linux) opens it in a File window. Web links open in your browser.

To see the rendering while you edit the source, right-click the pane and choose **Open Preview Beside**. This adds a live preview pane next to it.

## Images and PDFs

- **Images** open in an image viewer.
- **PDFs** open read-only, on white pages. You can select and copy text, find, zoom, print and use the PDF's own outline. The pane remembers its page and zoom, and reloads at the same page when the file changes.

Files Abundio cannot show, such as binaries, open as a short notice with their size.

## File windows

A **File window** shows a file in its own window, outside the main Window. Use it to keep a plan or a spec in view on a second screen while your Agents work.

Open one with **Open in Separate Window**: from a File pane's right-click menu or title bar, from the explorer, from the git panel, or with **Cmd+click** (macOS) / **Ctrl+click** (Windows/Linux) on a file. It shows what the pane shows: a text file (which you can edit and save), a markdown file (rendered or source), an image, a PDF, or a diff.

- There is at most one File window per file. Opening it again brings the window forward.
- When you close a Workspace, its File windows close too, and they come back when you open the Workspace again. Closing a File window yourself forgets it.
- When you switch to a Workspace, its File windows come to the front without taking keyboard focus.
- A File window and a File pane of the same file each have their own edits. Saving in one reaches the other as a change on disk.

The **Open in separate window** shortcut has no default key. You can give it one in **Settings ▸ Keyboard**.

## Open in your own editor

The button to the right of the Tab bar opens the Workspace in a desktop editor or IDE (development environment) you have installed: VS Code, VS Code Insiders, Cursor, Windsurf, Zed, Sublime Text, Xcode, Android Studio and the JetBrains IDEs (IntelliJ IDEA, WebStorm, PyCharm, PhpStorm, GoLand, CLion, RubyMine, Rider, RustRover, DataGrip). Abundio finds them by itself.

- Click the button to open the Workspace folder, together with the file in the focused pane if there is one.
- Click the arrow beside it to choose another editor. Abundio remembers your choice.

For a Workspace on a [remote Host](remote-hosts.md), only editors that can open a folder over SSH are offered.

See [Keyboard shortcuts](../reference/keyboard-shortcuts.md) for all shortcuts; you can change them in **Settings ▸ Keyboard**.
