//! Dates, moments and durations.
//!
//! A moment always has its offset from UTC. Named time zones are not
//! here: their rules change, so two machines could give two answers.

use crate::Decimal;
use std::{fmt, str::FromStr};

const DAY: i64 = 86_400_000;

/// A calendar day from 0001-01-01 to 9999-12-31, as days from 1970-01-01.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Date(i32);

/// A moment: milliseconds from 1970-01-01T00:00:00Z, and the offset
/// from UTC in minutes that it is shown in.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct DateTime {
    millis: i64,
    offset: i16,
}

/// A length of time in milliseconds.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Duration(pub i64);

/// Days from 1970-01-01 to a day of the Gregorian calendar.
fn to_days(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let (era, in_era) = (year.div_euclid(400), year.rem_euclid(400));
    let in_year = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    era * 146_097 + in_era * 365 + in_era / 4 - in_era / 100 + in_year - 719_468
}

/// The year, month and day of a day number.
fn from_days(days: i64) -> (i64, i64, i64) {
    let days = days + 719_468;
    let (era, in_era) = (days.div_euclid(146_097), days.rem_euclid(146_097));
    let year = (in_era - in_era / 1460 + in_era / 36_524 - in_era / 146_096) / 365;
    let in_year = in_era - (365 * year + year / 4 - year / 100);
    let part = (5 * in_year + 2) / 153;
    let month = if part < 10 { part + 3 } else { part - 9 };
    let year = year + era * 400 + i64::from(month <= 2);
    (year, month, in_year - (153 * part + 2) / 5 + 1)
}

/// A whole number written with exactly these digits.
fn number(text: &str, from: usize, to: usize) -> Option<i64> {
    let digits = text.get(from..to)?;
    let all = digits.bytes().all(|b| b.is_ascii_digit());
    all.then(|| digits.parse().ok()).flatten()
}

impl Date {
    pub fn new(days: i32) -> Option<Self> {
        let range = to_days(1, 1, 1)..=to_days(9999, 12, 31);
        range.contains(&days.into()).then_some(Self(days))
    }

    pub fn days(self) -> i32 {
        self.0
    }

    /// The year, the month (1 to 12) and the day of the month.
    pub fn parts(self) -> (i64, i64, i64) {
        from_days(self.0.into())
    }

    /// 1 for Monday to 7 for Sunday. 1970-01-01 was a Thursday.
    pub fn weekday(self) -> i64 {
        (i64::from(self.0) + 3).rem_euclid(7) + 1
    }

    /// The date later by a number of months. A day the month does not
    /// have becomes its last day: 2026-01-31 plus 1 month is 2026-02-28.
    pub fn plus_months(self, months: i64) -> Option<Self> {
        let (year, month, day) = self.parts();
        let month = (year * 12 + month - 1).checked_add(months)?;
        let (year, month) = (month.div_euclid(12), month.rem_euclid(12) + 1);
        if !(1..=9999).contains(&year) {
            return None;
        }
        let next = if month == 12 {
            (year + 1, 1)
        } else {
            (year, month + 1)
        };
        let last = to_days(next.0, next.1, 1) - to_days(year, month, 1);
        let days = i32::try_from(to_days(year, month, day.min(last))).ok()?;
        Self::new(days)
    }

    /// The day later by a number of days (earlier if it is negative).
    pub fn plus(self, days: i64) -> Option<Self> {
        let days = i64::from(self.0).checked_add(days)?;
        Self::new(i32::try_from(days).ok()?)
    }
}

/// Written as `2026-12-18`.
impl FromStr for Date {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let read = || {
            let date = (
                number(text, 0, 4)?,
                number(text, 5, 7)?,
                number(text, 8, 10)?,
            );
            let days = to_days(date.0, date.1, date.2);
            // A day that is not in the calendar comes back as another day.
            let real = text.len() == 10
                && &text[4..5] == "-"
                && &text[7..8] == "-"
                && from_days(days) == date;
            Self::new(i32::try_from(days).ok()?).filter(|_| real)
        };
        read().ok_or("a date is a real day like 2026-12-18")
    }
}

