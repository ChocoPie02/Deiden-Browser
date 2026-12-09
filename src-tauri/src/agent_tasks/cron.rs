//! Five-field cron (minute, hour, day of month, month, day of week) read in
//! a time zone, for routines scheduled on this device without the cloud.

use chrono::{DateTime, Datelike, NaiveDate, TimeZone, Timelike, Utc};

const WEEKDAYS: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];
const MONTHS: [&str; 12] = [
  "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];
/// How far ahead a next fire is looked for.
const HORIZON_DAYS: i64 = 366 * 5;

#[derive(Debug, Clone, PartialEq)]
pub struct Cron {
  minutes: Vec<bool>,
  hours: Vec<bool>,
  days: Vec<bool>,
  months: Vec<bool>,
  weekdays: Vec<bool>,
  /// Day of month and day of week are both restricted: either one matches.
  either_day: bool,
}

fn value(text: &str, names: &[&str], offset: u32) -> Option<u32> {
  if let Ok(n) = text.parse::<u32>() {
    return Some(n);
  }
  let lower = text.to_ascii_lowercase();
  names
    .iter()
    .position(|name| *name == lower)
    .map(|index| index as u32 + offset)
}

/// One field as a set of allowed values in `min..=max`. Returns the set and
/// whether the field was `*` (or `*/1`).
fn field(text: &str, min: u32, max: u32, names: &[&str], offset: u32) -> Option<(Vec<bool>, bool)> {
  let mut allowed = vec![false; max as usize + 1];
  let mut any = false;
  for part in text.split(',') {
    let (range, step) = match part.split_once('/') {
      Some((range, step)) => (range, step.parse::<u32>().ok().filter(|s| *s > 0)?),
      None => (part, 1),
    };
    let (low, high) = if range == "*" {
      if step == 1 {
        any = true;
      }
      (min, max)
    } else if let Some((low, high)) = range.split_once('-') {
      (value(low, names, offset)?, value(high, names, offset)?)
    } else {
      let start = value(range, names, offset)?;
      (start, if step > 1 { max } else { start })
    };
    if low < min || high > max || low > high {
      return None;
    }
    let mut n = low;
    while n <= high {
      allowed[n as usize] = true;
      n += step;
    }
  }
  Some((allowed, any))
}

impl Cron {
  pub fn parse(text: &str) -> Option<Self> {
    let fields: Vec<&str> = text.split_whitespace().collect();
    let [minute, hour, day, month, weekday] = fields.as_slice() else {
      return None;
    };
    let (minutes, _) = field(minute, 0, 59, &[], 0)?;
    let (hours, _) = field(hour, 0, 23, &[], 0)?;
    let (days, any_day) = field(day, 1, 31, &[], 0)?;
    let (months, _) = field(month, 1, 12, &MONTHS, 1)?;
    let (mut weekdays, any_weekday) = field(weekday, 0, 7, &WEEKDAYS, 0)?;
    if weekdays[7] {
      weekdays[0] = true;
    }
    weekdays.truncate(7);
    Some(Self {
      minutes,
      hours,
      days,
      months,
      weekdays,
      either_day: !any_day && !any_weekday,
    })
  }

  fn day_matches(&self, date: NaiveDate) -> bool {
    if !self.months[date.month() as usize] {
      return false;
    }
    let by_day = self.days[date.day() as usize];
    let by_weekday = self.weekdays[date.weekday().num_days_from_sunday() as usize];
    if self.either_day {
      by_day || by_weekday
    } else {
      by_day && by_weekday
    }
  }

  /// The first fire strictly after `after`, read in `zone`. A local time the
  /// clocks skip is no fire; a repeated one fires once, the first time.
  pub fn next_after<Z: TimeZone>(&self, zone: &Z, after: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let local = after.with_timezone(zone).naive_local();
    let mut date = local.date();
    let first_minute = local.hour() * 60 + local.minute() + 1;
    for day in 0..HORIZON_DAYS {
      if day > 0 {
        date = date.succ_opt()?;
      }
      if !self.day_matches(date) {
        continue;
      }
      let from = if day == 0 { first_minute } else { 0 };
      for minute_of_day in from..24 * 60 {
        let (hour, minute) = (minute_of_day / 60, minute_of_day % 60);
        if !self.hours[hour as usize] || !self.minutes[minute as usize] {
          continue;
        }
        let naive = date.and_hms_opt(hour, minute, 0)?;
        if let Some(at) = zone.from_local_datetime(&naive).earliest() {
          let at = at.with_timezone(&Utc);
          if at > after {
            return Some(at);
          }
        }
      }
    }
    None
  }
}

/// The next fire of `cron` in the IANA zone `timezone` after `after`.
pub fn next_fire(cron: &str, timezone: &str, after: DateTime<Utc>) -> Option<DateTime<Utc>> {
  let cron = Cron::parse(cron)?;
  match timezone.trim() {
    "" | "UTC" | "Etc/UTC" => cron.next_after(&Utc, after),
    zone => cron.next_after(&zone.parse::<chrono_tz::Tz>().ok()?, after),
  }
}

/// Whether a schedule can ever fire.
pub fn is_valid(cron: &str, timezone: &str) -> bool {
  let zone_ok = matches!(timezone.trim(), "UTC" | "Etc/UTC")
    || timezone.trim().parse::<chrono_tz::Tz>().is_ok();
  zone_ok && next_fire(cron, timezone, Utc::now()).is_some()
}

#[cfg(test)]
mod tests {
  use super::*;

  fn at(text: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(text)
      .unwrap()
      .with_timezone(&Utc)
  }

  #[test]
  fn common_shapes_fire_at_the_next_matching_minute() {
    let now = at("2026-12-09T08:30:00Z");
    assert_eq!(
      next_fire("0 9 * * *", "UTC", now),
      Some(at("2026-12-09T09:00:00Z"))
    );
    assert_eq!(
      next_fire("*/15 * * * *", "UTC", now),
      Some(at("2026-12-09T08:45:00Z"))
    );
    // 2026-12-09 is a Wednesday; the next Monday is the 14th.
    assert_eq!(
      next_fire("30 7 * * MON", "UTC", now),
      Some(at("2026-12-14T07:30:00Z"))
    );
    assert_eq!(
      next_fire("0 0 1 jan *", "UTC", now),
      Some(at("2027-01-01T00:00:00Z"))
    );
    assert_eq!(
      next_fire("0 12 * * 7", "UTC", now),
      Some(at("2026-12-13T12:00:00Z"))
    );
  }

  #[test]
  fn a_fire_is_strictly_after_the_given_time() {
    let now = at("2026-12-09T09:00:00Z");
    assert_eq!(
      next_fire("0 9 * * *", "UTC", now),
      Some(at("2026-12-10T09:00:00Z"))
    );
  }

  #[test]
  fn the_time_zone_decides_the_hour() {
    let now = at("2026-12-09T00:00:00Z");
    assert_eq!(
      next_fire("0 9 * * *", "Asia/Jakarta", now),
      Some(at("2026-12-09T02:00:00Z"))
    );
  }

  #[test]
  fn day_of_month_or_day_of_week_when_both_are_set() {
    let cron = Cron::parse("0 0 13 * 5").unwrap();
    // Wednesday 9th: next is Friday 11th (weekday), not the 13th.
    assert_eq!(
      cron.next_after(&Utc, at("2026-12-09T00:00:00Z")),
      Some(at("2026-12-11T00:00:00Z"))
    );
  }

  #[test]
  fn a_skipped_local_time_does_not_fire_that_day() {
    // Europe/Berlin skips 02:00-03:00 on 2027-03-28.
    let next = next_fire("30 2 * * *", "Europe/Berlin", at("2027-03-27T02:00:00Z")).unwrap();
    assert_eq!(next, at("2027-03-29T00:30:00Z"));
  }

  #[test]
  fn broken_schedules_are_refused() {
    for cron in [
      "",
      "* * * *",
      "60 * * * *",
      "* 24 * * *",
      "* * 0 * *",
      "* * * 13 *",
      "*/0 * * * *",
      "5-1 * * * *",
      "a * * * *",
      "0 0 31 2 *",
    ] {
      assert!(!is_valid(cron, "UTC"), "{cron}");
    }
    assert!(!is_valid("0 9 * * *", "Mars/Olympus"));
    assert!(is_valid("0 9 * * 1-5", "Asia/Jakarta"));
  }
}
