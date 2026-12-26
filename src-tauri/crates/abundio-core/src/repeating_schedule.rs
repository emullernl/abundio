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
    Interval { minutes: u32 },
    /// Right after the last Run, `pause_minutes` after its end.
    BackToBack { pause_minutes: u32 },
    /// At `time` (`HH:MM`) on `days` (0 = Sunday), in the time zone of the
    /// computer the task was made on, wherever it runs.
    Times { days: Vec<u8>, time: String, time_zone: String },
}

fn time_of(text: &str) -> Option<NaiveTime> {
    NaiveTime::parse_from_str(text, "%H:%M").ok().filter(|_| text.len() == 5)
}

impl Schedule {
    /// Why it cannot be saved.
    pub fn check(&self) -> Result<(), String> {
        match self {
            Schedule::Interval { minutes: 0 } => Err("the shortest interval is 1 minute".into()),
            Schedule::Interval { minutes: n } | Schedule::BackToBack { pause_minutes: n } if *n > MAX_MINUTES => {
                Err("the longest interval or pause is 4 weeks".into())
            }
            Schedule::Interval { .. } | Schedule::BackToBack { .. } => Ok(()),
            Schedule::Times { days, time, time_zone } => {
                if days.is_empty() {
                    return Err("choose at least one weekday".into());
                }
                if days.iter().any(|d| *d > 6) {
                    return Err("a weekday is 0 (Sunday) to 6 (Saturday)".into());
                }
                time_of(time).ok_or_else(|| format!("{time:?} is not a time (HH:MM)"))?;
                time_zone.parse::<Tz>().map(|_| ()).map_err(|_| format!("{time_zone:?} is not a time zone"))
            }
        }
    }

    /// The first due time of a task saved or resumed at `now`.
    pub fn first(&self, now: i64) -> Option<i64> {
        match self {
            Schedule::Times { .. } => self.next_set_time(now),
            _ => Some(now),
        }
    }

    /// The due time after a Run that starts at `now`. `None` for a
    /// back-to-back task, whose next one is known when the Run ends.
    pub fn after_start(&self, now: i64) -> Option<i64> {
        match self {
            Schedule::Interval { minutes } => Some(now + i64::from(*minutes) * MINUTE),
            Schedule::BackToBack { .. } => None,
            Schedule::Times { .. } => self.next_set_time(now),
        }
    }

    /// The due time a Run's end at `now` sets, if it sets one.
    pub fn after_end(&self, now: i64) -> Option<i64> {
        match self {
            Schedule::BackToBack { pause_minutes } => Some(now + i64::from(*pause_minutes) * MINUTE),
            _ => None,
        }
    }

    /// The due time after `due` was skipped at `now`: always later than
    /// `now`, so nothing is caught up.
    pub fn after_skip(&self, due: i64, now: i64) -> Option<i64> {
        match self {
            Schedule::Interval { minutes } => {
                let step = i64::from((*minutes).max(1)) * MINUTE;
                let missed = (now - due).max(0) / step;
                Some(due + (missed + 1) * step)
            }
            // At least a minute, or it would be skipped again every second.
            Schedule::BackToBack { pause_minutes } => Some(now + i64::from((*pause_minutes).max(1)) * MINUTE),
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
            if !days.contains(&(day.weekday().num_days_from_sunday() as u8)) {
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
        let every = Schedule::Interval { minutes: 15 };
        assert_eq!((every.first(now), every.after_start(now)), (Some(now), Some(now + 15 * MINUTE)));
        assert_eq!(every.after_end(now), None);
        let again = Schedule::BackToBack { pause_minutes: 5 };
        assert_eq!((again.first(now), again.after_start(now)), (Some(now), None));
        assert_eq!(again.after_end(now), Some(now + 5 * MINUTE));
        assert_eq!(Schedule::BackToBack { pause_minutes: 0 }.after_end(now), Some(now));
    }

    #[test]
    fn a_skipped_time_is_never_caught_up() {
        let due = at("2026-12-23T22:00:00Z");
        let morning = at("2026-12-24T07:07:00Z");
        let every = Schedule::Interval { minutes: 30 };
        assert_eq!(every.after_skip(due, morning), Some(at("2026-12-24T07:30:00Z")));
        assert_eq!(every.after_skip(due, due), Some(due + 30 * MINUTE));
        assert_eq!(Schedule::BackToBack { pause_minutes: 0 }.after_skip(due, morning), Some(morning + MINUTE));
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
    fn refuses_what_can_never_run() {
        assert!(Schedule::Interval { minutes: 0 }.check().is_err());
        assert!(Schedule::Interval { minutes: MAX_MINUTES + 1 }.check().is_err());
        assert!(times(&[], "09:00").check().is_err());
        assert!(times(&[7], "09:00").check().is_err());
        for bad in ["25:00", "9", "9:00", ""] {
            assert!(times(&[1], bad).check().is_err(), "{bad}");
        }
        let nowhere = Schedule::Times { days: vec![1], time: "09:00".into(), time_zone: "Mars/Base".into() };
        assert!(nowhere.check().is_err());
        assert!(times(&[1], "09:00").check().is_ok() && Schedule::BackToBack { pause_minutes: 0 }.check().is_ok());
    }
}
