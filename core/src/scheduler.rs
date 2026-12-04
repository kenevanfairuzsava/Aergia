//! Pure scheduling decision logic (T19). Kept free of any I/O (database,
//! browser) so it's unit-testable against fixed clock values -- the one
//! Tokio background task that actually drives this lives in
//! `src-tauri/src/commands.rs::run_scheduler_tick`, per the task's own
//! hint to use a single background task; this module only decides what
//! that task should do with one schedule at one instant. See
//! `contracts/scheduler/v1.md`.

use std::time::Duration;

use chrono::{DateTime, Datelike, NaiveTime, TimeZone, Utc, Weekday};
use chrono_tz::Tz;

use crate::ipc::ScheduleView;

/// How long past a schedule's fire time it's still treated as "about to
/// fire, just checking a little late" rather than "missed" -- wide enough
/// to absorb [`TICK_INTERVAL`] plus some slack, narrow enough that a
/// schedule genuinely missed because the app was closed is never mistaken
/// for one still on time.
pub const MISSED_GRACE: chrono::Duration = chrono::Duration::minutes(10);

/// How often the background task re-checks every enabled schedule.
pub const TICK_INTERVAL: Duration = Duration::from_secs(60);

/// What the scheduler should do about one schedule, right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScheduleDecision {
    /// Fire now: the schedule's time (in its own timezone) has arrived
    /// today, it hasn't already run today, and not enough time has
    /// passed for [`MISSED_GRACE`] to call it missed instead.
    Fire,
    /// The schedule's time passed more than [`MISSED_GRACE`] ago today
    /// with no run recorded for it -- the app almost certainly wasn't
    /// running through it (T19, AC-4). Reported, never silently skipped,
    /// and never fired late either: a check-in hours late isn't the same
    /// action anymore.
    Missed,
    /// Nothing to do yet: today isn't a scheduled day, the time hasn't
    /// arrived, the schedule is disabled, or it already ran today.
    Wait,
}

#[derive(Debug)]
pub enum SchedulerError {
    /// `schedule.timezone` isn't a name `chrono_tz::Tz` recognizes.
    InvalidTimezone(String),
}

impl std::fmt::Display for SchedulerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SchedulerError::InvalidTimezone(tz) => write!(f, "'{tz}' is not a recognized IANA timezone name"),
        }
    }
}

impl std::error::Error for SchedulerError {}

/// Every IANA timezone name `chrono_tz` recognizes, for the frontend to
/// populate a selection list with (T24, AC-1: a schedule's timezone is
/// *selected*, not freehand-typed). Same strings `schedule.timezone`
/// accepts and `decide` parses -- there is no separate, shorter "allowed"
/// list.
pub fn available_timezones() -> Vec<&'static str> {
    chrono_tz::TZ_VARIANTS.iter().map(|tz| tz.name()).collect()
}

fn day_abbrev(weekday: Weekday) -> &'static str {
    match weekday {
        Weekday::Mon => "mon",
        Weekday::Tue => "tue",
        Weekday::Wed => "wed",
        Weekday::Thu => "thu",
        Weekday::Fri => "fri",
        Weekday::Sat => "sat",
        Weekday::Sun => "sun",
    }
}

/// `days_of_week` is a comma-separated list of lowercase 3-letter English
/// abbreviations (`"mon,tue,wed,thu,fri"`), matching the format the
/// frontend already saves (see `MockStore::seeded`'s example, predating
/// this task).
fn days_of_week_matches(days_of_week: &str, weekday: Weekday) -> bool {
    let today = day_abbrev(weekday);
    days_of_week.split(',').any(|d| d.trim().eq_ignore_ascii_case(today))
}

fn parse_time_of_day(value: &str) -> Option<NaiveTime> {
    let (h, m) = value.split_once(':')?;
    NaiveTime::from_hms_opt(h.trim().parse().ok()?, m.trim().parse().ok()?, 0)
}

