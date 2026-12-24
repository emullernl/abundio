---
title: Supported agents
description: The AI coding agents Abundio knows, and what it does for each.
sidebar:
  order: 2
---

<!-- Generated from the app's code by src/lib/guideReference.ts. Do not edit by hand: run UPDATE_GUIDE_REFERENCE=1 npx vitest run src/lib/__tests__/guideReference.test.ts -->

Abundio knows these AI coding agents. When one is installed (its command is on your `PATH`), Abundio finds it by itself and you can start it in a pane from the Launch picker. You do not need to set anything up. In **Settings ▸ Agents** you choose which agents Abundio watches for: a watched agent is offered in the launch menus, recognised when you type its command in a terminal, and given status hooks. An agent that an Abundio update adds starts switched off there.

| Agent | Command | Live status | Starts with a task | Resumes its session |
| --- | --- | --- | --- | --- |
| [Claude Code](https://docs.claude.com/en/docs/claude-code) | `claude` | Yes | Yes | Yes |
| [GitHub Copilot CLI](https://github.com/github/copilot-cli) | `copilot` | Yes | Yes | Yes |
| [Gemini CLI](https://github.com/google-gemini/gemini-cli) | `gemini` | Yes | Yes | Yes |
| [Codex](https://github.com/openai/codex) | `codex` | Yes | Yes | Yes |
| [OpenCode](https://opencode.ai/) | `opencode` | Yes | Yes | Yes |
| [Qwen Code](https://github.com/QwenLM/qwen-code) | `qwen` | Yes | Yes | Yes |
| [Kimi Code](https://github.com/MoonshotAI/kimi-code) | `kimi` | Yes | No | Yes |
| [Grok Build](https://docs.x.ai/build/overview) | `grok` | Yes | Yes | Yes |
| [Mistral Vibe](https://docs.mistral.ai/vibe/code/cli) | `vibe` | Yes [1] | Yes | Yes |
| [Antigravity](https://antigravity.google/docs/cli/reference/) | `agy` | Yes [2] | Yes | Yes |
| [Lumo Code](https://lumo.proton.me/) | `lumo` | Yes [3] | Yes | Yes |

What the columns mean:

- **Live status**: Abundio adds small hooks to the agent's own settings, so the pane's status icon follows what the agent really does: working, waiting for you, finished or failed. It stays on working while the agent's background helpers still run. You can turn the hooks off with **Agent status hooks** in **Settings ▸ Agents**; the status icon then follows the terminal's activity only, which cannot tell when an agent waits for you.
- **Starts with a task**: a [New task](../features/new-task.md) can start this agent with your task as its first prompt.
- **Resumes its session**: when its Workspace opens again, the agent comes back in the conversation it last had in that pane. You can turn this off with **Resume the last session when agents relaunch** in **Settings ▸ Agents**.

Notes:

1. Mistral Vibe 3 and later announces its state to the terminal itself, and Abundio shows that. For an older Vibe, Abundio reads the sign Vibe puts at the start of its terminal title (`>> ` working, `? ` waiting), and one hook marks a finished turn. Both need Vibe's tab status setting (`experimental_enable_tab_status`), which is on by default. Without it, Abundio guesses from the terminal's output. From Vibe 3.1.1, two more hooks tell Abundio which session to resume.
2. Antigravity sends no hook while it waits for your approval ("Run this command?"), so Abundio reads that question from the pane's screen. Its hooks are written to `~/.gemini/config/hooks.json`, under one entry named `abundio`.
3. Lumo Code tells the terminal when it works, when it waits for you and when its turn is over, and Abundio shows that. A hook says whether the reply was finished. A reply that failed and one you stopped look the same to Abundio: both show as idle, not as an error. With Lumo's `LUMO_NO_PROGRESS` set, Abundio guesses from the terminal's output. Its hooks are written to `~/.lumo/hooks.json`, beside your own.

## Other agents

You can add any other command-line agent in **Settings ▸ Agents** as a custom agent, with a name and a command. Abundio finds it on your `PATH` and shows whether it is busy by watching its output, but it gets no hooks, so its status is a good guess rather than exact, and it does not resume its session.
