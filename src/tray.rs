//! System tray icon and close-to-tray behaviour.
//!
//! `winit` has no tray API, so this module talks to the shell directly:
//! `Shell_NotifyIconW` adds the icon, and the main window's proc is subclassed
//! to receive its callback message and the close button. The window proc only
//! records intent; the event loop applies it through winit in `about_to_wait`,
//! so winit's own window state never goes stale.
//!
//! Matches the Tauri tray: tooltip "Remind", menu "Show Remind" / "Quit",
//! left click shows the window, right click opens the menu.

use std::ffi::c_void;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};

use crate::util::{
    AppendMenuW, CallWindowProcW, CreatePopupMenu, DefWindowProcW, DestroyMenu, GetCursorPos,
    LoadIconW, Point, PostMessageW, RegisterWindowMessageW, SendMessageW, SetForegroundWindow,
    SetWindowLongPtrW, TrackPopupMenu,
};

const WM_CLOSE: u32 = 0x0010;
const WM_NULL: u32 = 0x0000;
const WM_APP: u32 = 0x8000;
const WM_CONTEXTMENU: u32 = 0x007B;
const WM_LBUTTONUP: u32 = 0x0202;
const WM_RBUTTONUP: u32 = 0x0205;
const WM_GETICON: u32 = 0x007F;
const TRAY_MSG: u32 = WM_APP + 1;

const GWLP_WNDPROC: i32 = -4;
const NIM_ADD: u32 = 0x0000;
const NIM_DELETE: u32 = 0x0002;
const NIF_MESSAGE: u32 = 0x0001;
const NIF_ICON: u32 = 0x0002;
const NIF_TIP: u32 = 0x0004;

const MF_STRING: u32 = 0x0000;
const TPM_RETURNCMD: u32 = 0x0100;
const TPM_RIGHTBUTTON: u32 = 0x0002;

const ICON_SMALL2: usize = 2;
const ICON_SMALL: usize = 0;
const IDI_APPLICATION: usize = 32512;

static PREV_PROC: AtomicIsize = AtomicIsize::new(0);
static MAIN_HWND: AtomicIsize = AtomicIsize::new(0);
static SHOW_REQ: AtomicBool = AtomicBool::new(false);
static HIDE_REQ: AtomicBool = AtomicBool::new(false);
static QUIT_REQ: AtomicBool = AtomicBool::new(false);
static ENABLED: AtomicBool = AtomicBool::new(false);
static READD_REQ: AtomicBool = AtomicBool::new(false);
/// Pause requests from the tray menu: 0 = none, else minutes to pause
/// (negative sentinel -1 = resume now).
static PAUSE_REQ: AtomicIsize = AtomicIsize::new(0);
/// Registered `"TaskbarCreated"` broadcast, sent to top-level windows when
/// Explorer (and with it the tray) restarts.
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

#[repr(C)]
struct NotifyIconDataW {
    cb_size: u32,
    hwnd: isize,
    uid: u32,
    flags: u32,
    callback_message: u32,
    icon: isize,
    tip: [u16; 128],
    state: u32,
    state_mask: u32,
    info: [u16; 256],
    version: u32,
    info_title: [u16; 64],
    info_flags: u32,
    guid: [u8; 16],
    balloon_icon: isize,
}

impl Default for NotifyIconDataW {
    fn default() -> Self {
        NotifyIconDataW {
            cb_size: 0,
            hwnd: 0,
            uid: 0,
            flags: 0,
            callback_message: 0,
            icon: 0,
            tip: [0; 128],
            state: 0,
            state_mask: 0,
            info: [0; 256],
            version: 0,
            info_title: [0; 64],
            info_flags: 0,
            guid: [0; 16],
            balloon_icon: 0,
        }
    }
}

