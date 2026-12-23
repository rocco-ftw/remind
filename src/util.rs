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
    pub(crate) fn SetWindowLongPtrW(hwnd: *mut c_void, index: i32, value: isize) -> isize;
    pub(crate) fn GetDC(hwnd: *mut c_void) -> *mut c_void;
    pub(crate) fn ReleaseDC(hwnd: *mut c_void, hdc: *mut c_void) -> i32;
    pub(crate) fn GetWindowLongPtrW(hwnd: *mut c_void, index: i32) -> isize;
    pub(crate) fn ShowWindow(hwnd: *mut c_void, cmd: i32) -> i32;
    pub(crate) fn UpdateLayeredWindow(
        hwnd: *mut c_void,
        dst: *mut c_void,
        dst_pos: *const Point,
        size: *const Size,
        src: *mut c_void,
        src_pos: *const Point,
        color_key: u32,
        blend: *const BlendFunction,
        flags: u32,
    ) -> i32;
    pub(crate) fn SystemParametersInfoW(
        action: u32,
        param: u32,
        data: *mut c_void,
        win_ini: u32,
    ) -> i32;
    pub(crate) fn CallWindowProcW(prev: isize, hwnd: isize, msg: u32, w: usize, l: isize) -> isize;
    pub(crate) fn DefWindowProcW(hwnd: isize, msg: u32, w: usize, l: isize) -> isize;
    pub(crate) fn SendMessageW(hwnd: isize, msg: u32, w: usize, l: isize) -> isize;
    pub(crate) fn PostMessageW(hwnd: isize, msg: u32, w: usize, l: isize) -> i32;
    pub(crate) fn SetForegroundWindow(hwnd: isize) -> i32;
    pub(crate) fn CreatePopupMenu() -> isize;
    pub(crate) fn AppendMenuW(menu: isize, flags: u32, id: usize, item: *const u16) -> i32;
    pub(crate) fn TrackPopupMenu(
        menu: isize,
        flags: u32,
        x: i32,
        y: i32,
        reserved: i32,
        hwnd: isize,
        rect: *const c_void,
    ) -> i32;
    pub(crate) fn DestroyMenu(menu: isize) -> i32;
    pub(crate) fn GetCursorPos(p: *mut Point) -> i32;
    pub(crate) fn LoadIconW(instance: isize, name: *const u16) -> isize;
    pub(crate) fn RegisterWindowMessageW(name: *const u16) -> u32;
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

/// Win32 `SIZE`, as referenced by `UpdateLayeredWindow`.
#[repr(C)]
#[derive(Default)]
pub(crate) struct Size {
    pub(crate) cx: i32,
    pub(crate) cy: i32,
}

/// Win32 `BLENDFUNCTION`, as referenced by `UpdateLayeredWindow`.
#[repr(C)]
pub(crate) struct BlendFunction {
    pub(crate) blend_op: u8,
    pub(crate) blend_flags: u8,
    pub(crate) source_constant_alpha: u8,
    pub(crate) alpha_format: u8,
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
