//! When a **Repeating task** is due. Pure: every rule takes the time as
//! input, in Unix milliseconds, so clock changes, sleep and restarts are
//! tested without waiting.

use chrono::{DateTime, Datelike, Days, LocalResult, NaiveTime, TimeDelta, TimeZone, Utc};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};

const MINUTE: i64 = 60_000;

/// The longest interval or pause: four weeks.
pub const MAX_MINUTES: u32 = 28 * 24 * 60;
/// The longest an Agent may ask to wait: as long.
pub const MAX_WAIT_SECONDS: u32 = MAX_MINUTES * 60;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Schedule {
    /// Every `minutes`, counted from the start of a Run.
    Interval {
        minutes: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hours: Option<WorkingHours>,
    },
    /// Right after the last Run, `pause_minutes` after its end.
    BackToBack {
        pause_minutes: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hours: Option<WorkingHours>,
    },
    /// At `time` (`HH:MM`) on `days` (0 = Sunday), in the time zone of the
    /// computer the task was made on, wherever it runs.
    Times { days: Vec<u8>, time: String, time_zone: String },
}

/// **Working hours** (ADR-0107): Runs start by themselves only from `from` up
/// to `to` (`HH:MM`) on `days` (0 = Sunday), as the clock in `time_zone`
/// shows it. A `to` before `from` is on the next day; the window belongs to
/// the day it starts on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkingHours {
    pub days: Vec<u8>,
    pub from: String,
    pub to: String,
    pub time_zone: String,
}

impl WorkingHours {
    /// In words, without the time zone: `weekdays 09:00–18:00`.
    fn text(&self) -> String {
        format!("{} {}–{}", days_text(&self.days), self.from, self.to)
    }

    fn check(&self) -> Result<(), String> {
        check_days(&self.days)?;
        if check_time(&self.from)? == check_time(&self.to)? {
            return Err("the working hours must end at another time than they start".into());
        }
        check_zone(&self.time_zone)
    }

    /// The window `t` is in, else the next one: its first moment, and the
    /// first one after it.
    fn window(&self, t: i64) -> Option<(i64, i64)> {
        let (zone, from, to) = (self.time_zone.parse::<Tz>().ok()?, time_of(&self.from)?, time_of(&self.to)?);
        let today = DateTime::<Utc>::from_timestamp_millis(t)?.with_timezone(&zone).date_naive();
        let first = today.checked_sub_days(Days::new(1))?;
        // Two weeks: a clock change can leave nothing of one day's window.
        (0..=15).find_map(|ahead| {
            let day = first.checked_add_days(Days::new(ahead))?;
            if !self.days.contains(&weekday(day)) {
                return None;
            }
            let last = if to < from { day.succ_opt()? } else { day };
            let (open, close) = (moment(&zone, day.and_time(from))?, moment(&zone, last.and_time(to))?);
            (open < close && t < close).then_some((open, close))
        })
    }

    /// `t` when it is inside them, else the next opening.
    fn allowed_from(&self, t: i64) -> Option<i64> {
        self.window(t).map(|(open, _)| open.max(t))
    }
}

/// The time zone this computer's clock is in; `None` when it does not say by
/// name, which must never pass for UTC.
pub fn machine_time_zone() -> Option<String> {
    let zone = iana_time_zone::get_timezone().ok().filter(|z| z.parse::<Tz>().is_ok());
    if zone.is_none() {
        log::warn!("[repeating] this computer does not name its time zone");
    }
    zone
}

/// `at` as the clock in `zone` shows it: `Mon 2026-12-28 09:00`.
pub fn clock_text(at: i64, zone: &str) -> String {
    let zone = zone.parse::<Tz>().unwrap_or(Tz::UTC);
    DateTime::<Utc>::from_timestamp_millis(at)
        .map(|t| t.with_timezone(&zone).format("%a %Y-%m-%d %H:%M").to_string())
        .unwrap_or_default()
}

/// The moment the clock in `zone` shows `local`.
pub fn moment_in(zone: &str, local: chrono::NaiveDateTime) -> Option<i64> {
    moment(&zone.parse::<Tz>().ok()?, local)
}

