use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result};
use log::LevelFilter;

pub fn init_logging(level: &str, verbose: u8, daemon: bool) {
    let base = match level {
        "off" => 0usize,
        "error" => 1,
        "info" => 3,
        "debug" => 4,
        "trace" => 5,
        _ => 2,
    };
    let mut n = base;
    if daemon && base != 0 {
        n = n.max(3);
    }
    n = (n + verbose as usize).min(5);
    let lf = [
        LevelFilter::Off,
        LevelFilter::Error,
        LevelFilter::Warn,
        LevelFilter::Info,
        LevelFilter::Debug,
        LevelFilter::Trace,
    ][n];
    let _ = env_logger::Builder::new()
        .filter_level(lf)
        .parse_default_env()
        .format_timestamp_secs()
        .try_init();
}

/// Opens a file or folder with the OS default handler.
pub fn open_path(p: &Path) -> Result<()> {
    let prog = if cfg!(target_os = "windows") {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    Command::new(prog)
        .arg(p)
        .spawn()
        .with_context(|| format!("cannot run {prog} on {}", p.display()))?;
    Ok(())
}