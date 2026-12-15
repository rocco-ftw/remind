use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use chrono::{Duration, NaiveTime};
use directories::ProjectDirs;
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
        }
    }
}

impl Config {
    pub fn resolve_path(arg: Option<PathBuf>) -> Result<PathBuf> {
        match arg {
            Some(p) => Ok(p),
            None => {
                let d = ProjectDirs::from("", "", "remind")
                    .ok_or_else(|| anyhow!("cannot determine a config directory; pass --config"))?;
                Ok(d.config_dir().join("config.toml"))
            }
        }
    }

    /// Missing file means defaults.
    pub fn load(path: &Path) -> Result<Config> {
        if !path.exists() {
            return Ok(Config::default());
        }
        let text = fs::read_to_string(path)
            .with_context(|| format!("cannot read config {}", path.display()))?;
        let cfg: Config = toml::from_str(&text)
            .with_context(|| format!("invalid config file {}", path.display()))?;
        cfg.validate()
            .with_context(|| format!("in config file {}", path.display()))?;
        Ok(cfg)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        self.validate()?;
        if let Some(p) = path.parent() {
            fs::create_dir_all(p).with_context(|| format!("cannot create {}", p.display()))?;
        }
        let text = toml::to_string_pretty(self).context("cannot serialize config")?;
        fs::write(path, text).with_context(|| format!("cannot write {}", path.display()))
    }

    pub fn validate(&self) -> Result<()> {
        if self.poll_secs == 0 || self.poll_secs > 86_400 {
            bail!(
                "config key 'poll_secs' must be 1..=86400, got {}",
                self.poll_secs
            );
        }
        parse_duration(&self.default_snooze)
            .map_err(|e| anyhow!("config key 'default_snooze': {e}"))?;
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
        Ok(())
    }

    pub fn default_time_of_day(&self) -> Result<NaiveTime> {
        parse_time_of_day(&self.default_time)
    }

    pub fn snooze_duration(&self) -> Duration {
        parse_duration(&self.default_snooze).unwrap_or_else(|_| Duration::minutes(10))
    }
}