fn minutes_text(minutes: u32) -> String {
    let (n, unit) = match minutes {
        m if m % 1440 == 0 => (m / 1440, "day"),
        m if m % 60 == 0 => (m / 60, "hour"),
        m => (m, "minute"),
    };
    format!("{n} {unit}{}", if n == 1 { "" } else { "s" })
}

fn days_text(days: &[u8]) -> String {
    const NAMES: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    let has: Vec<u8> = (1..=7).map(|d| d % 7).filter(|d| days.contains(d)).collect();
    match has.as_slice() {
        [_, _, _, _, _, _, _] => "every day".into(),
        [1, 2, 3, 4, 5] => "weekdays".into(),
        [6, 0] => "weekends".into(),
        some => some.iter().map(|d| NAMES[usize::from(*d)]).collect::<Vec<_>>().join(", "),
    }
}

fn time_of(text: &str) -> Option<NaiveTime> {
    NaiveTime::parse_from_str(text, "%H:%M").ok().filter(|_| text.len() == 5)
}

fn weekday(day: chrono::NaiveDate) -> u8 {
    day.weekday().num_days_from_sunday() as u8
}

fn check_days(days: &[u8]) -> Result<(), String> {
    if days.is_empty() {
        return Err("choose at least one weekday".into());
    }
    if days.iter().any(|d| *d > 6) {
        return Err("a weekday is 0 (Sunday) to 6 (Saturday)".into());
    }
    Ok(())
}

fn check_time(time: &str) -> Result<NaiveTime, String> {
    time_of(time).ok_or_else(|| format!("{time:?} is not a time (HH:MM)"))
}

fn check_zone(zone: &str) -> Result<(), String> {
    zone.parse::<Tz>().map(|_| ()).map_err(|_| format!("{zone:?} is not a time zone; use a name such as Europe/Amsterdam"))
}

impl Schedule {
    /// In words, without the time zone: `weekdays at 09:00`.
    pub fn text(&self) -> String {
        let text = match self {
            Schedule::Interval { minutes, .. } => format!("every {}", minutes_text(*minutes)),
            Schedule::BackToBack { pause_minutes: 0, .. } => "back-to-back".into(),
            Schedule::BackToBack { pause_minutes, .. } => format!("back-to-back, {} apart", minutes_text(*pause_minutes)),
            Schedule::Times { days, time, .. } => format!("{} at {time}", days_text(days)),
        };
        match self.hours() {
            Some(hours) => format!("{text}, {}", hours.text()),
            None => text,
        }
    }

    pub fn hours(&self) -> Option<&WorkingHours> {
        match self {
            Schedule::Interval { hours, .. } | Schedule::BackToBack { hours, .. } => hours.as_ref(),
            Schedule::Times { .. } => None,
        }
    }

    /// The time zone of its set times or working hours.
    pub fn time_zone(&self) -> Option<&str> {
        match self {
            Schedule::Times { time_zone, .. } => Some(time_zone),
            _ => self.hours().map(|h| h.time_zone.as_str()),
        }
    }

    /// Why it cannot be saved.
    pub fn check(&self) -> Result<(), String> {
        match self {
            Schedule::Interval { minutes: 0, .. } => Err("the shortest interval is 1 minute".into()),
            Schedule::Interval { minutes: n, .. } | Schedule::BackToBack { pause_minutes: n, .. } if *n > MAX_MINUTES => {
                Err("the longest interval or pause is 4 weeks".into())
            }
            Schedule::Interval { .. } | Schedule::BackToBack { .. } => self.hours().map_or(Ok(()), WorkingHours::check),
            Schedule::Times { days, time, time_zone } => {
                check_days(days)?;
                check_time(time)?;
                check_zone(time_zone)
            }
        }
    }

    /// When a Run due at `t` may start: then, or at the next opening when that
    /// is outside the working hours. Every due time goes through this.
    pub fn allowed_from(&self, t: i64) -> Option<i64> {
        self.hours().map_or(Some(t), |h| h.allowed_from(t))
    }

