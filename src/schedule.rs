//! When the next short is due.
//!
//! The day's shorts are spread evenly between two times of day. A run only asks "how many should
//! be out by now?" and posts what is missing, so late or missed runs are made up for by the next.

use chrono::{DateTime, Duration, NaiveDate, NaiveTime, Timelike, Utc};

use crate::config::Posting;

/// The most one run posts to one platform, so catching up never looks like a flood.
pub const MOST_PER_RUN: u32 = 4;

pub fn local_day(now: DateTime<Utc>, posting: &Posting) -> NaiveDate {
    now.with_timezone(&posting.timezone).date_naive()
}

/// How many shorts should be out by this time of day.
pub fn due_by(time: NaiveTime, per_day: u32, posting: &Posting) -> u32 {
    if time < posting.from {
        return 0;
    }
    if time >= posting.until || per_day <= 1 {
        return per_day;
    }
    let passed = (time - posting.from).num_seconds() as f64;
    let whole = (posting.until - posting.from).num_seconds() as f64;
    let step = whole / f64::from(per_day - 1);
    (passed / step) as u32 + 1
}

/// When the next short is due, if the day still has one.
pub fn next_time(posted: u32, per_day: u32, posting: &Posting) -> Option<NaiveTime> {
    if posted >= per_day {
        return None;
    }
    let whole = (posting.until - posting.from).num_seconds();
    let step = whole / i64::from(per_day.max(2) - 1);
    Some(posting.from + Duration::seconds(step * i64::from(posted)))
}

/// How many shorts this run should post, when `posted` are already out today.
pub fn to_post_now(now: DateTime<Utc>, posted: u32, per_day: u32, posting: &Posting) -> u32 {
    let time = now.with_timezone(&posting.timezone).time();
    let missing = due_by(time, per_day, posting).saturating_sub(posted);
    if missing == 0 {
        return 0;
    }
    // GitHub often starts scheduled runs late or not at all, so plan with one run an hour
    // even though two are asked for.
    let hours_left = (24 - time.hour()).saturating_sub(1).max(1);
    missing.div_ceil(hours_left).clamp(1, MOST_PER_RUN)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn at(hour: u32, minute: u32) -> DateTime<Utc> {
        chrono_tz::Asia::Kolkata
            .with_ymd_and_hms(2026, 12, 27, hour, minute, 0)
            .unwrap()
            .with_timezone(&Utc)
    }

    #[test]
    fn the_day_starts_and_ends_on_time() {
        let posting = Posting::default();
        assert_eq!(to_post_now(at(7, 59), 0, 10, &posting), 0);
        assert_eq!(to_post_now(at(8, 0), 0, 10, &posting), 1);
        assert_eq!(to_post_now(at(8, 30), 1, 10, &posting), 0);
        assert_eq!(due_by(posting.until, 10, &posting), 10);
        assert_eq!(to_post_now(at(23, 0), 10, 10, &posting), 0);
        assert_eq!(next_time(0, 10, &posting), Some(posting.from));
        assert_eq!(next_time(9, 10, &posting), Some(posting.until));
        assert_eq!(next_time(10, 10, &posting), None);
    }

    #[test]
    fn every_day_reaches_ten_even_when_github_skips_most_runs() {
        let posting = Posting::default();
        // One run every 30 minutes is asked for. Keep only every second, third or fourth one,
        // with a different start each time.
        for keep in 1..=4 {
            for shift in 0..keep {
                let mut posted = 0;
                for run in (0..48).filter(|run| run % keep == shift) {
                    let now = at(0, 7) + Duration::minutes(30 * run);
                    posted += to_post_now(now, posted, 10, &posting);
                }
                assert_eq!(posted, 10, "when 1 of {keep} runs happens");
            }
        }
    }

    #[test]
    fn a_long_outage_is_made_up_for_before_midnight() {
        let posting = Posting::default();
        let mut posted = 0;
        for run in 0..10 {
            posted += to_post_now(at(19, 7) + Duration::minutes(30 * run), posted, 10, &posting);
        }
        assert_eq!(posted, 10);
    }
}
