//! Five numeric cron fields. Local wall times are interpreted in the selected
//! IANA zone. A repeated minute runs once; nonexistent minutes are skipped.
use anyhow::{Result, bail, ensure};
use jiff::{Timestamp, tz::TimeZone};
use std::collections::BTreeSet;

struct Field {
    values: BTreeSet<i8>,
    wildcard: bool,
}
impl Field {
    fn parse(raw: &str, low: i8, high: i8) -> Result<Self> {
        let mut values = BTreeSet::new();
        let number = |s: &str| -> Result<i8> {
            ensure!(
                !s.is_empty() && s.bytes().all(|v| v.is_ascii_digit()),
                crate::language::Msg("server.automation.numbers")
            );
            let n = s
                .parse()
                .map_err(|e| crate::language::Msg("server.automation.number").because(e))?;
            ensure!(
                (low..=high).contains(&n),
                crate::language::Text {
                    key: "server.checks.number",
                    args: serde_json::json!({"low": low,"high": high})
                }
            );
            Ok(n)
        };
        for part in raw.split(',') {
            let (base, step) = match part.split_once('/') {
                Some((v, s)) => {
                    let step = s.parse::<usize>().map_err(|e| {
                        crate::language::Msg("server.automation.increment").because(e)
                    })?;
                    ensure!(
                        step > 0 && step <= (high - low + 1) as usize,
                        crate::language::Msg("server.automation.invalid_increment")
                    );
                    (v, step)
                }
                None => (part, 1),
            };
            let (a, b) = if base == "*" {
                (low, high)
            } else if let Some((a, b)) = base.split_once('-') {
                (number(a)?, number(b)?)
            } else {
                let x = number(base)?;
                (x, if part.contains('/') { high } else { x })
            };
            ensure!(a <= b, crate::language::Msg("server.automation.range"));
            values.extend((a..=b).step_by(step));
        }
        Ok(Self {
            values,
            wildcard: raw.starts_with('*'),
        })
    }
}

pub struct Schedule {
    zone: TimeZone,
    minute: Field,
    hour: Field,
    day: Field,
    month: Field,
    weekday: Field,
}

impl Schedule {
    pub fn parse(cron: &str, zone: &str) -> Result<Self> {
        ensure!(
            cron.len() <= 160
                && zone.len() <= 80
                && !zone.is_empty()
                && !zone.starts_with('/')
                && !zone.contains("..")
                && zone
                    .bytes()
                    .all(|v| v.is_ascii_alphanumeric() || b"/-+_".contains(&v)),
            crate::language::Msg("server.automation.zone")
        );
        let fields = cron.split_whitespace().collect::<Vec<_>>();
        ensure!(
            fields.len() == 5,
            crate::language::Msg("server.automation.cron")
        );
        let mut weekday = Field::parse(fields[4], 0, 7)?;
        if weekday.values.remove(&7) {
            weekday.values.insert(0);
        }
        Ok(Self {
            zone: TimeZone::get(zone)
                .map_err(|e| crate::language::Msg("server.automation.time_zone").because(e))?,
            minute: Field::parse(fields[0], 0, 59)?,
            hour: Field::parse(fields[1], 0, 23)?,
            day: Field::parse(fields[2], 1, 31)?,
            month: Field::parse(fields[3], 1, 12)?,
            weekday,
        })
    }

    fn matches_date(&self, date: jiff::civil::Date) -> bool {
        let dom = self.day.values.contains(&date.day());
        let dow = self
            .weekday
            .values
            .contains(&date.weekday().to_sunday_zero_offset());
        self.month.values.contains(&date.month())
            && if self.day.wildcard || self.weekday.wildcard {
                dom && dow
            } else {
                dom || dow
            }
    }

    fn instant(&self, date: jiff::civil::Date, hour: i8, minute: i8) -> Result<Option<i64>> {
        let dt = date.at(hour, minute, 0, 0);
        let ts = self.zone.to_ambiguous_timestamp(dt).earlier()?;
        Ok((ts.to_zoned(self.zone.clone()).datetime() == dt).then(|| ts.as_second()))
    }

    // Count the occurrences superseded by the latest due time. Whole days
    // without an offset change cost one operation even for a minute cron.
    // For partial days, DST gaps and folds, use the same rules as next().
    pub(crate) fn latest_due(&self, first: i64, through: i64) -> Result<(i64, u32)> {
        let mut latest = first;
        let mut missed = 0u32;
        let start = Timestamp::from_second(first)?.to_zoned(self.zone.clone());
        let end = Timestamp::from_second(through)?.to_zoned(self.zone.clone());
        let mut date = start.date();
        while date <= end.date() {
            let tomorrow = date.tomorrow()?;
            if self.matches_date(date) {
                if date != start.date()
                    && date != end.date()
                    && let Some(day) = self.instant(date, 0, 0)?
                    && self.instant(tomorrow, 0, 0)? == Some(day + 86400)
                {
                    missed = missed
                        .saturating_add((self.hour.values.len() * self.minute.values.len()) as u32);
                    latest = day
                        + i64::from(
                            *self
                                .hour
                                .values
                                .last()
                                .ok_or(crate::language::Msg("server.automation.hour"))?,
                        ) * 3600
                        + i64::from(
                            *self
                                .minute
                                .values
                                .last()
                                .ok_or(crate::language::Msg("server.automation.minute"))?,
                        ) * 60;
                } else {
                    for &hour in &self.hour.values {
                        for &minute in &self.minute.values {
                            if let Some(ts) = self.instant(date, hour, minute)?
                                && ts > first
                                && ts <= through
                            {
                                latest = latest.max(ts);
                                missed = missed.saturating_add(1);
                            }
                        }
                    }
                }
            }
            date = tomorrow;
        }
        Ok((latest, missed))
    }

