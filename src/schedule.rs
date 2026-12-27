//! When the next short is due.
//!
//! Every platform has its own times of day. A run only asks "how many should be out by now?" and
//! posts what is missing, so late or missed runs are made up for by the next. Only during the quiet
//! time of the day nothing goes out.

use chrono::{DateTime, Duration, NaiveDate, NaiveTime, Utc};

use crate::config::{Platform, Posting};

/// The most one run posts to one platform, so catching up never looks like a flood.
pub const MOST_PER_RUN: u32 = 4;

pub fn local_day(now: DateTime<Utc>, posting: &Posting) -> NaiveDate {
    now.with_timezone(&posting.timezone).date_naive()
}

/// When the next short is due, if the day still has one.
pub fn next_time(posted: u32, times: &[NaiveTime]) -> Option<NaiveTime> {
    times.get(posted as usize).copied()
}

/// How long a missed time is made up for. YouTube counts the uploads of the last 24 hours: a whole
/// day posted late in the evening would leave no room for the next one until the evening after.
fn made_up_within(platform: Platform) -> Duration {
    match platform {
        Platform::YouTube => Duration::hours(2),
        _ => Duration::days(1),
    }
}

/// How many shorts this run should post, when today some went out at the times in `posted`.
pub fn to_post_now(
    now: DateTime<Utc>,
    posted: &[NaiveTime],
    platform: Platform,
    posting: &Posting,
) -> u32 {
    let now = now.with_timezone(&posting.timezone).time();
    if posting.is_quiet(now) {
        return 0;
    }
    let times = posting.times(platform);
    let belongs = |time: &NaiveTime, at: NaiveTime| {
        *time <= at && at.signed_duration_since(*time) <= made_up_within(platform)
    };
    // Every short that is out stands for the first time it was not too late for.
    let mut open = times.to_vec();
    for at in posted {
        if let Some(index) = open.iter().position(|time| belongs(time, *at)) {
            open.remove(index);
        }
    }
    let due = open.iter().filter(|time| belongs(time, now)).count();
    due.min(times.len().saturating_sub(posted.len())).min(MOST_PER_RUN as usize) as u32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use chrono::{TimeZone, Timelike};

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

    /// One day with a run at each of these moments. Gives back when shorts went out.
    fn day(platform: Platform, runs: impl Iterator<Item = DateTime<Utc>>) -> Vec<NaiveTime> {
        let posting = shipped();
        let mut posted = Vec::new();
        for now in runs {
            let more = to_post_now(now, &posted, platform, &posting);
            assert!(more <= MOST_PER_RUN);
            let time = now.with_timezone(&posting.timezone).time();
            posted.extend((0..more).map(|_| time));
        }
        posted
    }

    fn every_half_hour(from: DateTime<Utc>, runs: i32) -> impl Iterator<Item = DateTime<Utc>> {
        (0..runs).map(move |run| from + Duration::minutes(30) * run)
    }

    fn clock(hour: u32, minute: u32) -> NaiveTime {
        NaiveTime::from_hms_opt(hour, minute, 0).unwrap()
    }

    #[test]
    fn a_short_goes_out_at_each_of_the_times() {
        let posting = shipped();
        let youtube = |hour, minute, posted: &[NaiveTime]| {
            to_post_now(at(hour, minute), posted, Platform::YouTube, &posting)
        };
        assert_eq!(youtube(7, 59, &[]), 0);
        assert_eq!(youtube(8, 0, &[]), 1);
        assert_eq!(youtube(9, 0, &[clock(8, 0)]), 0);
        assert_eq!(youtube(9, 31, &[clock(8, 0)]), 1);
        let times = posting.times(Platform::YouTube);
        assert_eq!(youtube(23, 0, times), 0);
        assert_eq!(next_time(0, times), Some(clock(8, 0)));
        assert_eq!(next_time(10, times), None);
    }

    #[test]
    fn nothing_goes_out_in_the_afternoon_not_even_what_was_missed() {
        let posting = shipped();
        for platform in Platform::ALL {
            let times = posting.times(platform);
            let morning = times.iter().filter(|time| time.hour() < 12).count();
            assert!(morning >= 2, "{platform} posts in the morning");
            assert!(times.iter().any(|time| time.hour() >= 21), "{platform} posts at night");
            for minute in 0..5 * 60 {
                let now = at(12, 0) + Duration::minutes(minute);
                assert_eq!(to_post_now(now, &[], platform, &posting), 0, "{platform} at {now}");
            }
            assert!(to_post_now(at(17, 0), &times[..morning], platform, &posting) == 1);
        }
    }

    #[test]
    fn every_day_is_complete_even_when_github_skips_most_runs() {
        // One run every 30 minutes is asked for. Keep only every second, third or fourth one,
        // with a different start each time.
        for platform in Platform::ALL {
            for keep in 1..=4 {
                for shift in 0..keep {
                    let runs = every_half_hour(at(0, 7), 48).skip(shift).step_by(keep);
                    let posted = day(platform, runs).len();
                    let wanted = shipped().times(platform).len();
                    // Two hours between two runs are just too long for YouTube now and then.
                    let least = if keep == 4 { wanted - 2 } else { wanted };
                    assert!(
                        (least..=wanted).contains(&posted),
                        "{platform}, 1 of {keep}: {posted}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_long_outage_is_made_up_for_before_midnight_but_not_all_at_once() {
        for platform in [Platform::Instagram, Platform::Facebook] {
            let posted = day(platform, every_half_hour(at(19, 7), 10));
            assert_eq!(posted.len(), shipped().times(platform).len(), "{platform}");
        }
    }

    #[test]
    fn youtube_leaves_room_for_the_next_day() {
        // Refused until 22:05, because the day before went out late in the evening.
        let late = day(Platform::YouTube, every_half_hour(at(22, 5), 4));
        assert_eq!(late.len(), 3, "20:45, 21:15 and 22:00 are left: {late:?}");
    }
}
