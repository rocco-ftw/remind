use std::collections::HashSet;

use anyhow::{anyhow, bail, Result};
use chrono::{DateTime, Datelike, Duration, Local, LocalResult, NaiveDate, NaiveTime, TimeZone};
use serde::{Deserialize, Serialize};

use crate::timeparse::MAX_SECS;

pub const DB_VERSION: u32 = 1;
pub const SOUNDS: [&str; 5] = ["chimes", "bell", "pulse", "digital", "silent"];

fn default_sound() -> String {
    "chimes".into()
}
fn default_snooze() -> i64 {
    600
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Reminder {
    pub id: u64,
    pub message: String,
    pub due: DateTime<Local>,
    #[serde(default)]
    pub repeat_secs: Option<i64>,
    #[serde(default)]
    pub fired: bool,
    #[serde(default)]
    pub created: Option<DateTime<Local>>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub snoozed_count: u32,
    #[serde(default)]
    pub description: String,
    /// 0 = Sunday .. 6 = Saturday. Non-empty means "repeat on these days".
    #[serde(default)]
    pub repeat_days: Vec<u8>,
    /// Day of month (1..=31) for a monthly repeat. `Some` is mutually
    /// exclusive with `repeat_days` and `repeat_secs`.
    #[serde(default)]
    pub repeat_month_day: Option<u8>,
    #[serde(default = "default_sound")]
    pub sound: String,
    #[serde(default = "default_snooze")]
    pub snooze_secs: i64,
}

/// Resolves a local date+time, shifting forward out of a spring-forward
/// DST gap (02:30 on the gap day becomes 03:30) instead of skipping the
/// slot. Ambiguous (fall-back overlap) times use the first occurrence.
fn resolve_local(date: NaiveDate, time: NaiveTime) -> Option<DateTime<Local>> {
    let naive = date.and_time(time);
    match Local.from_local_datetime(&naive) {
        LocalResult::Single(c) | LocalResult::Ambiguous(c, _) => Some(c),
        LocalResult::None => {
            // Gap: step the naive datetime forward in 30-minute increments
            // (max 3h) until it resolves, so the slot still fires that day.
            let mut naive = date.and_time(time);
            for _ in 0..6 {
                naive = naive.checked_add_signed(Duration::minutes(30))?;
                let d = naive.date();
                let t = naive.time();
                match Local.from_local_datetime(&d.and_time(t)) {
                    LocalResult::Single(c) | LocalResult::Ambiguous(c, _) => return Some(c),
                    LocalResult::None => {}
                }
            }
            None
        }
    }
}

/// First occurrence strictly after `after` on day-of-month `dom` (1..=31) at
/// `time`, searching from the date of `start`. Months that lack `dom` (for
/// example day 31 in February) are skipped — the dialog only offers the
/// first date's day, and a date the user picked always exists in its month.
pub fn next_on_month_day(
    dom: u8,
    start: DateTime<Local>,
    time: NaiveTime,
    after: DateTime<Local>,
) -> Option<DateTime<Local>> {
    let first = start.date_naive();
    let mut year = first.year();
    let mut month = first.month();
    for _ in 0..14 {
        if let Some(date) = NaiveDate::from_ymd_opt(year, month, dom as u32) {
            if let Some(c) = resolve_local(date, time) {
                if c > after {
                    return Some(c);
                }
            }
        }
        (year, month) = (year + (month == 12) as i32, month % 12 + 1);
    }
    None
}

/// First occurrence strictly after `after`, on one of `days`, at `time`,
/// searching from the date of `start`.
pub fn next_on_days(
    days: &[u8],
    start: DateTime<Local>,
    time: NaiveTime,
    after: DateTime<Local>,
) -> Option<DateTime<Local>> {
    let first = start.date_naive();
    for i in 0..15 {
        let d = first + Duration::days(i);
        let wd = d.weekday().num_days_from_sunday() as u8;
        if days.contains(&wd) {
            // Gap times shift forward out of the DST gap (see resolve_local)
            // instead of skipping the whole week.
            if let Some(c) = resolve_local(d, time) {
                if c > after {
                    return Some(c);
                }
            }
        }
    }
    None
}

pub fn validate_sound(s: &str) -> Result<()> {
    if SOUNDS.contains(&s) {
        Ok(())
    } else if let Some(p) = s.strip_prefix("custom:") {
        if p.trim().is_empty() {
            bail!("custom sound path must not be empty");
        }
        Ok(())
    } else {
        bail!("unknown sound '{s}' (use {})", SOUNDS.join(", "))
    }
}

impl Reminder {
    /// Any repeat mode set (interval, weekdays, or monthly).
    pub fn is_repeating(&self) -> bool {
        self.repeat_secs.is_some()
            || !self.repeat_days.is_empty()
            || self.repeat_month_day.is_some()
    }

    /// Minimal reminder, used by tests and the "send test" button.
    pub fn adhoc(message: &str, description: &str, due: DateTime<Local>) -> Reminder {
        Reminder {
            id: 0,
            message: message.to_string(),
            due,
            repeat_secs: None,
            fired: false,
            created: None,
            tags: Vec::new(),
            snoozed_count: 0,
            description: description.to_string(),
            repeat_days: Vec::new(),
            repeat_month_day: None,
            sound: default_sound(),
            snooze_secs: default_snooze(),
        }
    }

    /// Postpone to `due`, counting the snooze.
    pub fn apply_snooze(&mut self, due: DateTime<Local>) {
        self.due = due;
        self.fired = false;
        self.snoozed_count = self.snoozed_count.saturating_add(1);
    }

    /// Mark as handled. One-shot reminders become fired. Repeating reminders
    /// skip to the next slot in the future (no burst of missed intervals).
    pub fn complete(&mut self, now: DateTime<Local>) {
        if let Some(dom) = self.repeat_month_day {
            let after = now.max(self.due);
            match next_on_month_day(dom, after, self.due.time(), after) {
                Some(n) => {
                    self.due = n;
                    self.fired = false;
                }
                None => self.fired = true,
            }
            return;
        }
        if !self.repeat_days.is_empty() {
            // Search strictly after the later of now/due so completing
            // early does not re-arm the current occurrence.
            let after = now.max(self.due);
            match next_on_days(&self.repeat_days, after, self.due.time(), after) {
                Some(n) => {
                    self.due = n;
                    self.fired = false;
                }
                None => self.fired = true,
            }
            return;
        }
        match self.repeat_secs {
            Some(s) if s > 0 => {
                let behind = (now - self.due).num_seconds().max(0);
                let steps = behind / s + 1;
                // Day-multiple intervals reschedule by wall-clock date so
                // 09:00 stays 09:00 across DST (like weekly/monthly);
                // raw seconds would drift by an hour after a transition.
                let next = if s % 86_400 == 0 {
                    let days = (s / 86_400).saturating_mul(steps);
                    self.due
                        .date_naive()
                        .checked_add_signed(Duration::days(days))
                        .and_then(|d| resolve_local(d, self.due.time()))
                } else {
                    Duration::try_seconds(s.saturating_mul(steps))
                        .and_then(|d| self.due.checked_add_signed(d))
                };
                match next {
                    Some(n) => {
                        self.due = n;
                        self.fired = false;
                    }
                    None => self.fired = true,
                }
            }
            _ => self.fired = true,
        }
    }
}

pub struct NewReminder {
    pub message: String,
    pub description: String,
    pub due: DateTime<Local>,
    pub repeat_secs: Option<i64>,
    pub repeat_days: Vec<u8>,
    pub repeat_month_day: Option<u8>,
    pub tags: Vec<String>,
    pub sound: String,
    pub snooze_secs: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Db {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub next_id: u64,
    #[serde(default)]
    pub reminders: Vec<Reminder>,
}

impl Default for Db {
    fn default() -> Self {
        Db {
            version: DB_VERSION,
            next_id: 0,
            reminders: Vec::new(),
        }
    }
}

impl Db {
    /// Bring older files (v0.1 had no version field) up to date.
    /// Errors on a future version instead of silently downgrading it;
    /// callers must leave such a file untouched for a newer binary.
    pub fn migrate(&mut self) -> Result<()> {
        if self.version > DB_VERSION {
            bail!(
                "data file version {} is newer than supported version {DB_VERSION}; refusing to downgrade",
                self.version
            );
        }
        if self.version < 1 {
            for r in &mut self.reminders {
                if r.created.is_none() {
                    r.created = Some(r.due);
                }
            }
        }
        self.version = DB_VERSION;
        let max = self.reminders.iter().map(|r| r.id).max().unwrap_or(0);
        if self.next_id < max {
            self.next_id = max;
        }
        self.sanitize();
        Ok(())
    }

    /// Repair fields that bypassed add_full validation (hand-edited or
    /// older files): drop empty messages, normalize repeats, and reset
    /// out-of-range snooze/sound to defaults.
    pub fn sanitize(&mut self) {
        self.reminders.retain(|r| !r.message.trim().is_empty());
        for r in &mut self.reminders {
            r.message = r.message.trim().chars().take(MAX_MESSAGE_CHARS).collect();
            r.description = validate_description(&r.description);
            r.repeat_days.retain(|d| *d <= 6);
            r.repeat_days.sort_unstable();
            r.repeat_days.dedup();
            if r.repeat_month_day.is_some_and(|d| !(1..=31).contains(&d)) {
                r.repeat_month_day = None;
            }
            // Repeat modes are exclusive; keep the first one set
            // (monthly, then weekdays, then interval — matching the
            // priority `complete()` uses, so nothing is silently dead).
            if r.repeat_month_day.is_some() && !r.repeat_days.is_empty() {
                r.repeat_days.clear();
            }
            if r.repeat_month_day.is_some() && r.repeat_secs.is_some() {
                r.repeat_secs = None;
            }
            if !r.repeat_days.is_empty() && r.repeat_secs.is_some() {
                r.repeat_secs = None;
            }
            // Normalize tags the same way the dialog does, so imported or
            // hand-edited tags like " Work ", "WORK", "#Work" dedupe to one.
            r.tags = normalize_tags(r.tags.clone());
            if let Some(s) = r.repeat_secs {
                if s <= 0 || s > MAX_SECS {
                    r.repeat_secs = None;
                }
            }
            if !(1..=604_800).contains(&r.snooze_secs) {
                r.snooze_secs = default_snooze();
            }
            if !SOUNDS.contains(&r.sound.as_str())
                && !r
                    .sound
                    .strip_prefix("custom:")
                    .is_some_and(|p| !p.trim().is_empty())
            {
                r.sound = default_sound();
            }
        }
    }

    pub fn alloc_id(&mut self) -> Result<u64> {
        self.next_id = self
            .next_id
            .checked_add(1)
            .ok_or_else(|| anyhow!("reminder id space exhausted"))?;
        Ok(self.next_id)
    }

    /// Give fresh ids to any reminder whose id is already taken.
    pub fn dedupe_ids(&mut self) -> Result<()> {
        let mut seen = HashSet::new();
        let mut dup = Vec::new();
        for (i, r) in self.reminders.iter().enumerate() {
            if !seen.insert(r.id) {
                dup.push(i);
            }
        }
        for i in dup {
            let id = self.alloc_id()?;
            self.reminders[i].id = id;
        }
        Ok(())
    }

    pub fn add_full(&mut self, n: NewReminder, now: DateTime<Local>) -> Result<u64> {
        let message = validate_message(&n.message)?;
        if n.repeat_secs.is_some() && !n.repeat_days.is_empty() {
            bail!("repeat_secs and repeat_days cannot both be set");
        }
        if n.repeat_month_day.is_some() && (!n.repeat_days.is_empty() || n.repeat_secs.is_some()) {
            bail!("monthly repeat cannot be combined with other repeats");
        }
        if n.repeat_month_day.is_some_and(|d| !(1..=31).contains(&d)) {
            bail!("repeat day of month out of range");
        }
        if let Some(s) = n.repeat_secs {
            if s <= 0 {
                bail!("repeat interval must be positive");
            }
            if s > MAX_SECS {
                bail!("repeat interval is too large");
            }
        }
        if n.repeat_days.iter().any(|d| *d > 6) {
            bail!("repeat day out of range");
        }
        let mut repeat_days = n.repeat_days;
        repeat_days.sort_unstable();
        repeat_days.dedup();
        validate_sound(&n.sound)?;
        if n.snooze_secs <= 0 || n.snooze_secs > 604_800 {
            bail!("snooze must be between 1 second and 7 days");
        }
        let id = self.alloc_id()?;
        self.reminders.push(Reminder {
            id,
            message,
            due: n.due,
            repeat_secs: n.repeat_secs,
            fired: false,
            created: Some(now),
            tags: n.tags,
            snoozed_count: 0,
            description: validate_description(&n.description),
            repeat_days,
            repeat_month_day: n.repeat_month_day,
            sound: n.sound,
            snooze_secs: n.snooze_secs,
        });
        Ok(id)
    }

    // Test helper used by unit tests in daemon.rs and store.rs.
    #[cfg(test)]
    pub fn add(
        &mut self,
        message: &str,
        due: DateTime<Local>,
        repeat_secs: Option<i64>,
        tags: Vec<String>,
        now: DateTime<Local>,
    ) -> Result<u64> {
        self.add_full(
            NewReminder {
                message: message.to_string(),
                description: String::new(),
                due,
                repeat_secs,
                repeat_days: Vec::new(),
                repeat_month_day: None,
                tags,
                sound: default_sound(),
                snooze_secs: default_snooze(),
            },
            now,
        )
    }
}

/// Hard caps so a pasted/imported mega-text cannot make a 4,000px card
/// or blow up layout/shaping work. Generous: well above any real reminder.
pub const MAX_MESSAGE_CHARS: usize = 500;
pub const MAX_DESCRIPTION_CHARS: usize = 5_000;

pub fn validate_message(m: &str) -> Result<String> {
    let t = m.trim();
    if t.is_empty() {
        bail!("message must not be empty");
    }
    if t.chars().count() > MAX_MESSAGE_CHARS {
        bail!("title is too long (max {MAX_MESSAGE_CHARS} characters)");
    }
    Ok(t.to_string())
}

/// Trims and caps a description at MAX_DESCRIPTION_CHARS.
pub fn validate_description(d: &str) -> String {
    let t = d.trim();
    if t.chars().count() <= MAX_DESCRIPTION_CHARS {
        t.to_string()
    } else {
        t.chars().take(MAX_DESCRIPTION_CHARS).collect()
    }
}

/// Splits on commas, trims, strips leading '#', trims again (so
/// `"# work"` becomes `work`), lowercases, dedupes.
pub fn normalize_tags(raw: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for item in raw {
        for t in item.split(',') {
            let t = t.trim().trim_start_matches('#').trim().to_lowercase();
            if !t.is_empty() && !out.contains(&t) {
                out.push(t);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{NaiveDate, NaiveTime};

    fn at(y: i32, m: u32, d: u32, hh: u32, mm: u32) -> DateTime<Local> {
        Local
            .from_local_datetime(
                &NaiveDate::from_ymd_opt(y, m, d)
                    .unwrap()
                    .and_hms_opt(hh, mm, 0)
                    .unwrap(),
            )
            .earliest()
            .unwrap()
    }

    #[test]
    fn monthly_skips_short_months() {
        let time = NaiveTime::from_hms_opt(9, 0, 0).unwrap();
        // Day 31: Jan 31 -> Mar 31 (Feb skipped).
        let start = at(2026, 1, 31, 9, 0);
        let next = next_on_month_day(31, start, time, start).unwrap();
        assert_eq!(next, at(2026, 3, 31, 9, 0));
        // Day 15 mid-month before the slot: same month.
        let start = at(2026, 1, 10, 8, 0);
        let next = next_on_month_day(15, start, time, start).unwrap();
        assert_eq!(next, at(2026, 1, 15, 9, 0));
    }

    #[test]
    fn monthly_early_complete_does_not_rearm() {
        let mut r = Reminder::adhoc("rent", "", at(2026, 1, 15, 9, 0));
        r.repeat_month_day = Some(15);
        // Completed at 08:00 on the due day: next is next month, not today 09:00.
        r.complete(at(2026, 1, 15, 8, 0));
        assert_eq!(r.due, at(2026, 2, 15, 9, 0));
        assert!(!r.fired);
    }
}
