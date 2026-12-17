use anyhow::{anyhow, bail, Context, Result};
use chrono::{
    DateTime, Datelike, Duration, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Weekday,
};

/// 100 years. Keeps every Duration constructor far from overflow.
pub const MAX_SECS: i64 = 3_153_600_000;

pub fn parse_duration(input: &str) -> Result<Duration> {
    let s = input.trim().to_lowercase();
    if s.is_empty() {
        bail!("empty duration");
    }
    let mut total: i64 = 0;
    let mut num = String::new();
    let mut seen = [false; 5];
    for c in s.chars() {
        if c.is_ascii_digit() {
            num.push(c);
            continue;
        }
        if c.is_whitespace() {
            continue;
        }
        let n: i64 = num
            .parse()
            .map_err(|_| anyhow!("expected a number before '{c}' in '{input}'"))?;
        num.clear();
        let (mult, unit) = match c {
            's' => (1, 0),
            'm' => (60, 1),
            'h' => (3600, 2),
            'd' => (86_400, 3),
            'w' => (604_800, 4),
            _ => bail!("unknown unit '{c}' in '{input}' (use s, m, h, d, w)"),
        };
        if seen[unit] {
            bail!("duplicate unit '{c}' in '{input}'");
        }
        seen[unit] = true;
        total = n
            .checked_mul(mult)
            .and_then(|v| total.checked_add(v))
            .ok_or_else(|| anyhow!("duration '{input}' is too large"))?;
        if total > MAX_SECS {
            bail!("duration '{input}' is too large");
        }
    }
    if !num.is_empty() {
        bail!("missing unit after '{num}' in '{input}' (use s, m, h, d, w)");
    }
    if total <= 0 {
        bail!("duration must be positive");
    }
    Ok(Duration::seconds(total))
}

pub fn parse_time_of_day(s: &str) -> Result<NaiveTime> {
    let t = s.trim();
    NaiveTime::parse_from_str(t, "%H:%M:%S")
        .or_else(|_| NaiveTime::parse_from_str(t, "%H:%M"))
        .map_err(|_| anyhow!("bad time '{s}' (use HH:MM or HH:MM:SS, 24-hour)"))
}

fn parse_weekday(s: &str) -> Option<Weekday> {
    Some(match s {
        "mon" | "monday" => Weekday::Mon,
        "tue" | "tues" | "tuesday" => Weekday::Tue,
        "wed" | "wednesday" => Weekday::Wed,
        "thu" | "thur" | "thurs" | "thursday" => Weekday::Thu,
        "fri" | "friday" => Weekday::Fri,
        "sat" | "saturday" => Weekday::Sat,
        "sun" | "sunday" => Weekday::Sun,
        _ => return None,
    })
}

/// Generic over the timezone so tests can inject a fixed `now`.
/// Accepts: 30m, "in 2h", 14:30[:SS], today/tomorrow [HH:MM[:SS]],
/// friday [HH:MM[:SS]], "next monday [HH:MM[:SS]]", YYYY-MM-DD,
/// "YYYY-MM-DD HH:MM[:SS]" and ISO "YYYY-MM-DDTHH:MM[:SS]".
pub fn parse_due_in<Tz: TimeZone>(
    input: &str,
    now: &DateTime<Tz>,
    default_time: NaiveTime,
) -> Result<DateTime<Tz>> {
    let tz = now.timezone();
    // Collapse whitespace runs so e.g. "2026-10-05   14:30" parses.
    let collapsed = input
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let after_in = collapsed.strip_prefix("in ").unwrap_or(collapsed.as_str());
    let body_storage = after_in.trim().to_string();
    let body = body_storage.as_str();
    if body.is_empty() {
        bail!("empty time");
    }
    let resolve = |n: NaiveDateTime| -> Result<DateTime<Tz>> {
        // earliest(): ambiguous (DST overlap) times use the first
        // occurrence; only a gap (None) is an error.
        tz.from_local_datetime(&n)
            .earliest()
            .ok_or_else(|| anyhow!("local time {n} does not exist (DST gap)"))
    };

    // 't' formats cover the lowercased ISO separator; the 'T' formats
    // are kept for completeness.
    for fmt in [
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%d %H:%M",
        "%Y-%m-%d t%H:%M:%S",
        "%Y-%m-%d t%H:%M",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%dT%H:%M",
    ] {
        if let Ok(n) = NaiveDateTime::parse_from_str(body, fmt) {
            return resolve(n);
        }
    }
    if let Ok(d) = NaiveDate::parse_from_str(body, "%Y-%m-%d") {
        return resolve(d.and_time(default_time));
    }

    let tokens: Vec<&str> = body.split_whitespace().collect();
    let time_at = |i: usize| -> Result<NaiveTime> {
        match tokens.get(i) {
            Some(t) => parse_time_of_day(t),
            None => Ok(default_time),
        }
    };
    let max_len = |n: usize| -> Result<()> {
        if tokens.len() > n {
            bail!("unexpected text '{}' in '{}'", tokens[n..].join(" "), input);
        }
        Ok(())
    };
    let today = now.date_naive();

    if tokens[0] == "today" || tokens[0] == "tomorrow" {
        max_len(2)?;
        let t = time_at(1)?;
        let day = if tokens[0] == "today" {
            today
        } else {
            today + Duration::days(1)
        };
        return resolve(day.and_time(t));
    }

    let (wd_tok, time_idx, force_next) = if tokens[0] == "next" {
        (tokens.get(1).copied(), 2usize, true)
    } else {
        (Some(tokens[0]), 1usize, false)
    };
    if let Some(wd) = wd_tok.and_then(parse_weekday) {
        max_len(time_idx + 1)?;
        let t = time_at(time_idx)?;
        let cur = now.weekday().num_days_from_monday() as i64;
        let tgt = wd.num_days_from_monday() as i64;
        let mut days = (tgt - cur).rem_euclid(7);
        if days == 0 && (force_next || resolve(today.and_time(t))? <= *now) {
            days = 7;
        }
        return resolve((today + Duration::days(days)).and_time(t));
    }
    if tokens[0] == "next" {
        bail!("expected a weekday after 'next'");
    }

    if tokens.len() == 1 {
        if let Ok(t) = parse_time_of_day(tokens[0]) {
            let c = resolve(today.and_time(t))?;
            if c > *now {
                return Ok(c);
            }
            return resolve((today + Duration::days(1)).and_time(t));
        }
    }

    let d = parse_duration(body).with_context(|| {
        format!(
            "could not parse '{input}' (try 30m, 2h, 14:30, tomorrow 08:15, friday 10:00, 2026-10-05 14:30)"
        )
    })?;
    Ok(now.clone() + d)
}

