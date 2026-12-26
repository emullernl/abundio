---
status: accepted
---

# Only the Agent's own report makes a Run good

A good **Run** of a **Repeating task** closes its Tab and lets the next one start, so calling a Run good by mistake ends work and hides it. An Agent's **Ready** status is too weak for that. It says that a Turn ended, not that the work is done: the Agent may have ended with a question in plain text, may have background commands running, or may only be presumed Ready after a silence (ADR-0027). So a Run is good only when its Agent says so with a **Run report** (`abundio task done`). The same command can say that nothing is left to do, which ends the task, or that the Run failed.

An Agent that stays Ready and silent for two minutes gets one reminder. After two more silent minutes the Run has failed. A report that comes later still corrects it.

## Considered Options

- **Ready for a while means good.** Works for every Agent without instructions, but closes the Tab of an Agent that asked something in plain text or waits for a background command. Rejected.
- **Good without a report, but keep the Tab.** Loses nothing, but Tabs pile up for an Agent that never reports, and the history cannot tell done from abandoned. Rejected.
- **Read the last reply from the Agent's session files and judge it.** Needs a reader per Agent, breaks the rule that no conversation text is read from those files (ADR-0093), and still guesses. Rejected.

## Consequences

- An Agent that cannot run the `abundio` command, or may not without asking, is a poor fit: its Runs wait for the user or fail, and three failures pause the task. Abundio does not change the Agent's permissions; the user guide explains how to allow the command.
- The prompt of every Run carries a short instruction about the report.
- A Run's final text is the Agent's own summary, or else the end of its screen.
- The caller is known by its per-pane token (ADR-0054), so an Agent can report only on its own Run.

## Update (2026-12-26): a Run with nothing to do (ABUNDIO-70)

In a back-to-back task an Agent that found no work could only say done, and was started again at once, or end the whole task. It can now report `abundio task wait <seconds> "<reason>"`: the Run ends as **nothing to do**, and the next one starts after that time, or after the task's own pause if that is longer. It is still the Agent's own report that decides; silence never means that there was nothing to do.

- **It is a state of its own, not a good Run with a note.** The user must see which Runs did real work, and the rules below depend on the difference.
- **It does not count towards the set number of Runs.** That number means work done. The price is that a task that never finds work is stopped only by its end date or by the user.
- **There is no shortest wait beyond one second, and the longest is four weeks**, as for the pause. A higher minimum was considered, because Runs that are not counted could start Agents non-stop. It was left out to keep the Agent free to check often; the instruction advises five minutes or more, and the user's own pause is a firm minimum.
- **Only back-to-back tasks have it.** The others have times the user chose, which an Agent must not move.
- **Several in a row are kept as one line**, so that a quiet night does not push the Runs that did work out of the history. Their earlier reasons are lost.
