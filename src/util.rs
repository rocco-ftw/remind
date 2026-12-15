use std::ffi::c_void;
use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result};

#[link(name = "user32")]
extern "system" {
    /// # Safety
    /// `hwnd` must be a valid window handle owned by the calling thread.
    pub fn SetWindowLongPtrW(hwnd: *mut c_void, index: i32, value: isize) -> isize;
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