pub fn parse_due(
    input: &str,
    now: DateTime<Local>,
    default_time: NaiveTime,
) -> Result<DateTime<Local>> {
    parse_due_in(input, &now, default_time)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;

    // 2026-10-09 is a Friday.
    fn now() -> DateTime<FixedOffset> {
        FixedOffset::east_opt(0)
            .unwrap()
            .with_ymd_and_hms(2026, 10, 9, 12, 0, 0)
            .unwrap()
    }
    fn t9() -> NaiveTime {
        NaiveTime::from_hms_opt(9, 0, 0).unwrap()
    }
    fn fmt(d: DateTime<FixedOffset>) -> String {
        d.format("%Y-%m-%d %H:%M").to_string()
    }

    #[test]
    fn durations() {
        assert_eq!(parse_duration("1h30m").unwrap(), Duration::minutes(90));
        assert_eq!(parse_duration("1h 30m").unwrap(), Duration::minutes(90));
        assert!(parse_duration("5").is_err());
        assert!(parse_duration("0m").is_err());
        assert!(parse_duration("3x").is_err());
        assert!(parse_duration("99999999999w").is_err());
        assert!(parse_duration("1h1h").is_err());
        assert!(parse_duration("5m5m").is_err());
    }

    #[test]
    fn relative() {
        assert_eq!(
            parse_due_in("in 2h", &now(), t9()).unwrap(),
            now() + Duration::hours(2)
        );
        assert_eq!(
            parse_due_in("45m", &now(), t9()).unwrap(),
            now() + Duration::minutes(45)
        );
    }

    #[test]
    fn clock_time_rolls_to_tomorrow() {
        assert_eq!(
            fmt(parse_due_in("11:00", &now(), t9()).unwrap()),
            "2026-10-10 11:00"
        );
        assert_eq!(
            fmt(parse_due_in("14:30", &now(), t9()).unwrap()),
            "2026-10-09 14:30"
        );
    }

    #[test]
    fn day_words() {
        assert_eq!(
            fmt(parse_due_in("tomorrow", &now(), t9()).unwrap()),
            "2026-10-10 09:00"
        );
        assert_eq!(
            fmt(parse_due_in("tomorrow 08:15", &now(), t9()).unwrap()),
            "2026-10-10 08:15"
        );
        assert_eq!(
            fmt(parse_due_in("2026-12-01", &now(), t9()).unwrap()),
            "2026-12-01 09:00"
        );
    }

    #[test]
    fn weekdays() {
        assert_eq!(
            fmt(parse_due_in("friday 15:00", &now(), t9()).unwrap()),
            "2026-10-09 15:00"
        );
        assert_eq!(
            fmt(parse_due_in("friday 10:00", &now(), t9()).unwrap()),
            "2026-10-16 10:00"
        );
        assert_eq!(
            fmt(parse_due_in("next friday 15:00", &now(), t9()).unwrap()),
            "2026-10-16 15:00"
        );
        assert_eq!(
            fmt(parse_due_in("monday", &now(), t9()).unwrap()),
            "2026-10-12 09:00"
        );
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse_due_in("tomorrow 25:00", &now(), t9()).is_err());
        assert!(parse_due_in("next", &now(), t9()).is_err());
        assert!(parse_due_in("blah", &now(), t9()).is_err());
        assert!(parse_due_in("", &now(), t9()).is_err());
    }
}