    /// Whether a Run due at `due` may still start at `now`, however late: it
    /// is the one that opens the working hours, and they still last.
    pub fn may_start_late(&self, due: i64, now: i64) -> bool {
        self.hours().and_then(|h| h.window(due)).is_some_and(|(open, close)| open == due && (open..close).contains(&now))
    }

    /// The opening after `due` of the working hours that last at `now`, if
    /// the task would have rested until it. `step`: its rhythm.
    fn missed_opening(&self, due: i64, now: i64, step: i64) -> Option<i64> {
        let (open, _) = self.hours()?.window(now)?;
        if open > now || open <= due {
            return None;
        }
        let before = due + (open - due) / step * step;
        (before > due && self.allowed_from(before) == Some(open)).then_some(open)
    }

    /// The first due time of a task saved or resumed at `now`.
    pub fn first(&self, now: i64) -> Option<i64> {
        match self {
            Schedule::Times { .. } => self.next_set_time(now),
            _ => self.allowed_from(now),
        }
    }

    /// The due time after a Run that starts at `now`. `None` for a
    /// back-to-back task, whose next one is known when the Run ends.
    pub fn after_start(&self, now: i64) -> Option<i64> {
        match self {
            Schedule::Interval { minutes, hours } => {
                // The Run that opens the working hours starts a moment after
                // the opening. Counted from there, the next opening of a daily
                // task would no longer be one, and slept through be lost.
                let open = hours.as_ref().and_then(|h| h.window(now)).map(|(open, _)| open);
                let from = open.filter(|open| (0..MINUTE).contains(&(now - open))).unwrap_or(now);
                self.allowed_from(from + i64::from(*minutes) * MINUTE)
            }
            Schedule::BackToBack { .. } => None,
            Schedule::Times { .. } => self.next_set_time(now),
        }
    }

    /// The due time after the Run due at `due` starts at `now`. One that opens
    /// the working hours late keeps its rhythm while they last, but the days
    /// after it count from the opening: a daily task would else be due later
    /// and later, and no longer be caught up on waking.
    pub fn after_due_start(&self, due: i64, now: i64) -> Option<i64> {
        if let Schedule::Interval { minutes, hours: Some(hours) } = self {
            let step = i64::from(*minutes) * MINUTE;
            let (_, close) = hours.window(now)?;
            if self.may_start_late(due, now) && now + step >= close {
                return self.allowed_from((due + step).max(close));
            }
        }
        self.after_start(now)
    }

    /// The due time a Run's end at `now` sets, if it sets one.
    pub fn after_end(&self, now: i64) -> Option<i64> {
        match self {
            Schedule::BackToBack { pause_minutes, .. } => self.allowed_from(now + i64::from(*pause_minutes) * MINUTE),
            _ => None,
        }
    }

    /// The due time after `due` was skipped at `now`: later than `now`, so
    /// nothing is caught up, but for the opening of the working hours that
    /// last at `now` ([`Self::may_start_late`]).
    pub fn after_skip(&self, due: i64, now: i64) -> Option<i64> {
        match self {
            Schedule::Interval { minutes, .. } => {
                let step = i64::from((*minutes).max(1)) * MINUTE;
                let missed = (now - due).max(0) / step;
                self.missed_opening(due, now, step).or_else(|| self.allowed_from(due + (missed + 1) * step))
            }
            // At least a minute, or it would be skipped again every second.
            Schedule::BackToBack { pause_minutes, .. } => {
                let step = i64::from((*pause_minutes).max(1)) * MINUTE;
                self.missed_opening(due, now, step).or_else(|| self.allowed_from(now + step))
            }
            Schedule::Times { .. } => self.next_set_time(now),
        }
    }

