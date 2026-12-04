use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration as StdDuration, Instant};

use anyhow::Result;
use chrono::{DateTime, Local};

use crate::model::Reminder;
use crate::notify::Notifier;
use crate::store::Store;

pub const MAX_BODY_CHARS: usize = 500;

pub fn truncate_body(s: &str) -> String {
    if s.chars().count() <= MAX_BODY_CHARS {
        return s.to_string();
    }
    let mut out: String = s.chars().take(MAX_BODY_CHARS).collect();
    out.push('…');
    out
}

/// Fires everything due. State is saved before notifying, so a failing
/// notifier can never cause the same reminder to fire again.
pub fn tick(store: &Store, notifier: &dyn Notifier, now: DateTime<Local>) -> Result<usize> {
    let any = store.read(|db| Ok(db.reminders.iter().any(|r| !r.fired && r.due <= now)))?;
    if !any {
        return Ok(0);
    }
    let due: Vec<Reminder> = store.modify(|db| {
        let mut v = Vec::new();
        for r in db.reminders.iter_mut().filter(|r| !r.fired && r.due <= now) {
            v.push(r.clone());
            r.complete(now);
        }
        Ok(v)
    })?;
    for r in &due {
        log::info!("firing #{}: {}", r.id, r.message);
        if let Err(e) = notifier.fire(r) {
            log::error!("#{}: {e:#}", r.id);
        }
    }
    Ok(due.len())
}

pub fn run_daemon(
    store: &Store,
    notifier: &dyn Notifier,
    poll: StdDuration,
    stop: &AtomicBool,
    once: bool,
) -> Result<()> {
    log::info!("daemon started, data file {}, poll {:?}", store.path.display(), poll);
    while !stop.load(Ordering::SeqCst) {
        match tick(store, notifier, Local::now()) {
            Ok(n) => log::debug!("tick ok, {n} fired"),
            Err(e) => log::error!("tick failed: {e:#}"),
        }
        if once {
            break;
        }
        let start = Instant::now();
        while start.elapsed() < poll && !stop.load(Ordering::SeqCst) {
            thread::sleep(StdDuration::from_millis(200));
        }
    }
    log::info!("daemon stopped");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notify::MockNotifier;
    use chrono::Duration;

    #[test]
    fn fires_once_and_catches_up_repeats() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().join("r.json"));
        let now = Local::now();
        store
            .modify(|db| {
                db.add("one-shot", now - Duration::minutes(5), None, vec![], now)?;
                db.add("repeater", now - Duration::hours(5), Some(3600), vec![], now)?;
                db.add("future", now + Duration::hours(1), None, vec![], now)?;
                Ok(())
            })
            .unwrap();
        let m = MockNotifier::default();
        assert_eq!(tick(&store, &m, now).unwrap(), 2);
        assert_eq!(tick(&store, &m, now).unwrap(), 0);
        assert_eq!(m.sent.lock().unwrap().len(), 2);
        let rows = store.read(|db| Ok(db.reminders.clone())).unwrap();
        let rep = rows.iter().find(|r| r.message == "repeater").unwrap();
        assert!(!rep.fired && rep.due > now);
        assert!(rows.iter().find(|r| r.message == "one-shot").unwrap().fired);
    }

    #[test]
    fn long_body_truncates() {
        let long = "x".repeat(900);
        assert_eq!(truncate_body(&long).chars().count(), MAX_BODY_CHARS + 1);
    }
}