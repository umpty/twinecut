//! The ways in which archives write down a moment.

use crate::model::Moment;

const DAY: i64 = 86_400;
/// From 1601, where Windows starts to count, to 1970.
const WINDOWS_EPOCH: i64 = 11_644_473_600;

/// Days from 1970 to a date of the Gregorian calendar.
fn days(year: i64, month: i64, day: i64) -> i64 {
    // The year starts in March here, so that the leap day is its last.
    let (year, month) = if month > 2 {
        (year, month - 3)
    } else {
        (year - 1, month + 9)
    };
    let of_year = (153 * month + 2) / 5 + day - 1;
    let leaps = year.div_euclid(4) - year.div_euclid(100) + year.div_euclid(400);
    year * 365 + leaps + of_year - 719_468
}

/// What a clock on the wall showed. `None` when no clock can show it.
pub(crate) fn wall(date: [u8; 3], base: i64, time: [u8; 3]) -> Option<Moment> {
    let [year, month, day] = date.map(i64::from);
    let [hour, minute, second] = time.map(i64::from);
    let real = (1..=12).contains(&month)
        && (1..=31).contains(&day)
        && hour < 24
        && minute < 60
        && second < 61;
    real.then(|| Moment {
        seconds: days(base + year, month, day) * DAY + hour * 3600 + minute * 60 + second,
        nanoseconds: 0,
        wall: true,
    })
}

/// The date and time of DOS, with steps of two seconds.
pub(crate) fn dos(date: u16, time: u16) -> Option<Moment> {
    let part = |value: u16, shift: u16, bits: u16| {
        u8::try_from(value >> shift & ((1 << bits) - 1)).unwrap_or(u8::MAX)
    };
    wall(
        [part(date, 9, 7), part(date, 5, 4), part(date, 0, 5)],
        1980,
        [part(time, 11, 5), part(time, 5, 6), part(time, 0, 5) * 2],
    )
}

/// The time of Windows: steps of 100 nanoseconds since 1601.
pub(crate) fn windows(ticks: u64) -> Option<Moment> {
    if ticks == 0 {
        return None;
    }
    let seconds = i64::try_from(ticks / 10_000_000).ok()? - WINDOWS_EPOCH;
    Some(Moment {
        seconds,
        nanoseconds: u32::try_from(ticks % 10_000_000 * 100).ok()?,
        wall: false,
    })
}

pub(crate) fn unix(seconds: i64) -> Moment {
    Moment {
        seconds,
        nanoseconds: 0,
        wall: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_days_like_the_calendar() {
        assert_eq!(days(1970, 1, 1), 0);
        assert_eq!(days(2000, 2, 29), 11_016);
        assert_eq!(days(2000, 3, 1), 11_017);
        assert_eq!(days(1969, 12, 31), -1);
        assert_eq!(days(2026, 12, 27), 20_814);
    }

    #[test]
    fn a_date_that_does_not_exist_is_no_date() {
        assert_eq!(dos(0, 0), None);
        let first = dos(33, 0).unwrap();
        assert_eq!((first.seconds, first.wall), (315_532_800, true));
        assert_eq!(windows(0), None);
        assert_eq!(windows(116_444_736_000_000_010).unwrap().nanoseconds, 1000);
    }
}
