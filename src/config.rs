use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use chrono::{Duration, NaiveTime};
use serde::{Deserialize, Serialize};

use crate::timeparse::{parse_duration, parse_time_of_day};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub poll_secs: u64,
    pub default_snooze: String,
    pub default_time: String,
    /// 0 = notification stays until dismissed.
    pub notification_timeout_secs: u32,
    pub log_level: String,
    /// system | light | dark
    pub theme: String,
    pub ui_scale: f32,
    /// Quiet hours start/end ("HH:MM"). Equal values = off. The window may
    /// wrap past midnight (e.g. 23:00 -> 07:00). While quiet, due reminders
    /// hold and fire when the window ends.
    pub quiet_start: String,
    pub quiet_end: String,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            poll_secs: 15,
            default_snooze: "10m".into(),
            default_time: "09:00".into(),
            notification_timeout_secs: 0,
            log_level: "warn".into(),
            theme: "system".into(),
            ui_scale: 1.0,
            quiet_start: "23:00".into(),
            quiet_end: "23:00".into(),
        }
    }
}

impl Config {
    pub fn resolve_path(arg: Option<PathBuf>) -> Result<PathBuf> {
        match arg {
            Some(p) => Ok(p),
            None => {
                let d = crate::util::project_dirs()
                    .ok_or_else(|| anyhow!("cannot determine a config directory"))?;
                Ok(d.config_dir().join("config.toml"))
            }
        }
    }

    /// Missing file means defaults.
    ///
    /// Load is salvaging (per-field, via `sanitize`): one bad key does
    /// not reject the whole file. `validate()` stays strict and is
    /// enforced on the save path, so a salvaged config is only ever
    /// written back once it is fully valid (or rejected there).
    pub fn load(path: &Path) -> Result<Config> {
        if !path.exists() {
            return Ok(Config::default());
        }
        let text = match fs::read_to_string(path) {
            Ok(t) => t,
            // Invalid UTF-8: salvage to defaults with a warning, matching
            // the per-field salvage below, instead of failing every load.
            Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {
                log::warn!(
                    "config {} is not valid UTF-8; using defaults",
                    path.display()
                );
                return Ok(Config::default());
            }
            Err(e) => {
                return Err(e).with_context(|| format!("cannot read config {}", path.display()));
            }
        };
        let mut cfg: Config = match toml::from_str(&text) {
            Ok(c) => c,
            Err(e) => {
                // Whole-struct parse failed (e.g. one field has the
                // wrong type). Salvage field-by-field from the TOML
                // value. Unparsable TOML syntax (duplicate key, unclosed
                // quote) also salvages to defaults with a loud warning,
                // keeping the file intact: the caller must not silently
                // reset every setting, and the next save path is gated by
                // validate(), so bad values never write back over a
                // hand-edited file without the user opening Settings.
                let val: toml::Value = match text.parse() {
                    Ok(v) => v,
                    Err(_) => {
                        log::warn!(
                            "config {} is not valid TOML ({e}); using defaults, file left untouched",
                            path.display()
                        );
                        return Ok(Config::default());
                    }
                };
                let mut c = Config::default();
                if let Some(t) = val.as_table() {
                    if let Some(v) = t.get("poll_secs") {
                        match v.as_integer() {
                            Some(i) if i >= 0 => c.poll_secs = i as u64,
                            _ => log::warn!(
                                "config key 'poll_secs' has wrong type/value; using {}",
                                c.poll_secs
                            ),
                        }
                    }
                    if let Some(v) = t.get("default_snooze") {
                        match v.as_str() {
                            Some(s) => c.default_snooze = s.to_string(),
                            None => log::warn!(
                                "config key 'default_snooze' has wrong type; using '{}'",
                                c.default_snooze
                            ),
                        }
                    }
                    if let Some(v) = t.get("default_time") {
                        match v.as_str() {
                            Some(s) => c.default_time = s.to_string(),
                            None => log::warn!(
                                "config key 'default_time' has wrong type; using '{}'",
                                c.default_time
                            ),
                        }
                    }
                    if let Some(v) = t.get("notification_timeout_secs") {
                        match v.as_integer() {
                            // Range-check before the cast: 4294967297 must
                            // not wrap to a 1-second timeout via `as u32`.
                            Some(i) if (0..=u32::MAX as i64).contains(&i) => {
                                c.notification_timeout_secs = i as u32
                            }
                            _ => log::warn!(
                                "config key 'notification_timeout_secs' has wrong type/value; using {}",
                                c.notification_timeout_secs
                            ),
                        }
                    }
                    if let Some(v) = t.get("log_level") {
                        match v.as_str() {
                            Some(s) => c.log_level = s.to_string(),
                            None => log::warn!(
                                "config key 'log_level' has wrong type; using '{}'",
                                c.log_level
                            ),
                        }
                    }
                    if let Some(v) = t.get("theme") {
                        match v.as_str() {
                            Some(s) => c.theme = s.to_string(),
                            None => {
                                log::warn!("config key 'theme' has wrong type; using '{}'", c.theme)
                            }
                        }
                    }
                    if let Some(v) = t.get("ui_scale") {
                        match v.as_float().or_else(|| v.as_integer().map(|i| i as f64)) {
                            Some(f) => c.ui_scale = f as f32,
                            None => log::warn!(
                                "config key 'ui_scale' has wrong type; using {}",
                                c.ui_scale
                            ),
                        }
                    }
                    if let Some(v) = t.get("quiet_start") {
                        match v.as_str() {
                            Some(s) => c.quiet_start = s.to_string(),
                            None => log::warn!(
                                "config key 'quiet_start' has wrong type; using '{}'",
                                c.quiet_start
                            ),
                        }
                    }
                    if let Some(v) = t.get("quiet_end") {
                        match v.as_str() {
                            Some(s) => c.quiet_end = s.to_string(),
                            None => log::warn!(
                                "config key 'quiet_end' has wrong type; using '{}'",
                                c.quiet_end
                            ),
                        }
                    }
                }
                c
            }
        };
        cfg.sanitize();
        Ok(cfg)
    }

