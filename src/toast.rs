//! Borderless, always-on-top reminder popups.
//!
//! The window itself is a winit window, but its pixels are handed to Windows
//! through `UpdateLayeredWindow`: a 32-bit top-down DIB with premultiplied
//! BGRA and `AC_SRC_ALPHA`. softbuffer cannot do per-pixel transparency, and
//! the popup has to float over the desktop with a soft shadow.

use std::ffi::c_void;
use std::ptr;

use tiny_skia::Pixmap;
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::Window;

use crate::util::{Point, SetWindowLongPtrW};

pub const TOAST_W: f32 = 380.0;
pub const TOAST_H: f32 = 172.0;
pub const TOAST_SLOTS: usize = 4;

const GWL_EXSTYLE: i32 = -20;
const WS_EX_LAYERED: isize = 0x0008_0000;
const WS_EX_TOOLWINDOW: isize = 0x0000_0080;
const WS_EX_APPWINDOW: isize = 0x0004_0000;
const SPI_GETWORKAREA: u32 = 0x0030;
const ULW_ALPHA: u32 = 0x0000_0002;
const AC_SRC_OVER: u8 = 0x00;
const AC_SRC_ALPHA: u8 = 0x01;

#[repr(C)]
#[derive(Default)]
struct Size {
    cx: i32,
    cy: i32,
}

#[repr(C)]
#[derive(Default)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
struct BlendFunction {
    blend_op: u8,
    blend_flags: u8,
    source_constant_alpha: u8,
    alpha_format: u8,
}

#[repr(C)]
struct BitmapInfoHeader {
    bi_size: u32,
    bi_width: i32,
    bi_height: i32,
    bi_planes: u16,
    bi_bit_count: u16,
    bi_compression: u32,
    bi_size_image: u32,
    bi_x_pels_per_meter: i32,
    bi_y_pels_per_meter: i32,
    bi_clr_used: u32,
    bi_clr_important: u32,
}

#[repr(C)]
struct BitmapInfo {
    header: BitmapInfoHeader,
    colors: [u32; 1],
}

#[link(name = "user32")]
extern "system" {
    fn GetDC(hwnd: *mut c_void) -> *mut c_void;
    fn ReleaseDC(hwnd: *mut c_void, hdc: *mut c_void) -> i32;
    fn GetWindowLongPtrW(hwnd: *mut c_void, index: i32) -> isize;
    fn ShowWindow(hwnd: *mut c_void, cmd: i32) -> i32;
    fn UpdateLayeredWindow(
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
    fn SystemParametersInfoW(action: u32, param: u32, data: *mut c_void, win_ini: u32) -> i32;
}

#[link(name = "gdi32")]
extern "system" {
    fn CreateCompatibleDC(hdc: *mut c_void) -> *mut c_void;
    fn DeleteDC(hdc: *mut c_void) -> i32;
    fn CreateDIBSection(
        hdc: *mut c_void,
        info: *const BitmapInfo,
        usage: u32,
        bits: *mut *mut c_void,
        section: *mut c_void,
        offset: u32,
    ) -> *mut c_void;
    fn SelectObject(hdc: *mut c_void, object: *mut c_void) -> *mut c_void;
    fn DeleteObject(object: *mut c_void) -> i32;
}

/// Primary monitor work area in physical pixels: `(left, top, right, bottom)`.
pub fn work_area() -> (i32, i32, i32, i32) {
    let mut r = Rect::default();
    let ok =
        unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut r as *mut Rect as *mut c_void, 0) };
    if ok == 0 {
        return (0, 0, 1920, 1080);
    }
    (r.left, r.top, r.right, r.bottom)
}

/// Keeps the popup out of the taskbar, Alt+Tab and Task View. winit creates
/// normal windows with `WS_EX_APPWINDOW`, which overrides `WS_EX_TOOLWINDOW`
/// and makes the toast show up as an app window, so it has to be cleared.
fn keep_out_of_switcher(hwnd: *mut c_void) {
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let wanted = (style | WS_EX_LAYERED | WS_EX_TOOLWINDOW) & !WS_EX_APPWINDOW;
        if wanted != style {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, wanted);
        }
    }
}

/// Shows a layered window without activating it. winit's own `set_visible`
/// re-applies the whole window style, which clears `WS_EX_LAYERED`; going
/// straight to user32 keeps the layered surface intact.
pub fn show_no_activate(window: &Window) {
    let Ok(handle) = window.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(win32) = handle.as_raw() else {
        return;
    };
    // ShowWindow returns the *previous* visibility state, not success, so the
    // result is intentionally ignored.
    unsafe {
        ShowWindow(win32.hwnd.get() as *mut c_void, 4);
    }
}

/// Owns the GDI surface backing one layered window.
pub struct Layer {
    hwnd: *mut c_void,
    mem_dc: *mut c_void,
    dib: *mut c_void,
    old_bitmap: *mut c_void,
    bits: *mut u8,
    w: u32,
    h: u32,
}

