---
status: accepted
---

# Working hours move the due time instead of skipping Runs

A **Repeating task** that runs on an interval or back-to-back may have **Working hours**: weekdays plus a from and a to time, in the time zone it was made in. Outside them no Run starts. We keep them inside the task's schedule and let every due time the schedule gives be moved to the next opening, so a due time outside the hours never exists.

Three parts are deliberate and may look surprising:

- **Time outside the hours is not listed as skipped Runs.** ADR-0103 skips a Run that cannot start on time and lists it. Applied to working hours, a task every 10 minutes would list some ninety skipped Runs each night. The task simply shows its next Run at the next opening.
- **The first Run of a window is caught up once, while the window is open.** ADR-0103 never catches up, so that waking from a night's sleep does not start many Agents at once. But the opening of the working day is the Run a user expects most, and a laptop is often asleep at that moment. Starting that one Run on wake, and only while its window lasts, starts at most one Agent per task, so the reason for the rule still holds.
- **Working hours limit only starts.** A Run still going when they end goes on, under its own time limit, and **Run now** works at any hour: the hours say when Abundio may begin work by itself, not when work may happen.

A window belongs to the weekday it starts on, so "Fri 22:00–06:00" ends on Saturday morning. Tasks at set times have no working hours: they already run at a chosen clock time.

## Considered Options

- **Skip due times outside the hours, as any late Run.** Rejected: the Run list fills with noise, and the next Run shown is misleading.
- **Keep the hours beside the schedule in their own column.** Rejected: every place that computes a due time would have to remember to apply them; inside the schedule it cannot be forgotten, and a change of the hours is a change of the schedule, which already recomputes the next Run.
- **Stop or pause a Run when the hours end.** Rejected: it cuts work off halfway and leaves a half-done change behind.
- **Never catch up the opening.** Rejected: on a laptop it would often lose the whole morning of an every-few-hours task.

## Consequences

- An interval counts from the opening itself when its Run starts within a minute of it, so a daily task keeps being due at the opening. When the computer woke later than that, the rest of that day follows from the Run, and the days after it count from the opening again. Run now outside the hours leaves the next due time as it was.
- Every function that produces a due time must clamp it to the hours, including those that adjust one afterwards (an Agent's wait, a `max(now)` after an edit).
- The engine's "too late" rule has one exception, checked by a pure schedule rule so it can be tested without waiting.
- A computer that fell asleep before the hours ended wakes with an older due time than the opening. That one is skipped as late, and the schedule then gives the opening as the next due time, so the exception holds for it too.
- A Run that is due but waits for its Agent to be free when the hours end moves to the next opening, and is not listed as skipped.
- Old tasks have no hours in their stored schedule and behave as before; no migration is needed.
