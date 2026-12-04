use std::collections::BTreeMap;

use chrono::{DateTime, Local, NaiveTime};

use crate::model::Reminder;
use crate::timeparse::parse_due;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Upcoming,
    Today,
    Fired,
    All,
}

impl Tab {
    pub const ALL: [Tab; 4] = [Tab::Upcoming, Tab::Today, Tab::Fired, Tab::All];
    pub fn label(self) -> &'static str {
        match self {
            Tab::Upcoming => "Upcoming",
            Tab::Today => "Today",
            Tab::Fired => "Fired",
            Tab::All => "All",
        }
    }
}

pub const UNITS: [(&str, i64); 4] =
    [("minutes", 60), ("hours", 3600), ("days", 86_400), ("weeks", 604_800)];

pub fn filter<'a>(
    items: &'a [Reminder],
    tab: Tab,
    tag: Option<&str>,
    search: &str,
    now: DateTime<Local>,
) -> Vec<&'a Reminder> {
    let q = search.trim().to_lowercase();
    let today = now.date_naive();
    let mut v: Vec<&Reminder> = items
        .iter()
        .filter(|r| match tab {
            Tab::Upcoming => !r.fired,
            Tab::Today => !r.fired && r.due.date_naive() <= today,
            Tab::Fired => r.fired,
            Tab::All => true,
        })
        .filter(|r| tag.map_or(true, |t| r.tags.iter().any(|x| x == t)))
        .filter(|r| {
            q.is_empty()
                || r.message.to_lowercase().contains(&q)
                || r.tags.iter().any(|t| t.contains(&q))
        })
        .collect();
    if tab == Tab::Fired {
        v.sort_by(|a, b| b.due.cmp(&a.due));
    } else {
        v.sort_by_key(|r| r.due);
    }
    v
}

pub fn tag_counts(items: &[Reminder]) -> BTreeMap<String, usize> {
    let mut m = BTreeMap::new();
    for r in items {
        for t in &r.tags {
            *m.entry(t.clone()).or_insert(0) += 1;
        }
    }
    m
}

pub fn next_due(items: &[Reminder]) -> Option<&Reminder> {
    items.iter().filter(|r| !r.fired).min_by_key(|r| r.due)
}

pub fn fmt_span(secs: u64) -> String {
    let (d, h, m, s) = (secs / 86_400, (secs % 86_400) / 3600, (secs % 3600) / 60, secs % 60);
    if d > 0 {
        format!("{d}d {h}h")
    } else if h > 0 {
        format!("{h}h {m:02}m")
    } else if m > 0 {
        format!("{m}m {s:02}s")
    } else {
        format!("{s}s")
    }
}

pub fn fmt_countdown(secs: i64) -> String {
    if secs >= 0 {
        format!("in {}", fmt_span(secs as u64))
    } else {
        format!("overdue {}", fmt_span(secs.unsigned_abs()))
    }
}

/// Live-preview helper for the quick-add bar and edit dialog.
pub fn preview_time(
    at: &str,
    now: DateTime<Local>,
    default_time: NaiveTime,
    allow_past: bool,
) -> Result<DateTime<Local>, String> {
    if at.trim().is_empty() {
        return Err("enter a time, e.g. 30m, 14:30, tomorrow 9:00, friday".into());
    }
    let d = parse_due(at, now, default_time).map_err(|e| format!("{e:#}"))?;
    if !allow_past && d <= now {
        return Err("that time is in the past".into());
    }
    Ok(d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    fn mk(id: u64, msg: &str, due: DateTime<Local>, fired: bool, tags: &[&str]) -> Reminder {
        let mut r = Reminder::adhoc(msg, "", due);
        r.id = id;
        r.fired = fired;
        r.tags = tags.iter().map(|s| s.to_string()).collect();
        r
    }

    #[test]
    fn filtering_and_counts() {
        let now = Local::now();
        let items = vec![
            mk(1, "Pay rent", now + Duration::days(3), false, &["money"]),
            mk(2, "Call mom", now + Duration::hours(1), false, &["family"]),
            mk(3, "Old thing", now - Duration::days(1), true, &["money"]),
        ];
        assert_eq!(filter(&items, Tab::Upcoming, None, "", now).len(), 2);
        assert_eq!(filter(&items, Tab::Fired, None, "", now).len(), 1);
        assert_eq!(filter(&items, Tab::All, Some("money"), "", now).len(), 2);
        assert_eq!(filter(&items, Tab::All, None, "MOM", now)[0].id, 2);
        assert_eq!(tag_counts(&items)["money"], 2);
        assert_eq!(next_due(&items).unwrap().id, 2);
    }

    #[test]
    fn countdown_format() {
        assert_eq!(fmt_countdown(724), "in 12m 04s");
        assert_eq!(fmt_countdown(45), "in 45s");
        assert_eq!(fmt_countdown(8_040), "in 2h 14m");
        assert_eq!(fmt_countdown(-180), "overdue 3m 00s");
    }

    #[test]
    fn preview_rejects_past_and_empty() {
        let now = Local::now();
        let t = NaiveTime::from_hms_opt(9, 0, 0).unwrap();
        assert!(preview_time("", now, t, false).is_err());
        assert!(preview_time("2001-01-01 10:00", now, t, false).is_err());
        assert!(preview_time("2001-01-01 10:00", now, t, true).is_ok());
        assert!(preview_time("30m", now, t, false).is_ok());
    }
}