    /// The first set time after `now`. One the clock jumps over is moved to
    /// the next moment there is; of one that comes twice, the first counts.
    fn next_set_time(&self, now: i64) -> Option<i64> {
        let Schedule::Times { days, time, time_zone } = self else { return None };
        let (zone, time) = (time_zone.parse::<Tz>().ok()?, time_of(time)?);
        let today = DateTime::<Utc>::from_timestamp_millis(now)?.with_timezone(&zone).date_naive();
        (0..=8).find_map(|ahead| {
            let day = today.checked_add_days(Days::new(ahead))?;
            if !days.contains(&weekday(day)) {
                return None;
            }
            let at = moment(&zone, day.and_time(time))?;
            (at > now).then_some(at)
        })
    }
}

fn moment(zone: &Tz, local: chrono::NaiveDateTime) -> Option<i64> {
    // No clock change skips more than a day.
    (0..=24 * 60).find_map(|minutes| match zone.from_local_datetime(&(local + TimeDelta::minutes(minutes))) {
        LocalResult::Single(t) | LocalResult::Ambiguous(t, _) => Some(t.timestamp_millis()),
        LocalResult::None => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> i64 {
        DateTime::parse_from_rfc3339(text).unwrap().timestamp_millis()
    }

    fn times(days: &[u8], time: &str) -> Schedule {
        Schedule::Times { days: days.to_vec(), time: time.into(), time_zone: "Europe/Amsterdam".into() }
    }

    const EVERY_DAY: &[u8] = &[0, 1, 2, 3, 4, 5, 6];

    #[test]
    fn an_interval_counts_from_the_start_and_a_pause_from_the_end() {
        let now = at("2026-12-23T10:00:00Z");
        let every = Schedule::Interval { minutes: 15, hours: None };
        assert_eq!((every.first(now), every.after_start(now)), (Some(now), Some(now + 15 * MINUTE)));
        assert_eq!(every.after_end(now), None);
        let again = Schedule::BackToBack { pause_minutes: 5, hours: None };
        assert_eq!((again.first(now), again.after_start(now)), (Some(now), None));
        assert_eq!(again.after_end(now), Some(now + 5 * MINUTE));
        assert_eq!(Schedule::BackToBack { pause_minutes: 0, hours: None }.after_end(now), Some(now));
    }

    #[test]
    fn a_skipped_time_is_never_caught_up() {
        let due = at("2026-12-23T22:00:00Z");
        let morning = at("2026-12-24T07:07:00Z");
        let every = Schedule::Interval { minutes: 30, hours: None };
        assert_eq!(every.after_skip(due, morning), Some(at("2026-12-24T07:30:00Z")));
        assert_eq!(every.after_skip(due, due), Some(due + 30 * MINUTE));
        assert_eq!(Schedule::BackToBack { pause_minutes: 0, hours: None }.after_skip(due, morning), Some(morning + MINUTE));
        assert_eq!(times(EVERY_DAY, "09:00").after_skip(due, morning), Some(at("2026-12-24T08:00:00Z")));
    }

    #[test]
    fn set_times_come_on_the_chosen_weekdays_in_the_task_s_own_time_zone() {
        // A Wednesday.
        let now = at("2026-12-23T08:00:00Z");
        let workdays = times(&[1, 2, 3, 4, 5], "09:00");
        assert_eq!(workdays.first(now), Some(at("2026-12-24T08:00:00Z")), "09:00 has just been");
        assert_eq!(workdays.first(now - 1), Some(now));
        assert_eq!(times(&[1], "09:00").first(now), Some(at("2026-12-28T08:00:00Z")));
        assert_eq!(times(&[3], "09:00").after_start(now), Some(at("2026-12-30T08:00:00Z")), "a week later");
    }

    #[test]
    fn a_clock_change_neither_loses_a_run_nor_makes_two() {
        // 02:30 does not exist on 29 March 2026: the clock goes from 02:00 to 03:00.
        let night = times(EVERY_DAY, "02:30");
        let spring = night.first(at("2026-03-28T12:00:00Z")).unwrap();
        assert_eq!(spring, at("2026-03-29T03:00:00+02:00"));
        assert_eq!(night.after_start(spring), Some(at("2026-03-30T02:30:00+02:00")));
        // It comes twice on 25 October 2026.
        let first = night.first(at("2026-10-24T12:00:00Z")).unwrap();
        assert_eq!(first, at("2026-10-25T02:30:00+02:00"));
        assert_eq!(night.after_start(first), Some(at("2026-10-26T02:30:00+01:00")));
    }

    #[test]
    fn reads_as_words_and_clock_times() {
        assert_eq!(times(&[1, 2, 3, 4, 5], "09:00").text(), "weekdays at 09:00");
        assert_eq!(times(&[0, 6], "09:00").text(), "weekends at 09:00");
        assert_eq!(times(&[0, 3, 1], "09:00").text(), "Mon, Wed, Sun at 09:00");
        assert_eq!(times(EVERY_DAY, "09:00").text(), "every day at 09:00");
        assert_eq!(Schedule::Interval { minutes: 60, hours: None }.text(), "every 1 hour");
        assert_eq!(Schedule::BackToBack { pause_minutes: 5, hours: None }.text(), "back-to-back, 5 minutes apart");
        let monday = at("2026-12-28T08:00:00Z");
        assert_eq!(clock_text(monday, "Europe/Amsterdam"), "Mon 2026-12-28 09:00");
        assert_eq!(clock_text(monday, "America/New_York"), "Mon 2026-12-28 03:00");
        let nine = chrono::NaiveDate::from_ymd_opt(2026, 12, 28).unwrap().and_hms_opt(9, 0, 0).unwrap();
        assert_eq!(moment_in("Europe/Amsterdam", nine), Some(monday));
        assert!(machine_time_zone().is_none_or(|z| z.parse::<Tz>().is_ok()));
    }

    #[test]
    fn refuses_what_can_never_run() {
        assert!(Schedule::Interval { minutes: 0, hours: None }.check().is_err());
        assert!(Schedule::Interval { minutes: MAX_MINUTES + 1, hours: None }.check().is_err());
        assert!(times(&[], "09:00").check().is_err());
        assert!(times(&[7], "09:00").check().is_err());
        for bad in ["25:00", "9", "9:00", ""] {
            assert!(times(&[1], bad).check().is_err(), "{bad}");
        }
        let nowhere = Schedule::Times { days: vec![1], time: "09:00".into(), time_zone: "Mars/Base".into() };
        assert!(nowhere.check().is_err());
        assert!(times(&[1], "09:00").check().is_ok() && Schedule::BackToBack { pause_minutes: 0, hours: None }.check().is_ok());
    }

    fn hours(days: &[u8], from: &str, to: &str) -> Option<WorkingHours> {
        Some(WorkingHours { days: days.to_vec(), from: from.into(), to: to.into(), time_zone: "Europe/Amsterdam".into() })
    }

    fn every(minutes: u32, hours: Option<WorkingHours>) -> Schedule {
        Schedule::Interval { minutes, hours }
    }

    fn again(pause_minutes: u32, hours: Option<WorkingHours>) -> Schedule {
        Schedule::BackToBack { pause_minutes, hours }
    }

    const WORKDAYS: &[u8] = &[1, 2, 3, 4, 5];

    #[test]
    fn a_time_outside_the_working_hours_moves_to_the_next_opening() {
        let s = every(30, hours(WORKDAYS, "09:00", "18:00"));
        // 8 January 2027 is a Friday.
        for (t, allowed) in [
            ("2027-01-08T08:59:59+01:00", "2027-01-08T09:00:00+01:00"),
            ("2027-01-08T09:00:00+01:00", "2027-01-08T09:00:00+01:00"),
            ("2027-01-08T17:59:59+01:00", "2027-01-08T17:59:59+01:00"),
            ("2027-01-08T18:00:00+01:00", "2027-01-11T09:00:00+01:00"),
            ("2027-01-10T12:00:00+01:00", "2027-01-11T09:00:00+01:00"),
        ] {
            assert_eq!(s.allowed_from(at(t)), Some(at(allowed)), "{t}");
        }
        let once_a_week = every(30, hours(&[5], "09:00", "18:00"));
        assert_eq!(once_a_week.first(at("2027-01-08T18:00:00+01:00")), Some(at("2027-01-15T09:00:00+01:00")));
        let t = at("2027-01-10T12:00:00+01:00");
        assert_eq!((every(30, None).allowed_from(t), times(&[1], "09:00").allowed_from(t)), (Some(t), Some(t)));
    }

    #[test]
    fn a_window_past_midnight_belongs_to_the_day_it_starts_on() {
        let s = again(0, hours(&[5], "22:00", "06:00"));
        for (t, allowed) in [
            ("2027-01-08T05:00:00+01:00", "2027-01-08T22:00:00+01:00"),
            ("2027-01-08T23:00:00+01:00", "2027-01-08T23:00:00+01:00"),
            ("2027-01-09T05:59:00+01:00", "2027-01-09T05:59:00+01:00"),
            ("2027-01-09T06:00:00+01:00", "2027-01-15T22:00:00+01:00"),
            ("2027-01-09T23:00:00+01:00", "2027-01-15T22:00:00+01:00"),
        ] {
            assert_eq!(s.allowed_from(at(t)), Some(at(allowed)), "{t}");
        }
    }

    #[test]
    fn a_clock_change_keeps_the_working_hours_at_their_clock_times() {
        let day = every(60, hours(EVERY_DAY, "09:00", "18:00"));
        assert_eq!(day.first(at("2026-03-28T20:00:00+01:00")), Some(at("2026-03-29T09:00:00+02:00")));
        assert_eq!(day.first(at("2026-10-24T20:00:00+02:00")), Some(at("2026-10-25T09:00:00+01:00")));
        // 02:30 does not exist on 29 March, and comes twice on 25 October.
        let night = every(60, hours(EVERY_DAY, "02:30", "05:00"));
        assert_eq!(night.first(at("2026-03-28T20:00:00+01:00")), Some(at("2026-03-29T03:00:00+02:00")));
        let first = at("2026-10-25T02:30:00+02:00");
        assert_eq!(night.first(at("2026-10-24T20:00:00+02:00")), Some(first));
        let second = at("2026-10-25T02:30:00+01:00");
        assert_eq!(night.allowed_from(second), Some(second), "no second opening");
        assert!(!night.may_start_late(second, second));
        // A window that falls wholly in the hour that is skipped.
        let gone = every(60, hours(&[0], "02:10", "02:50"));
        assert_eq!(gone.first(at("2026-03-28T20:00:00+01:00")), Some(at("2026-04-05T02:10:00+02:00")));
    }

    #[test]
    fn the_rhythm_starts_again_at_the_opening() {
        let s = every(120, hours(WORKDAYS, "09:00", "18:00"));
        let mut t = s.first(at("2027-01-07T20:00:00+01:00")).unwrap();
        let mut starts = Vec::new();
        for _ in 0..6 {
            starts.push(clock_text(t, "Europe/Amsterdam"));
            t = s.after_start(t).unwrap();
        }
        assert_eq!(starts[..5], ["09", "11", "13", "15", "17"].map(|h| format!("Fri 2027-01-08 {h}:00")));
        assert_eq!(starts[5], "Mon 2027-01-11 09:00");
        // Starting a moment late moves nothing.
        let open = at("2027-01-07T09:00:00+01:00");
        let daily = every(1440, hours(WORKDAYS, "09:00", "18:00"));
        assert_eq!(daily.after_start(open + 900), Some(open + 1440 * MINUTE));
        assert!(daily.may_start_late(daily.after_start(open + 900).unwrap(), at("2027-01-08T09:20:00+01:00")));
        assert_eq!(daily.after_start(open + 20 * MINUTE), Some(open + 1460 * MINUTE));
        // Nor does waking late, for the days after it.
        let woke = open + 20 * MINUTE;
        assert_eq!(daily.after_due_start(open, woke), Some(open + 1440 * MINUTE));
        assert_eq!(s.after_due_start(open, woke), Some(woke + 120 * MINUTE), "the same day it follows from that Run");
        assert_eq!(s.after_due_start(open, open + 480 * MINUTE), Some(open + 1440 * MINUTE));
        assert_eq!(daily.after_due_start(woke, woke), Some(woke + 1440 * MINUTE), "its own time of day");
        let pause = again(30, hours(WORKDAYS, "09:00", "18:00"));
        assert_eq!(pause.after_end(at("2027-01-08T17:45:00+01:00")), Some(at("2027-01-11T09:00:00+01:00")));
        assert_eq!(pause.after_end(at("2027-01-08T17:15:00+01:00")), Some(at("2027-01-08T17:45:00+01:00")));
    }

    #[test]
    fn only_the_opening_may_start_late_and_only_while_its_hours_last() {
        let s = every(30, hours(WORKDAYS, "09:00", "18:00"));
        let open = at("2027-01-08T09:00:00+01:00");
        assert!(s.may_start_late(open, open) && s.may_start_late(open, at("2027-01-08T17:59:00+01:00")));
        assert!(!s.may_start_late(open, at("2027-01-08T18:00:00+01:00")));
        assert!(!s.may_start_late(open, at("2027-01-11T10:00:00+01:00")), "another day's");
        assert!(!s.may_start_late(open + 1, at("2027-01-08T10:00:00+01:00")));
        assert!(!every(30, None).may_start_late(open, open + 1));
    }

    #[test]
    fn a_skipped_time_leads_to_an_opening_slept_through_but_to_nothing_else() {
        let office = || hours(WORKDAYS, "09:00", "18:00");
        let (due, woke) = (at("2027-01-07T17:30:00+01:00"), at("2027-01-08T09:20:00+01:00"));
        let open = at("2027-01-08T09:00:00+01:00");
        for s in [every(30, office()), every(120, office()), again(0, office())] {
            assert_eq!(s.after_skip(due, woke), Some(open), "{s:?}");
            assert!(s.after_skip(open, woke).unwrap() > woke, "once: {s:?}");
        }
        // After the hours: the next day's.
        assert_eq!(every(30, office()).after_skip(due, at("2027-01-07T19:00:00+01:00")), Some(open));
        // One every three days does not run at each opening.
        let three = every(3 * 1440, office());
        let due = at("2027-01-05T12:00:00+01:00");
        assert_eq!(three.after_skip(due, at("2027-01-07T09:20:00+01:00")), Some(due + 3 * 1440 * MINUTE));
    }

    #[test]
    fn working_hours_are_kept_said_and_checked() {
        let old: Schedule = serde_json::from_str(r#"{"kind":"interval","minutes":30}"#).unwrap();
        assert_eq!(old, every(30, None));
        let old: Schedule = serde_json::from_str(r#"{"kind":"backToBack","pauseMinutes":5}"#).unwrap();
        assert_eq!(old, again(5, None));
        let s = every(30, hours(WORKDAYS, "09:00", "18:00"));
        let json = serde_json::to_value(&s).unwrap();
        assert_eq!(json["hours"], serde_json::json!({
            "days": [1, 2, 3, 4, 5], "from": "09:00", "to": "18:00", "timeZone": "Europe/Amsterdam"
        }));
        assert_eq!(serde_json::from_value::<Schedule>(json).unwrap(), s);
        assert_eq!(s.text(), "every 30 minutes, weekdays 09:00–18:00");
        assert_eq!(again(5, hours(&[5], "22:00", "06:00")).text(), "back-to-back, 5 minutes apart, Fri 22:00–06:00");
        assert_eq!((s.time_zone(), every(30, None).time_zone()), (Some("Europe/Amsterdam"), None));

        assert!(s.check().is_ok() && again(0, hours(&[0], "22:00", "06:00")).check().is_ok());
        for bad in [
            hours(&[], "09:00", "18:00"),
            hours(&[7], "09:00", "18:00"),
            hours(&[1], "9:00", "18:00"),
            hours(&[1], "09:00", "24:00"),
            hours(&[1], "09:00", "09:00"),
            hours(&[1], "09:00", "18:00").map(|h| WorkingHours { time_zone: "Mars/Base".into(), ..h }),
        ] {
            assert!(every(30, bad.clone()).check().is_err() && again(0, bad.clone()).check().is_err(), "{bad:?}");
        }
    }
}
