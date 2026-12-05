use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result};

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