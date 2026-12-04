use std::sync::{Arc, Mutex};

use anyhow::{anyhow, Result};
use notify_rust::{Notification, Timeout};

use crate::model::Reminder;

pub trait Notifier: Send + Sync {
    fn notify(&self, title: &str, body: &str) -> Result<()>;

    /// Rich entry point used by the daemon. Default: title = message, body = description.
    fn fire(&self, r: &Reminder) -> Result<()> {
        self.notify(&r.message, &crate::daemon::truncate_body(&r.description))
    }
}

pub struct SystemNotifier {
    pub timeout_secs: u32,
}

impl Notifier for SystemNotifier {
    fn notify(&self, title: &str, body: &str) -> Result<()> {
        let timeout = if self.timeout_secs == 0 {
            Timeout::Never
        } else {
            Timeout::Milliseconds(self.timeout_secs.saturating_mul(1000))
        };
        Notification::new()
            .appname("remind")
            .summary(title)
            .body(body)
            .timeout(timeout)
            .show()
            .map(|_| ())
            .map_err(|e| anyhow!("notification failed: {e}"))
    }
}

/// Prints instead of notifying. Selected with REMIND_NOTIFIER=stdout.
pub struct StdoutNotifier;

impl Notifier for StdoutNotifier {
    fn notify(&self, title: &str, body: &str) -> Result<()> {
        println!("[{title}] {body}");
        Ok(())
    }
}

#[derive(Default)]
pub struct MockNotifier {
    pub sent: Mutex<Vec<String>>,
}

impl Notifier for MockNotifier {
    fn notify(&self, _title: &str, body: &str) -> Result<()> {
        self.sent.lock().unwrap_or_else(|p| p.into_inner()).push(body.to_string());
        Ok(())
    }
}

/// Plays the reminder's sound before delegating to the real notifier.
///
/// Wrapping the platform notifier keeps every firing path audible: the GUI
/// popup, the system-notification fallback, and the CLI daemon.
pub struct SoundNotifier {
    inner: Arc<dyn Notifier>,
}

impl SoundNotifier {
    pub fn new(inner: Arc<dyn Notifier>) -> Self {
        Self { inner }
    }

    /// Convenience for handing a wrapped notifier straight to `run_daemon`.
    pub fn wrap(inner: Arc<dyn Notifier>) -> Arc<dyn Notifier> {
        Arc::new(Self::new(inner))
    }
}

impl Notifier for SoundNotifier {
    fn notify(&self, title: &str, body: &str) -> Result<()> {
        self.inner.notify(title, body)
    }

    fn fire(&self, r: &Reminder) -> Result<()> {
        log::info!("#{}: playing sound '{}'", r.id, r.sound);
        crate::sound::play(&r.sound);
        self.inner.fire(r)
    }
}

pub fn make_notifier(timeout_secs: u32) -> Arc<dyn Notifier> {
    if std::env::var("REMIND_NOTIFIER").map(|v| v == "stdout").unwrap_or(false) {
        Arc::new(StdoutNotifier)
    } else {
        Arc::new(SystemNotifier { timeout_secs })
    }
}