    /// Per-field salvage for load: normalize case-insensitive enum-like
    /// fields to their canonical lowercase form when they match an
    /// allowed value, otherwise reset each invalid field to its
    /// default (warning once per salvaged field).
    pub fn sanitize(&mut self) {
        if self.poll_secs == 0 || self.poll_secs > 86_400 {
            log::warn!(
                "config key 'poll_secs' invalid ({}); using 15",
                self.poll_secs
            );
            self.poll_secs = 15;
        }
        match parse_duration(&self.default_snooze) {
            Ok(d) if d.num_seconds() <= 604_800 => {}
            _ => {
                log::warn!(
                    "config key 'default_snooze' invalid ('{}'); using \"10m\"",
                    self.default_snooze
                );
                self.default_snooze = "10m".into();
            }
        }
        if parse_time_of_day(&self.default_time).is_err() {
            log::warn!(
                "config key 'default_time' invalid ('{}'); using \"09:00\"",
                self.default_time
            );
            self.default_time = "09:00".into();
        }
        if self.notification_timeout_secs > 3600 {
            log::warn!(
                "config key 'notification_timeout_secs' invalid ({}); using 0",
                self.notification_timeout_secs
            );
            self.notification_timeout_secs = 0;
        }
        let ll = self.log_level.trim().to_lowercase();
        if ["off", "error", "warn", "info", "debug", "trace"].contains(&ll.as_str()) {
            self.log_level = ll;
        } else {
            log::warn!(
                "config key 'log_level' unknown ('{}'); using \"warn\"",
                self.log_level
            );
            self.log_level = "warn".into();
        }
        let th = self.theme.trim().to_lowercase();
        if ["system", "light", "dark"].contains(&th.as_str()) {
            self.theme = th;
        } else {
            log::warn!(
                "config key 'theme' unknown ('{}'); using \"system\"",
                self.theme
            );
            self.theme = "system".into();
        }
        if !self.ui_scale.is_finite() || !(0.8..=2.0).contains(&self.ui_scale) {
            log::warn!(
                "config key 'ui_scale' invalid ({}); using 1.0",
                self.ui_scale
            );
            self.ui_scale = 1.0;
        }
        if parse_time_of_day(&self.quiet_start).is_err() {
            log::warn!(
                "config key 'quiet_start' invalid ('{}'); using \"23:00\"",
                self.quiet_start
            );
            self.quiet_start = "23:00".into();
        }
        if parse_time_of_day(&self.quiet_end).is_err() {
            log::warn!(
                "config key 'quiet_end' invalid ('{}'); using \"23:00\"",
                self.quiet_end
            );
            self.quiet_end = "23:00".into();
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        self.validate()?;
        if let Some(p) = path.parent() {
            fs::create_dir_all(p).with_context(|| format!("cannot create {}", p.display()))?;
        }
        let text = toml::to_string_pretty(self).context("cannot serialize config")?;
        // Atomic write (mirrors store save): temp file in the same
        // directory, sync, then rename over the target.
        let tmp = path.with_extension("tmp");
        let result = (|| {
            let mut f =
                File::create(&tmp).with_context(|| format!("cannot create {}", tmp.display()))?;
            f.write_all(text.as_bytes())
                .with_context(|| format!("cannot write {}", tmp.display()))?;
            f.sync_all().context("cannot flush config file")?;
            drop(f);
            fs::rename(&tmp, path).with_context(|| format!("cannot replace {}", path.display()))
        })();
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        result
    }

    pub fn validate(&self) -> Result<()> {
        if self.poll_secs == 0 || self.poll_secs > 86_400 {
            bail!(
                "config key 'poll_secs' must be 1..=86400, got {}",
                self.poll_secs
            );
        }
        let snooze = parse_duration(&self.default_snooze)
            .map_err(|e| anyhow!("config key 'default_snooze': {e}"))?;
        if snooze.num_seconds() > 604_800 {
            bail!("config key 'default_snooze' must be at most 7 days");
        }
        parse_time_of_day(&self.default_time)
            .map_err(|e| anyhow!("config key 'default_time': {e}"))?;
        if self.notification_timeout_secs > 3600 {
            bail!("config key 'notification_timeout_secs' must be 0..=3600");
        }
        if !["off", "error", "warn", "info", "debug", "trace"].contains(&self.log_level.as_str()) {
            bail!(
                "config key 'log_level' must be off|error|warn|info|debug|trace, got '{}'",
                self.log_level
            );
        }
        if !["system", "light", "dark"].contains(&self.theme.as_str()) {
            bail!(
                "config key 'theme' must be system|light|dark, got '{}'",
                self.theme
            );
        }
        if !self.ui_scale.is_finite() || !(0.8..=2.0).contains(&self.ui_scale) {
            bail!("config key 'ui_scale' must be between 0.8 and 2.0");
        }
        parse_time_of_day(&self.quiet_start)
            .map_err(|e| anyhow!("config key 'quiet_start': {e}"))?;
        parse_time_of_day(&self.quiet_end).map_err(|e| anyhow!("config key 'quiet_end': {e}"))?;
        Ok(())
    }

    pub fn default_time_of_day(&self) -> Result<NaiveTime> {
        parse_time_of_day(&self.default_time)
    }

    /// Quiet window as (start, end) times. Equal = off.
    pub fn quiet_window(&self) -> Option<(NaiveTime, NaiveTime)> {
        let start = parse_time_of_day(&self.quiet_start).ok()?;
        let end = parse_time_of_day(&self.quiet_end).ok()?;
        if start == end {
            None
        } else {
            Some((start, end))
        }
    }

    /// True when local time `t` falls in the quiet window (wraps midnight).
    pub fn in_quiet_hours(&self, t: NaiveTime) -> bool {
        match self.quiet_window() {
            None => false,
            Some((s, e)) if s < e => t >= s && t < e,
            Some((s, e)) => t >= s || t < e,
        }
    }

    pub fn snooze_duration(&self) -> Duration {
        parse_duration(&self.default_snooze).unwrap_or_else(|_| Duration::minutes(10))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(h: u32, m: u32) -> NaiveTime {
        NaiveTime::from_hms_opt(h, m, 0).unwrap()
    }

    #[test]
    fn quiet_hours_wrap_and_off() {
        let mut c = Config::default();
        // Equal start/end = off.
        assert!(!c.in_quiet_hours(t(23, 0)));
        // Same-day window.
        c.quiet_start = "09:00".into();
        c.quiet_end = "17:00".into();
        assert!(c.in_quiet_hours(t(9, 0)));
        assert!(c.in_quiet_hours(t(16, 59)));
        assert!(!c.in_quiet_hours(t(17, 0)));
        assert!(!c.in_quiet_hours(t(8, 59)));
        // Wrapping past midnight.
        c.quiet_start = "23:00".into();
        c.quiet_end = "07:00".into();
        assert!(c.in_quiet_hours(t(23, 30)));
        assert!(c.in_quiet_hours(t(0, 30)));
        assert!(c.in_quiet_hours(t(6, 59)));
        assert!(!c.in_quiet_hours(t(7, 0)));
        assert!(!c.in_quiet_hours(t(12, 0)));
    }
}