    pub fn next(&self, after: i64) -> Result<Vec<i64>> {
        let start = Timestamp::from_second(after)?.to_zoned(self.zone.clone());
        let mut date = start.date();
        let mut result = Vec::new();
        // Allows three leap-day occurrences including a skipped century.
        for _ in 0..(366 * 17) {
            if self.matches_date(date) {
                for &hour in &self.hour.values {
                    for &minute in &self.minute.values {
                        if date == start.date() && (hour, minute) <= (start.hour(), start.minute())
                        {
                            continue;
                        }
                        let Some(ts) = self.instant(date, hour, minute)? else {
                            continue;
                        };
                        if ts <= after {
                            continue;
                        }
                        result.push(ts);
                        if result.len() == 3 {
                            return Ok(result);
                        }
                    }
                }
            }
            date = date.tomorrow()?;
        }
        bail!(crate::language::Msg("server.automation.dates"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn at(s: &str) -> i64 {
        s.parse::<Timestamp>().unwrap().as_second()
    }

    #[test]
    fn catch_up_counts_skipped_slots_and_only_the_first_occurrence_of_a_fold() -> Result<()> {
        let daily = Schedule::parse("0 3 * * *", "UTC")?;
        let first = at("2026-03-26T03:00:00Z");
        let today = first + 2 * 86400;
        assert_eq!(daily.latest_due(first, today - 60)?, (today - 86400, 1));
        assert_eq!(daily.latest_due(first, today + 60)?, (today, 2));
        assert_eq!(daily.latest_due(first, today + 300)?, (today, 2));
        let dense = Schedule::parse("* * * * *", "UTC")?;
        assert_eq!(dense.latest_due(first, today + 120)?, (today + 120, 2882));
        let berlin = Schedule::parse("30 2 * * *", "Europe/Berlin")?;
        let march = at("2026-03-28T01:30:00Z");
        assert_eq!(
            berlin.latest_due(march, at("2026-03-30T00:31:00Z"))?,
            (at("2026-03-30T00:30:00Z"), 1)
        );
        let autumn = at("2026-10-24T00:30:00Z");
        assert_eq!(
            berlin.latest_due(autumn, at("2026-10-25T01:32:00Z"))?,
            (at("2026-10-25T00:30:00Z"), 1)
        );
        Ok(())
    }

    #[test]
    fn weekday_form_and_advanced_cron_use_local_time() -> Result<()> {
        let zone = "Europe/Moscow";
        let from = at("2026-02-13T06:15:00Z");
        let next = Schedule::parse("15 9 * * 1-5", zone)?.next(from)?;
        assert_eq!(next[0], at("2026-02-16T06:15:00Z"));
        assert_eq!(
            next,
            Schedule::parse("15 9 * * 1,2,3,4,5", zone)?.next(from)?
        );
        assert_eq!(
            Schedule::parse("0 */6 * * *", "UTC")?.next(from)?[0],
            at("2026-02-13T12:00:00Z")
        );
        assert_eq!(
            Schedule::parse("0 1 * * 7", "UTC")?.next(from)?,
            Schedule::parse("0 1 * * 0", "UTC")?.next(from)?
        );
        for bad in [
            "* * * *",
            "60 23 * * *",
            "* * 1 0 *",
            "*/0 * * * *",
            "@hourly",
            "* * * * 6-1",
            "1 2 * * 1 echo hi",
        ] {
            assert!(Schedule::parse(bad, zone).is_err());
        }
        assert!(Schedule::parse("0 1 31 2 *", zone)?.next(from).is_err());
        assert!(Schedule::parse("0 1 * * *", "../UTC").is_err());
        Ok(())
    }

    #[test]
    fn dst_gap_skips_and_fold_does_not_duplicate_a_run() -> Result<()> {
        let schedule = Schedule::parse("30 2 * * *", "Europe/Berlin")?;
        assert_eq!(
            schedule.next(at("2026-03-28T12:00:00Z"))?[0],
            at("2026-03-30T00:30:00Z")
        );
        let fall = schedule.next(at("2026-10-24T12:00:00Z"))?;
        assert_eq!(fall[0], at("2026-10-25T00:30:00Z"));
        assert_eq!(fall[1], at("2026-10-26T01:30:00Z"));
        Ok(())
    }
}
