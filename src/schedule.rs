//! When the next short is due.
//!
//! Every platform has its own times of day. A run only asks "how many should be out by now?" and
//! posts what is missing, so late or missed runs are made up for by the next. Only during the quiet
//! time of the day nothing goes out.

use chrono::{DateTime, NaiveDate, NaiveTime, Utc};

use crate::config::Posting;

/// The most one run posts to one platform, so catching up never looks like a flood.
pub const MOST_PER_RUN: u32 = 4;

pub fn local_day(now: DateTime<Utc>, posting: &Posting) -> NaiveDate {
    now.with_timezone(&posting.timezone).date_naive()
}

/// When the next short is due, if the day still has one.
pub fn next_time(posted: u32, times: &[NaiveTime]) -> Option<NaiveTime> {
    times.get(posted as usize).copied()
}

/// How many shorts this run should post, when `posted` are already out today.
pub fn to_post_now(now: DateTime<Utc>, posted: u32, times: &[NaiveTime], posting: &Posting) -> u32 {
    let time = now.with_timezone(&posting.timezone).time();
    if posting.is_quiet(time) {
        return 0;
    }
    let due = times.iter().filter(|at| **at <= time).count() as u32;
    due.saturating_sub(posted).min(MOST_PER_RUN)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, Platform};
    use chrono::{Duration, TimeZone, Timelike};

    fn shipped() -> Posting {
        let text = include_str!("../channels.toml");
        Config::parse(std::path::Path::new("."), text).unwrap().posting
    }

    fn at(hour: u32, minute: u32) -> DateTime<Utc> {
        chrono_tz::Asia::Kolkata
            .with_ymd_and_hms(2026, 12, 27, hour, minute, 0)
            .unwrap()
            .with_timezone(&Utc)
    }

    #[test]
    fn a_short_goes_out_at_each_of_the_times() {
        let posting = shipped();
        let times = posting.times(Platform::YouTube);
        assert_eq!(to_post_now(at(7, 59), 0, times, &posting), 0);
        assert_eq!(to_post_now(at(8, 0), 0, times, &posting), 1);
        assert_eq!(to_post_now(at(9, 0), 1, times, &posting), 0);
        assert_eq!(to_post_now(at(19, 1), 2, times, &posting), 3);
        assert_eq!(to_post_now(at(23, 0), 10, times, &posting), 0);
        assert_eq!(next_time(0, times), NaiveTime::from_hms_opt(8, 0, 0));
        assert_eq!(next_time(10, times), None);
    }

    #[test]
    fn nothing_goes_out_in_the_afternoon_not_even_what_was_missed() {
        let posting = shipped();
        for platform in Platform::ALL {
            let times = posting.times(platform);
            let morning = times.iter().filter(|time| time.hour() < 12).count() as u32;
            assert!(morning >= 2, "{platform} posts in the morning");
            assert!(times.iter().any(|time| time.hour() >= 21), "{platform} posts at night");
            assert_eq!(to_post_now(at(11, 59), morning - 1, times, &posting), 1);
            for minute in 0..5 * 60 {
                let now = at(12, 0) + Duration::minutes(minute);
                assert_eq!(to_post_now(now, 0, times, &posting), 0, "{platform} at {now}");
            }
            assert_eq!(to_post_now(at(17, 0), morning - 1, times, &posting), 2);
        }
    }

    #[test]
    fn every_day_is_complete_even_when_github_skips_most_runs() {
        let posting = shipped();
        // One run every 30 minutes is asked for. Keep only every second, third or fourth one,
        // with a different start each time.
        for platform in Platform::ALL {
            let times = posting.times(platform);
            for keep in 1..=4 {
                for shift in 0..keep {
                    let mut posted = 0;
                    for run in (0..48).filter(|run| run % keep == shift) {
                        let now = at(0, 7) + Duration::minutes(30 * run);
                        posted += to_post_now(now, posted, times, &posting);
                    }
                    assert_eq!(posted as usize, times.len(), "{platform}, 1 of {keep} runs");
                }
            }
        }
    }

    #[test]
    fn a_long_outage_is_made_up_for_before_midnight_but_not_all_at_once() {
        let posting = shipped();
        for platform in Platform::ALL {
            let times = posting.times(platform);
            let mut posted = 0;
            for run in 0..10 {
                let now = at(19, 7) + Duration::minutes(30 * run);
                let more = to_post_now(now, posted, times, &posting);
                assert!(more <= MOST_PER_RUN);
                posted += more;
            }
            assert_eq!(posted as usize, times.len(), "{platform}");
        }
    }
}