/// Decides what `schedule` should do right now (`now_utc`), given the
/// `started_at` (UTC) of the most recent `'scheduled'`-trigger run
/// recorded for its account, if any -- the caller reads that from the
/// real `runs` table (`crate::runs::last_scheduled_run_started_at`);
/// nothing in this function touches a database itself.
pub fn decide(
    schedule: &ScheduleView,
    now_utc: DateTime<Utc>,
    last_scheduled_run_started_at: Option<DateTime<Utc>>,
) -> Result<ScheduleDecision, SchedulerError> {
    if !schedule.enabled {
        return Ok(ScheduleDecision::Wait);
    }

    let tz: Tz = schedule
        .timezone
        .parse()
        .map_err(|_| SchedulerError::InvalidTimezone(schedule.timezone.clone()))?;
    let now_local = now_utc.with_timezone(&tz);

    if !days_of_week_matches(&schedule.days_of_week, now_local.weekday()) {
        return Ok(ScheduleDecision::Wait);
    }

    // A malformed time_of_day shouldn't happen (validated at save time,
    // `aergia_core::ipc::validate_create_schedule`), but this is never
    // treated as an error worth surfacing -- just wait for a tick where
    // it still doesn't parse, forever, same as a day that never matches.
    let Some(fire_time) = parse_time_of_day(&schedule.time_of_day) else {
        return Ok(ScheduleDecision::Wait);
    };

    // `.single()`: a DST transition could make today's fire time not
    // exist (spring-forward gap) or exist twice (fall-back overlap) in
    // this timezone. Either way, treat it as "not time yet" rather than
    // guessing -- the next tick(s) will resolve it one way or the other
    // as real wall-clock time moves past the ambiguity.
    let Some(scheduled_today) = tz.from_local_datetime(&now_local.date_naive().and_time(fire_time)).single() else {
        return Ok(ScheduleDecision::Wait);
    };

    if now_local < scheduled_today {
        return Ok(ScheduleDecision::Wait);
    }

    if let Some(last) = last_scheduled_run_started_at {
        if last.with_timezone(&tz).date_naive() == now_local.date_naive() {
            return Ok(ScheduleDecision::Wait);
        }
    }

    if now_local - scheduled_today > MISSED_GRACE {
        Ok(ScheduleDecision::Missed)
    } else {
        Ok(ScheduleDecision::Fire)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a_schedule() -> ScheduleView {
        ScheduleView {
            id: 1,
            account_id: 1,
            time_of_day: "08:00".to_string(),
            timezone: "Asia/Jakarta".to_string(), // UTC+7, no DST
            days_of_week: "mon,tue,wed,thu,fri".to_string(),
            enabled: true,
        }
    }

    /// 2025-06-02 is a Monday.
    fn jakarta_time(hour: u32, minute: u32) -> DateTime<Utc> {
        // 08:00 Jakarta (UTC+7) == 01:00 UTC.
        chrono::Utc.with_ymd_and_hms(2025, 6, 2, hour - 7, minute, 0).unwrap()
    }

    #[test]
    fn waits_before_the_scheduled_time() {
        let decision = decide(&a_schedule(), jakarta_time(7, 59), None).unwrap();
        assert_eq!(decision, ScheduleDecision::Wait);
    }

    #[test]
    fn fires_right_at_the_scheduled_time_with_no_prior_run() {
        let decision = decide(&a_schedule(), jakarta_time(8, 0), None).unwrap();
        assert_eq!(decision, ScheduleDecision::Fire);
    }

    #[test]
    fn still_fires_a_few_minutes_late_within_the_grace_window() {
        let decision = decide(&a_schedule(), jakarta_time(8, 5), None).unwrap();
        assert_eq!(decision, ScheduleDecision::Fire);
    }

    #[test]
    fn reports_missed_once_the_grace_window_has_passed() {
        let decision = decide(&a_schedule(), jakarta_time(9, 30), None).unwrap();
        assert_eq!(decision, ScheduleDecision::Missed);
    }

    #[test]
    fn waits_once_todays_run_is_already_recorded() {
        let already_ran = jakarta_time(8, 1);
        let decision = decide(&a_schedule(), jakarta_time(9, 30), Some(already_ran)).unwrap();
        assert_eq!(
            decision,
            ScheduleDecision::Wait,
            "a run recorded today should prevent both re-firing and a false Missed report"
        );
    }

    #[test]
    fn a_run_recorded_on_a_different_day_does_not_block_today() {
        let yesterday = jakarta_time(8, 1) - chrono::Duration::days(1);
        let decision = decide(&a_schedule(), jakarta_time(8, 0), Some(yesterday)).unwrap();
        assert_eq!(decision, ScheduleDecision::Fire);
    }

    #[test]
    fn waits_on_a_day_not_in_days_of_week() {
        // 2025-06-07 is a Saturday; the fixture only lists weekdays.
        let saturday = chrono::Utc.with_ymd_and_hms(2025, 6, 7, 1, 0, 0).unwrap();
        let decision = decide(&a_schedule(), saturday, None).unwrap();
        assert_eq!(decision, ScheduleDecision::Wait);
    }

    #[test]
    fn a_disabled_schedule_always_waits_even_past_its_time() {
        let mut schedule = a_schedule();
        schedule.enabled = false;
        let decision = decide(&schedule, jakarta_time(9, 30), None).unwrap();
        assert_eq!(decision, ScheduleDecision::Wait);
    }

    #[test]
    fn an_unrecognized_timezone_is_reported_as_an_error() {
        let mut schedule = a_schedule();
        schedule.timezone = "Nowhere/Fake".to_string();
        assert!(decide(&schedule, jakarta_time(8, 0), None).is_err());
    }

    #[test]
    fn available_timezones_includes_every_timezone_used_in_these_tests() {
        let zones = available_timezones();
        assert!(zones.contains(&"Asia/Jakarta"));
        assert!(zones.contains(&"America/New_York"));
    }

    /// T24: unlike `a_schedule`'s Asia/Jakarta (UTC+7, never observes DST),
    /// America/New_York genuinely switches offset across the year -- what
    /// every test below needs. Every day of the week is included so none
    /// of these tests depend on getting a date's weekday right by hand.
    fn ny_schedule(time_of_day: &str) -> ScheduleView {
        ScheduleView {
            id: 1,
            account_id: 1,
            time_of_day: time_of_day.to_string(),
            timezone: "America/New_York".to_string(),
            days_of_week: "mon,tue,wed,thu,fri,sat,sun".to_string(),
            enabled: true,
        }
    }

    /// 2025-01-15 is well before the US's 2025 spring-forward
    /// (2025-03-09): America/New_York is on standard time (EST, UTC-5)
    /// that day, so 08:00 local is 13:00 UTC (T24, AC-2).
    #[test]
    fn fires_at_the_correct_utc_instant_while_on_standard_time() {
        let decision = decide(&ny_schedule("08:00"), Utc.with_ymd_and_hms(2025, 1, 15, 13, 0, 0).unwrap(), None).unwrap();
        assert_eq!(decision, ScheduleDecision::Fire);
    }

    /// 2025-07-15 is well after the 2025 spring-forward: America/New_York
    /// is on daylight time (EDT, UTC-4) that day, so the *same* "08:00"
    /// schedule now fires a full hour earlier in UTC (12:00, not 13:00)
    /// than it did on `fires_at_the_correct_utc_instant_while_on_standard_time`
    /// -- proving the offset is computed per-date, not fixed at UTC-5
    /// (T24, AC-2). At the instant that *would* be 08:00 under the old
    /// offset, it's really already 09:00 EDT -- an hour late, well past
    /// the grace window.
    #[test]
    fn fires_at_the_correct_utc_instant_while_on_daylight_time() {
        let schedule = ny_schedule("08:00");

        let decision = decide(&schedule, Utc.with_ymd_and_hms(2025, 7, 15, 12, 0, 0).unwrap(), None).unwrap();
        assert_eq!(decision, ScheduleDecision::Fire);

        let decision = decide(&schedule, Utc.with_ymd_and_hms(2025, 7, 15, 13, 0, 0).unwrap(), None).unwrap();
        assert_eq!(decision, ScheduleDecision::Missed);
    }

    /// 2025-03-09 is the day the US springs forward: America/New_York's
    /// local clocks jump straight from 02:00 to 03:00, so 02:30 never
    /// happens that day (`from_local_datetime` returns `None` for it, the
    /// same `LocalResult` as any other local time that doesn't exist). A
    /// schedule set for a now-nonexistent time should wait, not error or
    /// misfire (T24, AC-4).
    #[test]
    fn a_schedule_time_inside_the_spring_forward_gap_never_fires_that_day() {
        let schedule = ny_schedule("02:30");
        // Comfortably after the transition in real wall-clock terms, so
        // `now_local.date_naive()` is still 2025-03-09.
        let decision = decide(&schedule, Utc.with_ymd_and_hms(2025, 3, 9, 12, 0, 0).unwrap(), None).unwrap();
        assert_eq!(decision, ScheduleDecision::Wait);
    }

    /// 2025-11-02 is the day the US falls back: America/New_York's local
    /// clocks go from 02:00 back to 01:00, so every wall-clock time from
    /// 01:00 to 01:59:59 happens twice that day (`from_local_datetime`
    /// returns `Ambiguous`, not `Single`). A schedule set for such a time
    /// should wait rather than guess which occurrence was meant (T24,
    /// AC-4).
    #[test]
    fn a_schedule_time_inside_the_fall_back_overlap_never_fires_that_day() {
        let schedule = ny_schedule("01:30");
        let decision = decide(&schedule, Utc.with_ymd_and_hms(2025, 11, 2, 18, 0, 0).unwrap(), None).unwrap();
        assert_eq!(decision, ScheduleDecision::Wait);
    }
}