impl Layer {
    /// Marks the window layered and allocates the first DIB.
    pub fn attach(window: &Window) -> Option<Layer> {
        let handle = window.window_handle().ok()?;
        let RawWindowHandle::Win32(win32) = handle.as_raw() else {
            return None;
        };
        let hwnd = win32.hwnd.get() as *mut c_void;
        keep_out_of_switcher(hwnd);
        let size = window.inner_size();
        let mut layer = Layer {
            hwnd,
            mem_dc: ptr::null_mut(),
            dib: ptr::null_mut(),
            old_bitmap: ptr::null_mut(),
            bits: ptr::null_mut(),
            w: 0,
            h: 0,
        };
        if !layer.resize(size.width.max(1), size.height.max(1)) {
            return None;
        }
        Some(layer)
    }

    /// Releases the DIB section and memory DC, if any.
    unsafe fn teardown(&mut self) {
        unsafe {
            if !self.dib.is_null() {
                if !self.old_bitmap.is_null() {
                    SelectObject(self.mem_dc, self.old_bitmap);
                }
                DeleteObject(self.dib);
                self.dib = ptr::null_mut();
                self.old_bitmap = ptr::null_mut();
                self.bits = ptr::null_mut();
            }
            if !self.mem_dc.is_null() {
                DeleteDC(self.mem_dc);
                self.mem_dc = ptr::null_mut();
            }
            // No surface is live any more; don't leave stale dimensions that
            // a later `present_at` could match against a null `bits`.
            self.w = 0;
            self.h = 0;
        }
    }

    fn resize(&mut self, w: u32, h: u32) -> bool {
        if self.w == w && self.h == h && !self.bits.is_null() {
            return true;
        }
        unsafe {
            self.teardown();

            let screen = GetDC(ptr::null_mut());
            if screen.is_null() {
                return false;
            }
            self.mem_dc = CreateCompatibleDC(screen);
            let info = BitmapInfo {
                header: BitmapInfoHeader {
                    bi_size: std::mem::size_of::<BitmapInfoHeader>() as u32,
                    bi_width: w as i32,
                    // Negative height: top-down rows, matching tiny-skia.
                    bi_height: -(h as i32),
                    bi_planes: 1,
                    bi_bit_count: 32,
                    bi_compression: 0,
                    bi_size_image: 0,
                    bi_x_pels_per_meter: 0,
                    bi_y_pels_per_meter: 0,
                    bi_clr_used: 0,
                    bi_clr_important: 0,
                },
                colors: [0],
            };
            let mut bits: *mut c_void = ptr::null_mut();
            let dib = CreateDIBSection(screen, &info, 0, &mut bits, ptr::null_mut(), 0);
            ReleaseDC(ptr::null_mut(), screen);
            if self.mem_dc.is_null() || dib.is_null() || bits.is_null() {
                // `dib` was created but never selected into `mem_dc` (that
                // happens only on the success path below); delete it here or
                // the partial failure leaks it.
                if !dib.is_null() {
                    DeleteObject(dib);
                }
                if !self.mem_dc.is_null() {
                    DeleteDC(self.mem_dc);
                    self.mem_dc = ptr::null_mut();
                }
                return false;
            }
            self.old_bitmap = SelectObject(self.mem_dc, dib);
            self.dib = dib;
            self.bits = bits as *mut u8;
            self.w = w;
            self.h = h;
            true
        }
    }

    /// Uploads a premultiplied RGBA pixmap at `(x, y)` in screen pixels.
    /// `UpdateLayeredWindow` also repositions the window, which lets the
    /// slide-in/out animation move the whole card without touching winit's
    /// window state. Returns false on a Win32 failure.
    pub fn present_at(&mut self, pixmap: &Pixmap, x: i32, y: i32) -> bool {
        if (pixmap.width() != self.w || pixmap.height() != self.h)
            && !self.resize(pixmap.width(), pixmap.height())
        {
            return false;
        }
        // Dimensions may match a stale surface whose `bits` were torn down;
        // never write through a null pointer.
        if self.bits.is_null() && !self.resize(pixmap.width(), pixmap.height()) {
            return false;
        }
        if self.bits.is_null() {
            return false;
        }
        let count = self.w as usize * self.h as usize;
        let src = pixmap.data();
        if src.len() < count * 4 {
            return false;
        }
        // Defensive: any winit flag application resets the extended style.
        keep_out_of_switcher(self.hwnd);
        // tiny-skia: premultiplied RGBA. DIB: premultiplied BGRA.
        unsafe {
            let dst = std::slice::from_raw_parts_mut(self.bits, count * 4);
            for i in 0..count {
                let s = i * 4;
                dst[s] = src[s + 2];
                dst[s + 1] = src[s + 1];
                dst[s + 2] = src[s];
                dst[s + 3] = src[s + 3];
            }

            let screen = GetDC(ptr::null_mut());
            if screen.is_null() {
                return false;
            }
            let dst_pos = Point { x, y };
            let size = Size {
                cx: self.w as i32,
                cy: self.h as i32,
            };
            let src_pos = Point { x: 0, y: 0 };
            let blend = BlendFunction {
                blend_op: AC_SRC_OVER,
                blend_flags: 0,
                source_constant_alpha: 255,
                alpha_format: AC_SRC_ALPHA,
            };
            let ok = UpdateLayeredWindow(
                self.hwnd,
                screen,
                &dst_pos,
                &size,
                self.mem_dc,
                &src_pos,
                0,
                &blend,
                ULW_ALPHA,
            ) != 0;
            ReleaseDC(ptr::null_mut(), screen);
            ok
        }
    }
}

impl Drop for Layer {
    fn drop(&mut self) {
        unsafe {
            self.teardown();
        }
    }
}