#[link(name = "shell32")]
extern "system" {
    fn Shell_NotifyIconW(msg: u32, data: *mut NotifyIconDataW) -> i32;
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn notify_data(hwnd: isize, flags: u32, callback_message: u32, icon: isize) -> NotifyIconDataW {
    NotifyIconDataW {
        cb_size: std::mem::size_of::<NotifyIconDataW>() as u32,
        hwnd,
        uid: 1,
        flags,
        callback_message,
        icon,
        ..Default::default()
    }
}

unsafe fn fetch_icon(hwnd: isize) -> isize {
    unsafe {
        let mut icon = SendMessageW(hwnd, WM_GETICON, ICON_SMALL2, 0);
        if icon == 0 {
            icon = SendMessageW(hwnd, WM_GETICON, ICON_SMALL, 0);
        }
        if icon == 0 {
            icon = LoadIconW(0, IDI_APPLICATION as *const u16);
        }
        icon
    }
}

/// (Re-)adds the tray icon for the installed window. Also used after an
/// Explorer restart (`TaskbarCreated`), which drops every tray icon.
pub fn reinstall() -> bool {
    let hwnd = MAIN_HWND.load(Ordering::SeqCst);
    if hwnd == 0 {
        return false;
    }
    let ok = unsafe {
        let icon = fetch_icon(hwnd);
        let mut data = notify_data(hwnd, NIF_MESSAGE | NIF_ICON | NIF_TIP, TRAY_MSG, icon);
        let tip = wide("Remind");
        data.tip[..tip.len()].copy_from_slice(&tip);
        Shell_NotifyIconW(NIM_ADD, &mut data) != 0
    };
    ENABLED.store(ok, Ordering::SeqCst);
    ok
}

/// Adds the tray icon. Returns `false` when the shell refuses it, in which
/// case closing the window must quit (same fallback as the Tauri build).
pub fn install(hwnd: isize) -> bool {
    // Idempotent: subclassing twice would store our own `wndproc` as the
    // previous proc and recurse. Once a window is installed, just report
    // (or recover) whether its tray icon is live.
    if MAIN_HWND.load(Ordering::SeqCst) != 0 {
        // Already subclassed: a first NIM_ADD may have failed (Explorer
        // busy at login). Retry the add instead of reporting dead forever.
        return enabled() || reinstall();
    }
    unsafe {
        let created = wide("TaskbarCreated");
        TASKBAR_CREATED.store(RegisterWindowMessageW(created.as_ptr()), Ordering::SeqCst);
        let prev = SetWindowLongPtrW(
            hwnd as *mut c_void,
            GWLP_WNDPROC,
            wndproc as *const () as isize,
        );
        if prev == 0 {
            // Subclassing failed; don't remember 0 as a callable previous
            // proc, and leave `MAIN_HWND` unset so a retry can succeed.
            return false;
        }
        PREV_PROC.store(prev, Ordering::SeqCst);
        MAIN_HWND.store(hwnd, Ordering::SeqCst);
    }
    // NIM_ADD can fail transiently at login (Explorer not ready yet).
    // Retry a few times with a short pause before giving up for good;
    // the caller also retries on TaskbarCreated and via install().
    for attempt in 0..3 {
        if reinstall() {
            return true;
        }
        if attempt < 2 {
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
    }
    false
}

/// Removes the icon before the process exits.
pub fn remove() {
    let hwnd = MAIN_HWND.load(Ordering::SeqCst);
    if hwnd == 0 || !ENABLED.swap(false, Ordering::SeqCst) {
        return;
    }
    unsafe {
        let mut data = notify_data(hwnd, 0, 0, 0);
        Shell_NotifyIconW(NIM_DELETE, &mut data);
    }
}

pub fn enabled() -> bool {
    ENABLED.load(Ordering::SeqCst)
}

pub fn take_show() -> bool {
    SHOW_REQ.swap(false, Ordering::SeqCst)
}

pub fn take_hide() -> bool {
    HIDE_REQ.swap(false, Ordering::SeqCst)
}

pub fn take_quit() -> bool {
    QUIT_REQ.swap(false, Ordering::SeqCst)
}

pub fn take_readd() -> bool {
    READD_REQ.swap(false, Ordering::SeqCst)
}

/// Takes the pending pause request: `Some(minutes)` to pause that long,
/// `Some(-1)` to resume now, `None` when no request is pending.
pub fn take_pause() -> Option<i32> {
    match PAUSE_REQ.swap(0, Ordering::SeqCst) {
        0 => None,
        v => Some(v as i32),
    }
}

unsafe fn popup_menu(hwnd: isize) {
    let show = wide("Show Remind");
    let pause1 = wide("Pause 1 hour");
    let pause4 = wide("Pause 4 hours");
    let resume = wide("Resume reminders");
    let quit = wide("Quit");
    let menu = CreatePopupMenu();
    if menu == 0 {
        return;
    }
    AppendMenuW(menu, MF_STRING, 1, show.as_ptr());
    AppendMenuW(menu, MF_STRING, 3, pause1.as_ptr());
    AppendMenuW(menu, MF_STRING, 4, pause4.as_ptr());
    AppendMenuW(menu, MF_STRING, 5, resume.as_ptr());
    AppendMenuW(menu, MF_STRING, 2, quit.as_ptr());
    let mut p = Point::default();
    GetCursorPos(&mut p);
    // Required so the menu closes when the user clicks elsewhere.
    SetForegroundWindow(hwnd);
    let cmd = TrackPopupMenu(
        menu,
        TPM_RETURNCMD | TPM_RIGHTBUTTON,
        p.x,
        p.y,
        0,
        hwnd,
        ptr::null(),
    );
    PostMessageW(hwnd, WM_NULL, 0, 0);
    DestroyMenu(menu);
    match cmd {
        1 => SHOW_REQ.store(true, Ordering::SeqCst),
        2 => QUIT_REQ.store(true, Ordering::SeqCst),
        3 => PAUSE_REQ.store(60, Ordering::SeqCst),
        4 => PAUSE_REQ.store(240, Ordering::SeqCst),
        5 => PAUSE_REQ.store(-1, Ordering::SeqCst),
        _ => {}
    }
}

unsafe extern "system" fn wndproc(hwnd: isize, msg: u32, w: usize, l: isize) -> isize {
    if msg == WM_CLOSE && ENABLED.load(Ordering::SeqCst) {
        // Close hides to the tray instead of quitting.
        HIDE_REQ.store(true, Ordering::SeqCst);
        return 0;
    }
    if msg == TRAY_MSG {
        match l as u32 {
            WM_LBUTTONUP => SHOW_REQ.store(true, Ordering::SeqCst),
            WM_RBUTTONUP | WM_CONTEXTMENU => popup_menu(hwnd),
            _ => {}
        }
        return 0;
    }
    let created = TASKBAR_CREATED.load(Ordering::SeqCst);
    if created != 0 && msg == created {
        // Explorer restarted and dropped the tray icon; re-add it.
        READD_REQ.store(true, Ordering::SeqCst);
        return 0;
    }
    let prev = PREV_PROC.load(Ordering::SeqCst);
    if prev == 0 {
        DefWindowProcW(hwnd, msg, w, l)
    } else {
        CallWindowProcW(prev, hwnd, msg, w, l)
    }
}
