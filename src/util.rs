use std::ffi::c_void;
use std::path::Path;
use std::process::Command;
use std::sync::{Mutex, MutexGuard};

use anyhow::{Context, Result};
use directories::ProjectDirs;

#[link(name = "user32")]
extern "system" {
    /// # Safety
    /// `hwnd` must be a valid window handle owned by the calling thread.
    pub fn SetWindowLongPtrW(hwnd: *mut c_void, index: i32, value: isize) -> isize;
}

/// Locks a mutex, recovering from poisoning: the guarded state here is
/// plain data, so a panicked holder can't leave it inconsistent.
pub fn lock_or_recover<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// The app's directories under the OS app-data root.
pub fn project_dirs() -> Option<ProjectDirs> {
    ProjectDirs::from("", "", "remind")
}

/// Win32 `POINT`.
#[repr(C)]
#[derive(Default)]
pub struct Point {
    pub x: i32,
    pub y: i32,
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
