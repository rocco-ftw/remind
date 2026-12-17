use std::collections::HashSet;

use anyhow::{anyhow, bail, Result};
use chrono::{DateTime, Datelike, Duration, Local, NaiveTime, TimeZone};
use serde::{Deserialize, Serialize};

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
    #[serde(default = "default_sound")]
    pub sound: String,
    #[serde(default = "default_snooze")]
    pub snooze_secs: i64,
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
            if let Some(c) = Local.from_local_datetime(&d.and_time(time)).single() {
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
    } else {
        bail!("unknown sound '{s}' (use {})", SOUNDS.join(", "))
    }
}

impl Reminder {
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
        if !self.repeat_days.is_empty() {
            match next_on_days(&self.repeat_days, now, self.due.time(), now) {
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
                let next = Duration::try_seconds(s.saturating_mul(steps))
                    .and_then(|d| self.due.checked_add_signed(d));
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
    pub fn migrate(&mut self) {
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
        if let Some(s) = n.repeat_secs {
            if s <= 0 {
                bail!("repeat interval must be positive");
            }
        }
        if n.repeat_days.iter().any(|d| *d > 6) {
            bail!("repeat day out of range");
        }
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
            description: n.description.trim().to_string(),
            repeat_days: n.repeat_days,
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
                tags,
                sound: default_sound(),
                snooze_secs: default_snooze(),
            },
            now,
        )
    }
}

pub fn validate_message(m: &str) -> Result<String> {
    let t = m.trim();
    if t.is_empty() {
        bail!("message must not be empty");
    }
    Ok(t.to_string())
}

/// Splits on commas, trims, strips leading '#', lowercases, dedupes.
pub fn normalize_tags(raw: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for item in raw {
        for t in item.split(',') {
            let t = t.trim().trim_start_matches('#').to_lowercase();
            if !t.is_empty() && !out.contains(&t) {
                out.push(t);
            }
        }
    }
    out
}