impl fmt::Display for Date {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let (year, month, day) = from_days(self.0.into());
        write!(f, "{year:04}-{month:02}-{day:02}")
    }
}

impl DateTime {
    /// `None` if the offset is a day or more, or the year is not 1 to 9999.
    pub fn new(millis: i64, offset: i16) -> Option<Self> {
        let local = millis.checked_add(i64::from(offset) * 60_000)?;
        let day = i32::try_from(local.div_euclid(DAY))
            .ok()
            .and_then(Date::new);
        (offset.abs() < 24 * 60 && day.is_some()).then_some(Self { millis, offset })
    }

    pub fn millis(self) -> i64 {
        self.millis
    }

    pub fn offset(self) -> i16 {
        self.offset
    }

    /// The day of the moment, in its own offset.
    pub fn date(self) -> Date {
        let local = self.millis + i64::from(self.offset) * 60_000;
        Date(local.div_euclid(DAY) as i32)
    }

    /// The moment later by a duration, with the same offset.
    pub fn plus(self, duration: Duration) -> Option<Self> {
        Self::new(self.millis.checked_add(duration.0)?, self.offset)
    }

    /// The moment earlier by a duration, with the same offset.
    pub fn minus(self, duration: Duration) -> Option<Self> {
        Self::new(self.millis.checked_sub(duration.0)?, self.offset)
    }
}

/// Written as `2026-12-18T09:30:00+03:00`. Milliseconds are optional:
/// `09:30:00.250`. The offset is needed; `Z` means `+00:00`.
impl FromStr for DateTime {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let read = || {
            let date: Date = text.get(..10)?.parse().ok()?;
            let (hour, minute, second) = (
                number(text, 11, 13)?,
                number(text, 14, 16)?,
                number(text, 17, 19)?,
            );
            let marks = [&text[10..11], &text[13..14], &text[16..17]] == ["T", ":", ":"];
            let (millis, zone) = match text.get(19..20)? {
                "." => (number(text, 20, 23)?, text.get(23..)?),
                _ => (0, text.get(19..)?),
            };
            let offset = match zone {
                "Z" => 0,
                _ => {
                    let sign = if zone.get(..1)? == "-" { -1 } else { 1 };
                    let (hours, minutes) = (number(zone, 1, 3)?, number(zone, 4, 6)?);
                    let fine = zone.len() == 6
                        && &zone[3..4] == ":"
                        && ["+", "-"].contains(&&zone[..1])
                        && minutes < 60;
                    fine.then_some(sign * (hours * 60 + minutes))?
                }
            };
            let fine = marks && hour < 24 && minute < 60 && second < 60;
            let local =
                i64::from(date.0) * DAY + ((hour * 60 + minute) * 60 + second) * 1000 + millis;
            Self::new(local - offset * 60_000, i16::try_from(offset).ok()?).filter(|_| fine)
        };
        read().ok_or("a moment is like 2026-12-18T09:30:00+03:00, always with an offset")
    }
}

impl fmt::Display for DateTime {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let local = self.millis + i64::from(self.offset) * 60_000;
        let (day, time) = (local.div_euclid(DAY), local.rem_euclid(DAY));
        let (seconds, millis) = (time / 1000, time % 1000);
        let (year, month, day) = from_days(day);
        let clock = (seconds / 3600, seconds / 60 % 60, seconds % 60);
        write!(
            f,
            "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}",
            clock.0, clock.1, clock.2
        )?;
        if millis > 0 {
            write!(f, ".{millis:03}")?;
        }
        let (sign, offset) = (if self.offset < 0 { '-' } else { '+' }, self.offset.abs());
        write!(f, "{sign}{:02}:{:02}", offset / 60, offset % 60)
    }
}

