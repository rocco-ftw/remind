use std::path::PathBuf;
use std::process::Command;

use anyhow::{bail, Context, Result};

fn run(cmd: &str, args: &[&str]) -> Result<String> {
    let out = Command::new(cmd)
        .args(args)
        .output()
        .with_context(|| format!("cannot run {cmd}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    if !out.status.success() {
        bail!(
            "{cmd} {} failed: {} {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim(),
            stdout.trim()
        );
    }
    Ok(stdout)
}

/// Path of the `remind` CLI binary. Works from `remind` or `remind-gui`.
fn daemon_exe() -> Result<PathBuf> {
    let me = std::env::current_exe().context("cannot locate current executable")?;
    let stem = me.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    if stem == "remind" {
        return Ok(me);
    }
    let sibling = me.with_file_name(format!("remind{}", std::env::consts::EXE_SUFFIX));
    if sibling.exists() {
        Ok(sibling)
    } else {
        bail!("cannot find the 'remind' binary next to {}", me.display())
    }
}

pub fn install() -> Result<String> {
    imp::install(&daemon_exe()?)
}
pub fn uninstall() -> Result<String> {
    imp::uninstall()
}
pub fn status() -> Result<String> {
    imp::status()
}

#[cfg(target_os = "linux")]
mod imp {
    use super::run;
    use anyhow::{anyhow, Context, Result};
    use std::fs;
    use std::path::{Path, PathBuf};

    fn unit_path() -> Result<PathBuf> {
        let b = directories::BaseDirs::new().ok_or_else(|| anyhow!("no home directory"))?;
        Ok(b.config_dir().join("systemd/user/remind.service"))
    }

    pub fn install(exe: &Path) -> Result<String> {
        let p = unit_path()?;
        if let Some(d) = p.parent() {
            fs::create_dir_all(d).with_context(|| format!("cannot create {}", d.display()))?;
        }
        let q = exe
            .to_string_lossy()
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('%', "%%");
        let unit = format!(
            "[Unit]\nDescription=remind reminder daemon\n\n[Service]\nExecStart=\"{q}\" daemon\nRestart=on-failure\nRestartSec=5\n\n[Install]\nWantedBy=default.target\n"
        );
        fs::write(&p, unit).with_context(|| format!("cannot write {}", p.display()))?;
        run("systemctl", &["--user", "daemon-reload"])?;
        run("systemctl", &["--user", "enable", "--now", "remind.service"])?;
        Ok(format!("installed {} and started remind.service", p.display()))
    }

    pub fn uninstall() -> Result<String> {
        let p = unit_path()?;
        if !p.exists() {
            return Ok("not installed".into());
        }
        let _ = run("systemctl", &["--user", "disable", "--now", "remind.service"]);
        fs::remove_file(&p).with_context(|| format!("cannot remove {}", p.display()))?;
        let _ = run("systemctl", &["--user", "daemon-reload"]);
        Ok(format!("removed {}", p.display()))
    }

    pub fn status() -> Result<String> {
        if !unit_path()?.exists() {
            return Ok("not installed".into());
        }
        match run("systemctl", &["--user", "is-active", "remind.service"]) {
            Ok(_) => Ok("installed, running".into()),
            Err(_) => Ok("installed, not running".into()),
        }
    }
}

#[cfg(windows)]
mod imp {
    use super::run;
    use anyhow::Result;
    use std::path::Path;

    const TASK: &str = "remind";

    pub fn install(exe: &Path) -> Result<String> {
        let tr = format!("\"{}\" daemon", exe.display());
        run("schtasks", &["/Create", "/TN", TASK, "/SC", "ONLOGON", "/TR", &tr, "/F"])?;
        let _ = run("schtasks", &["/Run", "/TN", TASK]);
        Ok(format!("created scheduled task '{TASK}' (at logon): {tr}"))
    }

    pub fn uninstall() -> Result<String> {
        match run("schtasks", &["/Delete", "/TN", TASK, "/F"]) {
            Ok(_) => Ok(format!("deleted scheduled task '{TASK}'")),
            Err(_) => Ok("not installed".into()),
        }
    }

    pub fn status() -> Result<String> {
        match run("schtasks", &["/Query", "/TN", TASK, "/FO", "LIST"]) {
            Ok(out) => {
                if out.lines().any(|l| l.trim_start().starts_with("Status:") && l.contains("Running")) {
                    Ok("installed, running".into())
                } else {
                    Ok("installed, not running".into())
                }
            }
            Err(_) => Ok("not installed".into()),
        }
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
mod imp {
    use anyhow::{bail, Result};
    use std::path::Path;

    pub fn install(_exe: &Path) -> Result<String> {
        bail!("service installation is supported on Linux and Windows only")
    }
    pub fn uninstall() -> Result<String> {
        bail!("service installation is supported on Linux and Windows only")
    }
    pub fn status() -> Result<String> {
        Ok("unsupported on this OS".into())
    }
}