/// Written in seconds: `90s`, `0.25s`, `-3600s`.
impl FromStr for Duration {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let seconds = text
            .strip_suffix('s')
            .and_then(|number| number.parse::<Decimal>().ok());
        let millis = seconds.and_then(|seconds| i64::try_from(seconds.raised(3)?).ok());
        millis
            .map(Self)
            .ok_or("a duration is seconds like 90s or 0.25s, to the millisecond")
    }
}

impl fmt::Display for Duration {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}s", Decimal::normal(self.0.into(), 3))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn dates_are_days_of_the_real_calendar() {
        let days = |text: &str| text.parse::<Date>().unwrap().days();
        assert_eq!(days("1970-01-01"), 0);
        assert_eq!(days("1969-12-31"), -1);
        assert_eq!(days("2026-12-18"), 20_805);
        assert_eq!(days("2024-02-29") + 1, days("2024-03-01"));
        assert_eq!(days("2000-02-29") + 1, days("2000-03-01"));
        assert_eq!(days("1900-02-28") + 1, days("1900-03-01"));
        assert_eq!(days("0001-01-01"), -719_162);
        assert!("2026-12-18".parse::<Date>() < "2026-12-19".parse());

        let bad = [
            "2026-02-29",
            "1900-02-29",
            "2026-13-01",
            "2026-00-10",
            "2026-04-31",
            "0000-01-01",
            "26-12-18",
            "2026/12/18",
            "2026-12-18 ",
            "2026-1-18",
            "２０２６-12-18",
            "",
        ];
        for text in bad {
            assert!(text.parse::<Date>().is_err(), "{text}");
        }
        assert_eq!(Date::new(days("9999-12-31") + 1), None);
        assert_eq!(Date::new(days("0001-01-01") - 1), None);
    }

    #[test]
    fn a_moment_keeps_its_offset() {
        let at = |text: &str| text.parse::<DateTime>().unwrap();
        let moscow = at("2026-12-18T12:30:00+03:00");
        assert_eq!((moscow.millis(), moscow.offset()), (1_797_586_200_000, 180));
        // The same moment in another place is another value with the same millis.
        let utc = at("2026-12-18T09:30:00Z");
        assert_eq!(utc.millis(), moscow.millis());
        assert_ne!(utc, moscow);
        assert_eq!(utc.to_string(), "2026-12-18T09:30:00+00:00");
        for text in [
            "2026-12-18T12:30:00+03:00",
            "1969-12-31T23:59:59.999-00:30",
            "2026-01-01T00:00:00.050+05:45",
            "0001-01-01T00:00:00+00:00",
            "9999-12-31T23:59:59.999-23:59",
        ] {
            assert_eq!(at(text).to_string(), text);
        }
        // The local day changes with the offset.
        assert_eq!(
            at("2026-12-31T23:00:00-05:00").millis(),
            at("2027-01-01T04:00:00Z").millis()
        );
    }

    #[test]
    fn a_moment_without_an_offset_is_rejected() {
        let bad = [
            "2026-12-18T12:30:00",
            "2026-12-18T12:30:00 +03:00",
            "2026-12-18 12:30:00+03:00",
            "2026-12-18T12:30+03:00",
            "2026-12-18T24:00:00+03:00",
            "2026-12-18T12:60:00+03:00",
            "2026-12-18T12:30:60+03:00",
            "2026-12-18T12:30:00.5+03:00",
            "2026-12-18T12:30:00+24:00",
            "2026-12-18T12:30:00+03:60",
            "2026-12-18T12:30:00+0300",
            "2026-12-18T12:30:00z",
            "2026-02-30T12:30:00Z",
            "9999-12-31T23:59:59-00:00x",
            "",
        ];
        for text in bad {
            assert!(text.parse::<DateTime>().is_err(), "{text}");
        }
        assert_eq!(DateTime::new(0, 24 * 60), None);
        assert_eq!(DateTime::new(i64::MAX, 1), None);
    }

    #[test]
    fn a_duration_moves_a_moment() {
        let at = |text: &str| text.parse::<DateTime>().unwrap();
        let length = |text: &str| text.parse::<Duration>().unwrap();
        assert_eq!(length("90s"), Duration(90_000));
        assert_eq!(length("0.25s"), Duration(250));
        assert_eq!(length("-3600s"), Duration(-3_600_000));
        for text in ["90s", "0.25s", "-3600s", "0s", "0.001s"] {
            assert_eq!(length(text).to_string(), text);
        }
        for bad in [
            "90",
            "1.5m",
            "0.0001s",
            "s",
            "PT90S",
            "9223372036854775807s",
        ] {
            assert!(bad.parse::<Duration>().is_err(), "{bad}");
        }

        let start = at("2026-12-31T23:30:00+03:00");
        let later = start.plus(length("3600s")).unwrap();
        assert_eq!(later.to_string(), "2027-01-01T00:30:00+03:00");
        assert_eq!(later.plus(length("-3600s")), Some(start));
        assert_eq!(at("9999-12-31T23:59:59Z").plus(length("1s")), None);
        assert_eq!(start.plus(Duration(i64::MAX)), None);
    }

    #[test]
    fn a_date_has_parts_and_moves_by_months() {
        let day = |text: &str| text.parse::<Date>().unwrap();
        assert_eq!(day("2026-12-20").parts(), (2026, 12, 20));
        assert_eq!(day("1970-01-01").weekday(), 4);
        assert_eq!(day("2026-12-20").weekday(), 7);
        assert_eq!(day("2026-12-21").weekday(), 1);
        assert_eq!(day("0001-01-01").weekday(), 1);
        let months = |text: &str, n: i64| day(text).plus_months(n).map(|d| d.to_string());
        assert_eq!(months("2026-01-31", 1).unwrap(), "2026-02-28");
        assert_eq!(months("2024-01-31", 1).unwrap(), "2024-02-29");
        assert_eq!(months("2026-12-20", 1).unwrap(), "2027-01-20");
        assert_eq!(months("2026-03-31", -1).unwrap(), "2026-02-28");
        assert_eq!(months("2026-12-20", -24).unwrap(), "2024-12-20");
        assert_eq!(months("9999-12-31", 1), None);
        assert_eq!(months("0001-01-01", -1), None);
        assert_eq!(months("2026-12-20", i64::MAX), None);
        assert_eq!(months("2026-12-20", i64::MIN), None);

        let at = |text: &str| text.parse::<DateTime>().unwrap().date().to_string();
        assert_eq!(at("2026-12-20T23:30:00-05:00"), "2026-12-20");
        assert_eq!(at("2026-12-21T04:30:00Z"), "2026-12-21");
        assert_eq!(at("0001-01-01T00:00:00+00:01"), "0001-01-01");
    }

    #[test]
    fn days_move_a_date() {
        let day = |text: &str| text.parse::<Date>().unwrap();
        assert_eq!(day("2024-02-28").plus(1), Some(day("2024-02-29")));
        assert_eq!(day("2026-12-31").plus(1), Some(day("2027-01-01")));
        assert_eq!(day("2027-01-01").plus(-365), Some(day("2026-01-01")));
        assert_eq!(day("9999-12-31").plus(1), None);
        assert_eq!(day("0001-01-01").plus(-1), None);
        assert_eq!(day("2026-12-18").plus(i64::MAX), None);
        assert_eq!(day("2026-12-18").plus(i64::MIN), None);
    }

    proptest! {
        #[test]
        fn text_gives_the_same_date_back(days in -719_162..=2_932_896) {
            let date = Date::new(days).unwrap();
            prop_assert_eq!(date.to_string().parse(), Ok(date));
        }

        #[test]
        fn text_gives_the_same_moment_back(millis in -62_000_000_000_000..253_000_000_000_000i64, offset in -1439..1440i16) {
            let moment = DateTime::new(millis, offset).unwrap();
            prop_assert_eq!(moment.to_string().parse(), Ok(moment));
        }

        #[test]
        fn text_gives_the_same_duration_back(millis in any::<i64>()) {
            prop_assert_eq!(Duration(millis).to_string().parse(), Ok(Duration(millis)));
        }
    }
}
