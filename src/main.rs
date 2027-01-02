//! Remind, native.
//!
//! A winit window painted with tiny-skia and shaped with cosmic-text. No web
//! engine, no HTML, no CSS runtime: the layout in `ui.rs` is the stylesheet.

// A GUI app should never open a console window, in release or debug.
#![windows_subsystem = "windows"]

mod config;
mod daemon;
mod gfx;
mod icons;
mod model;
mod notify;
mod sound;
mod store;
mod svg;
mod text;
mod theme;
mod timeparse;
mod toast;
mod tray;
mod ui;
mod util;

use std::num::NonZeroU32;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail};
use chrono::{DateTime, Datelike, Duration as ChronoDuration, Local, NaiveDate, NaiveTime};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key as WinitKey, ModifiersState, NamedKey};
use winit::raw_window_handle::HasWindowHandle;
use winit::window::{CursorIcon, Icon, Window, WindowId, WindowLevel};

use crate::config::Config;
use crate::model::{NewReminder, Reminder};
use crate::notify::{Notifier, SoundNotifier, SystemNotifier};
use crate::store::Store;

use crate::gfx::Canvas;

const POLL: Duration = Duration::from_secs(1);
/// Popup entrance and exit, matching the webview's `toast-in` feel.
const TOAST_IN: Duration = Duration::from_millis(240);
const TOAST_OUT: Duration = Duration::from_millis(180);
const TOAST_SLIDE_IN: f32 = 20.0;
const TOAST_SLIDE_OUT: f32 = 16.0;
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_NAME: &str = "Remind";

struct App {
    window: Option<Rc<Window>>,
    context: Option<softbuffer::Context<Rc<Window>>>,
    surface: Option<softbuffer::Surface<Rc<Window>, Rc<Window>>>,
    ui: ui::Ui,
    layout: Option<ui::Layout>,
    cursor: (f32, f32),
    mods: ModifiersState,
    last_poll: Instant,
    last_tick: Instant,
    /// Last tick attempt, successful or not; spaces retries after a failure.
    last_tick_attempt: Instant,
    tick_failed: bool,
    /// Runtime pause (tray menu): reminders hold until this instant.
    paused_until: Option<Instant>,
    /// When the last wheel notch landed / animation frame ran; paces the
    /// smooth-scroll easing in `about_to_wait`.
    last_scroll_anim: Instant,
    store: Option<Store>,
    scale: f32,
    cfg: Config,
    cfg_path: Option<PathBuf>,
    notifier: Arc<dyn Notifier>,
    default_time: NaiveTime,
    surface_size: (u32, u32),
    frames: FrameStats,
    toasts: Vec<ToastWin>,
    /// Reminder id whose sound is currently playing (0 = none / adhoc).
    /// Only that toast's close stops the sound; dismissing another toast
    /// must not silence it.
    sound_owner: u64,
    toast_queue: Arc<Mutex<Vec<Reminder>>>,
    /// Whether the busy-slots warning already fired for this busy episode.
    toast_busy_logged: bool,
    /// Next tray-reinstall retry after a failed `TaskbarCreated` re-add.
    tray_retry_at: Option<Instant>,
}

/// One live popup notification window.
struct ToastWin {
    window: Rc<Window>,
    reminder: Reminder,
    layout: ui::ToastLayout,
    /// 0 = Snooze, 1 = Dismiss.
    hover: Option<u8>,
    created: Instant,
    /// Set when the popup starts fading out; it is removed after `TOAST_OUT`.
    closing: Option<Instant>,
    /// Resting screen position, in physical pixels.
    base: (i32, i32),
    layer: toast::Layer,
    slot: usize,
}

/// Hands fired reminders to the UI thread, which opens the layered popups.
struct PopupNotifier {
    queue: Arc<Mutex<Vec<Reminder>>>,
    fallback: SystemNotifier,
}

impl Notifier for PopupNotifier {
    fn notify(&self, title: &str, body: &str) -> anyhow::Result<()> {
        self.fallback.notify(title, body)
    }

    fn fire(&self, r: &Reminder) -> anyhow::Result<()> {
        crate::util::lock_or_recover(&self.queue).push(r.clone());
        Ok(())
    }
}

/// The live notifier chain: sound, then popup queue, then system fallback.
/// Rebuilt on settings save â€” always with the popup queue attached.
fn make_notifier(queue: Arc<Mutex<Vec<Reminder>>>, timeout_secs: u32) -> Arc<dyn Notifier> {
    SoundNotifier::wrap(Arc::new(PopupNotifier {
        queue,
        fallback: SystemNotifier { timeout_secs },
    }))
}

/// Rolling frame timing, summarised every 60 frames when `REMIND_FRAME_DEBUG`
/// is set. Interval is measured between redraw starts, which is what the user
/// actually perceives while moving the mouse.
#[derive(Default)]
struct FrameStats {
    n: u32,
    last: Option<Instant>,
    sum_interval: Duration,
    max_interval: Duration,
    sum_draw: Duration,
    max_draw: Duration,
    sum_present: Duration,
    max_present: Duration,
}

impl FrameStats {
    fn record(&mut self, draw: Duration, present: Duration) {
        if let Some(prev) = self.last {
            let interval = prev.elapsed();
            self.sum_interval += interval;
            self.max_interval = self.max_interval.max(interval);
        }
        self.last = Some(Instant::now());
        self.sum_draw += draw;
        self.max_draw = self.max_draw.max(draw);
        self.sum_present += present;
        self.max_present = self.max_present.max(present);
        self.n += 1;
        if self.n < 60 {
            return;
        }
        if std::env::var_os("REMIND_FRAME_DEBUG").is_some() {
            let n = self.n as f64;
            log::info!(
                "frames={} interval avg={:.2}ms max={:.2}ms | draw avg={:.2}ms max={:.2}ms | present avg={:.2}ms max={:.2}ms",
                self.n,
                self.sum_interval.as_secs_f64() * 1e3 / n,
                self.max_interval.as_secs_f64() * 1e3,
                self.sum_draw.as_secs_f64() * 1e3 / n,
                self.max_draw.as_secs_f64() * 1e3,
                self.sum_present.as_secs_f64() * 1e3 / n,
                self.max_present.as_secs_f64() * 1e3,
            );
        }
        *self = FrameStats::default();
    }
}

/// The dialog's stored sound value: a built-in key, or `custom:<path>`
/// when the Custom file entry (index == SOUNDS.len()) is selected.
fn dialog_sound_value(d: &ui::Dialog) -> String {
    if d.sound >= ui::SOUNDS.len() {
        match &d.custom_sound {
            Some(p) => format!("custom:{p}"),
            None => "custom:".to_string(),
        }
    } else {
        ui::SOUNDS[d.sound].0.to_string()
    }
}

/// Picks a custom sound file. Returns its path, if one was chosen.
fn pick_sound_file() -> Option<String> {
    rfd::FileDialog::new()
        .add_filter("Audio files", &["wav", "mp3", "ogg", "flac", "m4a"])
        .pick_file()
        .map(|p| p.to_string_lossy().into_owned())
}

/// Accumulates wheel `dy` into a scroll target; pixel deltas (trackpads)
/// also move the displayed offset directly.
fn scroll_by(state: &mut ui::ScrollState, dy: f32, smooth: bool) {
    state.target += dy;
    if !smooth {
        state.offset = state.target;
    }
}

impl App {
    fn new() -> App {
        let store = crate::store::default_data_path().ok().map(Store::new);
        let cfg_path = crate::config::Config::resolve_path(None).ok();
        let cfg = match cfg_path.as_ref().map(|p| crate::config::Config::load(p)) {
            Some(Ok(c)) => c,
            Some(Err(e)) => {
                // Load errors must be visible, not silently defaulted.
                // (Logging starts just below.)
                eprintln!("warning: cannot load config: {e:#}");
                log::warn!("cannot load config: {e:#}");
                crate::config::Config::default()
            }
            None => crate::config::Config::default(),
        };
        init_log(&cfg.log_level);
        let default_time = cfg
            .default_time_of_day()
            .unwrap_or_else(|_| NaiveTime::from_hms_opt(9, 0, 0).unwrap());
        let toast_queue = Arc::new(Mutex::new(Vec::new()));
        let notifier = make_notifier(toast_queue.clone(), cfg.notification_timeout_secs);
        let dark = !matches!(cfg.theme.as_str(), "light");
        let mut ui = ui::Ui::new(dark);
        if let Some(s) = &store {
            if let Ok(list) = s.read(|db| Ok(db.reminders.clone())) {
                ui.reminders = list;
            }
            if let Some(msg) = s.take_notice() {
                ui.notify(msg);
            }
        }
        App {
            window: None,
            context: None,
            surface: None,
            ui,
            layout: None,
            cursor: (-1.0, -1.0),
            mods: ModifiersState::empty(),
            last_poll: Instant::now(),
            last_tick: Instant::now(),
            last_tick_attempt: Instant::now(),
            tick_failed: false,
            paused_until: None,
            last_scroll_anim: Instant::now(),
            store,
            scale: 1.0,
            cfg,
            cfg_path,
            notifier,
            default_time,
            surface_size: (0, 0),
            frames: FrameStats::default(),
            toasts: Vec::new(),
            toast_queue,
            toast_busy_logged: false,
            sound_owner: 0,
            tray_retry_at: None,
        }
    }

    /// Window scale factor times the configured `ui_scale`. Toast windows
    /// are sized physically at creation, so they keep the system scale.
    fn effective_scale(&self, window: &Window) -> f32 {
        window.scale_factor() as f32 * self.cfg.ui_scale
    }

    /// The theme to paint. `system` asks winit, which reads the Windows
    /// "app mode" preference; explicit settings win.
    fn resolve_dark(&self, event_loop: &ActiveEventLoop) -> bool {
        match self.cfg.theme.as_str() {
            "light" => false,
            "dark" => true,
            _ => event_loop
                .system_theme()
                .map(|t| matches!(t, winit::window::Theme::Dark))
                .unwrap_or(true),
        }
    }

    fn reload(&mut self) -> bool {
        let Some(store) = &self.store else {
            return false;
        };
        let Ok(list) = store.read(|db| Ok(db.reminders.clone())) else {
            return false;
        };
        if list == self.ui.reminders {
            return false;
        }
        self.ui.reminders = list;
        true
    }

    fn redraw(&self) {
        if let Some(w) = &self.window {
            w.request_redraw();
        }
    }

    /// Surfaces an error as a notice and repaints.
    fn fail(&mut self, e: &anyhow::Error) {
        self.ui.notify(format!("{e:#}"));
        self.redraw();
    }

    /// How many toast slots fit in the primary work area at the current
    /// scale; slots beyond this would stack on top of each other once `y`
    /// is clamped to the work-area top.
    fn toast_fit_slots(event_loop: &ActiveEventLoop) -> usize {
        let scale = event_loop
            .primary_monitor()
            .map(|m| m.scale_factor())
            .unwrap_or(1.0) as f32;
        let h = (toast::TOAST_H * scale).round().max(1.0) as i32;
        let gap = (8.0 * scale).round() as i32;
        let (_, top, _, bottom) = toast::work_area();
        ((bottom - top + gap) / (h + gap)).clamp(1, toast::TOAST_SLOTS as i32) as usize
    }

    /// Moves queued firings onto the UI thread and opens their popups.
    /// Reminders that could not be placed (all slots busy) go back to the
    /// front of the queue, ahead of anything that arrived while draining, so
    /// they retry next cycle instead of being lost: the daemon tick has
    /// already marked them fired.
    fn drain_toasts(&mut self, event_loop: &ActiveEventLoop) {
        // Empty queue: nothing to do (and any busy episode is over).
        let queue_empty = crate::util::lock_or_recover(&self.toast_queue).is_empty();
        if queue_empty {
            self.toast_busy_logged = false;
            return;
        }
        // No slot free or usable: leave the queue untouched instead of
        // taking and requeueing it on every wakeup, and warn at most once
        // per busy episode.
        let used_slots = (0..toast::TOAST_SLOTS)
            .filter(|i| self.toasts.iter().any(|t| t.slot == *i))
            .count();
        let lowest_free =
            (0..toast::TOAST_SLOTS).find(|i| !self.toasts.iter().any(|t| t.slot == *i));
        let fit = Self::toast_fit_slots(event_loop);
        if used_slots == toast::TOAST_SLOTS || lowest_free.is_some_and(|s| s >= fit) {
            if !self.toast_busy_logged {
                log::warn!("all toast slots are busy");
                self.toast_busy_logged = true;
            }
            return;
        }

        let pending: Vec<Reminder> = {
            let mut q = crate::util::lock_or_recover(&self.toast_queue);
            std::mem::take(&mut *q)
        };
        if pending.is_empty() {
            self.toast_busy_logged = false;
            return;
        }

        // One id-set read per batch: drop queued snapshots whose reminder
        // no longer exists (deleted/snoozed away before its popup opened).
        // A failed read skips validation rather than dropping everything.
        // `id == 0` is the adhoc test notification and is always kept.
        let valid_ids: Option<std::collections::HashSet<u64>> =
            self.store.as_ref().and_then(|store| {
                store
                    .read(|db| {
                        Ok(db
                            .reminders
                            .iter()
                            .map(|r| r.id)
                            .collect::<std::collections::HashSet<u64>>())
                    })
                    .ok()
            });
        // Coalesce by id, keeping the latest snapshot per id.
        let mut pending_coalesced: Vec<Reminder> = Vec::new();
        for r in pending {
            if r.id != 0 {
                if let Some(ids) = &valid_ids {
                    if !ids.contains(&r.id) {
                        continue;
                    }
                }
            }
            if let Some(existing) = pending_coalesced.iter_mut().find(|x| x.id == r.id) {
                *existing = r;
            } else {
                pending_coalesced.push(r);
            }
        }

        // Place while slots stay usable. Only the candidate being placed is
        // cloned (for `open_toast`'s by-value argument); the unplaced
        // remainder is moved back to the front of the queue untouched.
        let mut idx = 0;
        while idx < pending_coalesced.len() {
            let Some(slot) =
                (0..toast::TOAST_SLOTS).find(|i| !self.toasts.iter().any(|t| t.slot == *i))
            else {
                break;
            };
            if slot >= fit {
                break;
            }
            let candidate = pending_coalesced[idx].clone();
            let placed_id = candidate.id;
            if self.open_toast(event_loop, candidate) {
                // Each firing's sound already played (SoundNotifier) and
                // superseded the previous one; the newest placed toast
                // owns the currently playing sound.
                if placed_id != 0 {
                    self.sound_owner = placed_id;
                }
                self.toast_busy_logged = false;
                idx += 1;
            } else {
                break;
            }
        }
        if idx < pending_coalesced.len() {
            let unplaced: Vec<Reminder> = pending_coalesced.into_iter().skip(idx).collect();
            let mut q = crate::util::lock_or_recover(&self.toast_queue);
            let mut restored = unplaced;
            restored.append(&mut *q);
            *q = restored;
        } else {
            let queue_empty = crate::util::lock_or_recover(&self.toast_queue).is_empty();
            if queue_empty {
                self.toast_busy_logged = false;
            }
        }
    }

    /// System-notification fallback for popups that cannot be created.
    /// Sound already played in `SoundNotifier` before the reminder queued,
    /// so it is not played again here.
    fn fire_system_fallback(&self, reminder: &Reminder) {
        let fallback = SystemNotifier {
            timeout_secs: self.cfg.notification_timeout_secs,
        };
        if let Err(e) = fallback.fire(reminder) {
            log::error!("system notification fallback failed: {e:#}");
        }
    }

    /// Returns true when the reminder was placed in a popup (or handed to
    /// the system-notification fallback); false only when every slot is
    /// busy and the caller must requeue it.
    fn open_toast(&mut self, event_loop: &ActiveEventLoop, reminder: Reminder) -> bool {
        let Some(slot) =
            (0..toast::TOAST_SLOTS).find(|i| !self.toasts.iter().any(|t| t.slot == *i))
        else {
            log::warn!("all toast slots are busy");
            return false;
        };
        // On a short work area the `y.max(top)` clamp below would stack
        // slots beyond `fit` identically; treat those as busy so the
        // caller requeues instead of overlapping popups.
        if slot >= Self::toast_fit_slots(event_loop) {
            return false;
        }
        let scale = event_loop
            .primary_monitor()
            .map(|m| m.scale_factor())
            .unwrap_or(1.0) as f32;
        let w = (toast::TOAST_W * scale).round().max(1.0) as u32;
        let h = (toast::TOAST_H * scale).round().max(1.0) as u32;
        let (_, top, right, bottom) = toast::work_area();
        let gap = (8.0 * scale).round() as i32;
        let x = right - w as i32 - (8.0 * scale).round() as i32;
        let y =
            (bottom - h as i32 - (12.0 * scale).round() as i32 - slot as i32 * (h as i32 + gap))
                .max(top);

        let attrs = Window::default_attributes()
            .with_title("Remind")
            .with_inner_size(PhysicalSize::new(w, h))
            .with_position(PhysicalPosition::new(x, y))
            .with_decorations(false)
            .with_resizable(false)
            .with_window_level(WindowLevel::AlwaysOnTop)
            .with_active(false)
            .with_visible(false)
            .with_theme(Some(if self.ui.theme.dark {
                winit::window::Theme::Dark
            } else {
                winit::window::Theme::Light
            }));
        let window = match event_loop.create_window(attrs) {
            Ok(w) => Rc::new(w),
            Err(e) => {
                log::error!("cannot create toast window: {e}");
                self.fire_system_fallback(&reminder);
                return true;
            }
        };
        let Some(mut layer) = toast::Layer::attach(&window) else {
            log::error!("cannot attach layered surface to toast window");
            self.fire_system_fallback(&reminder);
            return true;
        };

        let scale = window.scale_factor() as f32;
        let size = window.inner_size();
        let layout = self.ui.layout_toast_card(
            &reminder,
            size.width as f32 / scale,
            size.height as f32 / scale,
            scale,
        );
        // Paint the first animation frame before showing, so the window never
        // flashes an opaque rectangle.
        let slide = (TOAST_SLIDE_IN * scale).round() as i32;
        if let Some(mut canvas) = Canvas::new(size.width, size.height, scale) {
            self.ui
                .draw_toast_card(&mut canvas, &layout, None, 0.0, 8.0);
            layer.present_at(&canvas.pixmap, x + slide, y);
        }
        // Not `window.set_visible`: winit re-applies its window style on show,
        // which clears WS_EX_LAYERED and leaves an opaque black rectangle.
        toast::show_no_activate(&window);
        window.request_redraw();
        self.toasts.push(ToastWin {
            window,
            reminder,
            layout,
            hover: None,
            created: Instant::now(),
            closing: None,
            base: (x, y),
            layer,
            slot,
        });
        true
    }

    fn render_toast(&mut self, id: WindowId) {
        let Some(i) = self.toasts.iter().position(|t| t.window.id() == id) else {
            return;
        };
        let size = self.toasts[i].window.inner_size();
        let scale = self.toasts[i].window.scale_factor() as f32;
        let Some(mut canvas) = Canvas::new(size.width, size.height, scale) else {
            return;
        };
        let (layout, hover, created, closing, base) = {
            let t = &self.toasts[i];
            (t.layout.clone(), t.hover, t.created, t.closing, t.base)
        };
        // Entrance: the whole window eases in from the right while the card
        // fades in and rises. Exit: it eases back out to the right.
        let (alpha, dy, dx) = if let Some(at) = closing {
            let p = (at.elapsed().as_secs_f32() / TOAST_OUT.as_secs_f32()).clamp(0.0, 1.0);
            let e = ease_out(p);
            (1.0 - e, 0.0, TOAST_SLIDE_OUT * scale * e)
        } else {
            let p = (created.elapsed().as_secs_f32() / TOAST_IN.as_secs_f32()).clamp(0.0, 1.0);
            let e = ease_out(p);
            (e, 8.0 * (1.0 - e), TOAST_SLIDE_IN * scale * (1.0 - e))
        };
        self.ui
            .draw_toast_card(&mut canvas, &layout, hover, alpha, dy);
        self.toasts[i]
            .layer
            .present_at(&canvas.pixmap, base.0 + dx.round() as i32, base.1);
    }

    fn toast_event(&mut self, id: WindowId, event: WindowEvent) {
        let Some(i) = self.toasts.iter().position(|t| t.window.id() == id) else {
            return;
        };
        if matches!(event, WindowEvent::RedrawRequested) {
            self.render_toast(id);
            return;
        }
        // Once a popup is fading out, ignore clicks and keys but keep painting.
        if self.toasts[i].closing.is_some() {
            return;
        }
        match event {
            WindowEvent::CloseRequested => self.begin_toast_close(i),
            WindowEvent::CursorMoved { position, .. } => {
                let scale = self.toasts[i].window.scale_factor() as f32;
                let (x, y) = (position.x as f32 / scale, position.y as f32 / scale);
                let l = &self.toasts[i].layout;
                let hover = if l.snooze.contains(x, y) {
                    Some(0)
                } else if l.dismiss.contains(x, y) {
                    Some(1)
                } else {
                    None
                };
                if hover != self.toasts[i].hover {
                    self.toasts[i].hover = hover;
                    self.toasts[i].window.set_cursor(if hover.is_some() {
                        CursorIcon::Pointer
                    } else {
                        CursorIcon::Default
                    });
                    self.toasts[i].window.request_redraw();
                }
            }
            WindowEvent::CursorLeft { .. } => {
                if self.toasts[i].hover.take().is_some() {
                    self.toasts[i].window.set_cursor(CursorIcon::Default);
                    self.toasts[i].window.request_redraw();
                }
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } => match self.toasts[i].hover {
                Some(0) => self.snooze_toast(i),
                Some(1) => self.begin_toast_close(i),
                _ => {}
            },
            WindowEvent::KeyboardInput { event, .. }
                if event.state == ElementState::Pressed
                    && matches!(event.logical_key, WinitKey::Named(NamedKey::Escape)) =>
            {
                self.begin_toast_close(i);
            }
            _ => {}
        }
    }

    /// Starts the fade/slide-out; `about_to_wait` removes the window once the
    /// animation has played. The reminder itself is updated by the caller.
    fn begin_toast_close(&mut self, i: usize) {
        // Stop the sound only if THIS toast owns it; dismissing an older
        // toast must not silence the sound of a newer one still open.
        let owner_id = self.toasts[i].reminder.id;
        if owner_id != 0 && self.sound_owner == owner_id {
            crate::sound::stop();
            self.sound_owner = 0;
        }
        let t = &mut self.toasts[i];
        if t.closing.is_some() {
            return;
        }
        t.closing = Some(Instant::now());
        t.hover = None;
        t.window.set_cursor(CursorIcon::Default);
        t.window.request_redraw();
    }

    /// `toast_snooze` from the webview build: repeating reminders fork a new
    /// one-shot copy, plain reminders are moved in place.
    fn snooze_toast(&mut self, i: usize) {
        let id = self.toasts[i].reminder.id;
        let now = Local::now();
        let result = match &self.store {
            Some(store) => store.modify(move |db| {
                let Some(idx) = db.reminders.iter().position(|x| x.id == id) else {
                    return Ok(false);
                };
                let repeating = db.reminders[idx].is_repeating();
                if repeating {
                    // Fork from the current row, not the toast snapshot.
                    let mut snoozed = db.reminders[idx].clone();
                    let until = now + ChronoDuration::seconds(snoozed.snooze_secs);
                    snoozed.id = db.alloc_id()?;
                    snoozed.apply_snooze(until);
                    snoozed.repeat_secs = None;
                    snoozed.repeat_days.clear();
                    snoozed.repeat_month_day = None;
                    snoozed.created = Some(now);
                    db.reminders.push(snoozed);
                } else {
                    // One-shots are already `fired=true` here: tick marks
                    // them fired before notifying, so that state is the
                    // normal toast path, not "completed elsewhere".
                    let x = &mut db.reminders[idx];
                    let until = now + ChronoDuration::seconds(x.snooze_secs);
                    x.apply_snooze(until);
                }
                Ok(true)
            }),
            None => {
                self.ui.notify("no reminder store available");
                self.redraw();
                return;
            }
        };
        match result {
            Ok(true) => {
                self.reload();
                self.begin_toast_close(i);
            }
            // Row gone: not retryable, so close the toast instead of
            // leaving it waiting on the hidden main window's notice.
            Ok(false) => {
                self.ui.notify(format!("reminder {id} no longer exists"));
                self.begin_toast_close(i);
                self.redraw();
            }
            Err(e) => {
                self.fail(&e);
            }
        }
    }

    fn render(&mut self) {
        let t_frame = Instant::now();
        let Some(window) = self.window.clone() else {
            return;
        };
        let size = window.inner_size();
        if size.width == 0 || size.height == 0 {
            return;
        }
        let scale = self.effective_scale(&window);
        self.scale = scale;

        let Some(mut canvas) = Canvas::new(size.width, size.height, scale) else {
            return;
        };
        let now = Local::now();
        let (lw, lh) = (size.width as f32 / scale, size.height as f32 / scale);
        let layout = self.ui.layout(lw, lh, scale, now);
        self.ui.hovered_card = layout.card_at(self.cursor.0, self.cursor.1);
        self.ui.hover = layout.hit(self.cursor.0, self.cursor.1, self.ui.hovered_card);
        let t_layout = t_frame.elapsed();

        self.ui.draw(&mut canvas, &layout, now);
        let t_draw = t_frame.elapsed();
        if t_draw > Duration::from_millis(12) && std::env::var_os("REMIND_FRAME_DEBUG").is_some() {
            log::info!(
                "slow frame layout={:.1}ms draw={:.1}ms",
                t_layout.as_secs_f64() * 1e3,
                (t_draw - t_layout).as_secs_f64() * 1e3
            );
        }

        let cursor = if self.ui.hover.as_ref().is_some_and(|a| a.is_text_input()) {
            CursorIcon::Text
        } else if self.ui.hover.is_some() {
            CursorIcon::Pointer
        } else {
            CursorIcon::Default
        };
        window.set_cursor(cursor);
        self.layout = Some(layout);

        let Some(surface) = self.surface.as_mut() else {
            return;
        };
        let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else {
            return;
        };
        if self.surface_size != (size.width, size.height) {
            if surface.resize(w, h).is_err() {
                return;
            }
            self.surface_size = (size.width, size.height);
        }
        let Ok(mut buffer) = surface.buffer_mut() else {
            return;
        };
        // The canvas is opaque and tiny-skia stores premultiplied RGBA, so the
        // straight RGB bytes are already what softbuffer wants; only R and B
        // swap places (0x00RRGGBB). Skipping `demultiply()` here saves a float
        // divide per pixel on every frame.
        for (dst, px) in buffer
            .iter_mut()
            .zip(canvas.pixmap.data().as_chunks::<4>().0)
        {
            *dst = (px[2] as u32) | ((px[1] as u32) << 8) | ((px[0] as u32) << 16);
        }
        let _ = buffer.present();
        let t_present = t_frame.elapsed() - t_draw;

        self.frames.record(t_draw, t_present);
    }

    /// Applies a change to the store, then re-reads it so the UI matches disk.
    /// Returns whether the change was applied and re-read; `false` on error
    /// or when there is no store.
    fn mutate<F>(&mut self, f: F) -> bool
    where
        F: FnOnce(&mut crate::model::Db, DateTime<Local>) -> anyhow::Result<()>,
    {
        let now = Local::now();
        let result = match &self.store {
            Some(store) => store.modify(|db| f(db, now)),
            None => return false,
        };
        let applied = match result {
            Ok(()) => {
                self.reload();
                true
            }
            Err(e) => {
                let msg = format!("{e:#}");
                self.ui.notify(msg);
                false
            }
        };
        self.redraw();
        applied
    }

    fn snooze(&mut self, id: u64, when: &str) {
        let now = Local::now();
        let Ok(due) = crate::timeparse::parse_due(when, now, self.default_time) else {
            return;
        };
        if due <= now {
            return;
        }
        self.mutate(move |db, _| {
            for r in db.reminders.iter_mut().filter(|r| r.id == id) {
                r.apply_snooze(due);
            }
            Ok(())
        });
    }

    // ------------------------------------------------------------------ dialog

    fn new_reminder(&mut self) {
        let secs = self.cfg.snooze_duration().num_seconds();
        self.ui.open_dialog(ui::Dialog::new_now(Local::now(), secs));
        self.redraw();
    }

    fn edit_reminder(&mut self, id: u64) {
        if let Some(r) = self.ui.reminders.iter().find(|r| r.id == id).cloned() {
            self.ui.open_dialog(ui::Dialog::from_reminder(&r));
            self.redraw();
        }
    }

    fn save_dialog(&mut self) {
        let Some(d) = self.ui.dialog.clone() else {
            return;
        };
        let now = Local::now();
        if let Some(p) = d.problem(now) {
            self.ui.notify(p);
            self.redraw();
            return;
        }
        let Some(due) = d.first_due(now) else { return };
        let message = match crate::model::validate_message(&d.title.text) {
            Ok(m) => m,
            Err(e) => {
                self.fail(&e);
                return;
            }
        };
        // Custom sound chosen via keyboard but no file picked yet: ask now;
        // cancelling the picker aborts the save.
        let sound = if d.sound >= ui::SOUNDS.len() && d.custom_sound.is_none() {
            match pick_sound_file() {
                Some(p) => {
                    if let Some(dd) = self.ui.dialog.as_mut() {
                        dd.custom_sound = Some(p.clone());
                    }
                    format!("custom:{p}")
                }
                None => {
                    self.ui
                        .notify("Pick a sound file, or choose a built-in sound");
                    self.redraw();
                    return;
                }
            }
        } else {
            dialog_sound_value(&d)
        };
        let description = d.desc.text.trim().to_string();
        let repeat_days = if d.repeat && !d.monthly {
            let mut v = d.days_list();
            v.sort_unstable();
            v
        } else {
            Vec::new()
        };
        let repeat_month_day = if d.repeat && d.monthly {
            Some(due.day() as u8)
        } else {
            None
        };
        let repeat_secs = if d.repeat { None } else { d.kept };
        let tags = crate::model::normalize_tags(vec![d.tags.text.clone()]);
        let snooze_secs = ui::SNOOZES[d.snooze].0;
        let editing = d.editing;

        if self.mutate(move |db, _| {
            if let Some(id) = editing {
                let r = db
                    .reminders
                    .iter_mut()
                    .find(|r| r.id == id)
                    .ok_or_else(|| anyhow!("no reminder with id {id}"))?;
                r.message = message;
                r.description = description;
                r.due = due;
                r.repeat_secs = repeat_secs;
                r.repeat_days = repeat_days;
                r.repeat_month_day = repeat_month_day;
                r.tags = tags;
                r.sound = sound;
                r.snooze_secs = snooze_secs;
                if due > now {
                    r.fired = false;
                }
            } else {
                db.add_full(
                    NewReminder {
                        message,
                        description,
                        due,
                        repeat_secs,
                        repeat_days,
                        repeat_month_day,
                        tags,
                        sound,
                        snooze_secs,
                    },
                    now,
                )?;
            }
            Ok(())
        }) {
            self.ui.close_dialog();
        }
    }

    fn step_hour(&mut self, d: i32) {
        if let Some(dlg) = self.ui.dialog.as_mut() {
            dlg.hour = (((dlg.hour as i32 - 1 + d + 12) % 12) + 1) as u32;
        }
    }

    fn step_minute(&mut self, d: i32) {
        if let Some(dlg) = self.ui.dialog.as_mut() {
            dlg.minute = ((dlg.minute as i32 + d + 60) % 60) as u32;
        }
    }

    // ---------------------------------------------------------------- settings

    fn load_settings(&mut self) {
        let f = &mut self.ui.settings_form;
        f.snooze = ui::Input::new(self.cfg.default_snooze.clone());
        f.time = ui::Input::new(self.cfg.default_time.clone());
        f.poll = ui::Input::new(self.cfg.poll_secs.to_string());
        f.quiet_start = ui::Input::new(self.cfg.quiet_start.clone());
        f.quiet_end = ui::Input::new(self.cfg.quiet_end.clone());
        f.autostart = autostart_enabled();
        f.focus = None;
        f.saved = false;
        f.saved_at = None;
        f.error = None;
    }

    fn save_settings(&mut self) {
        let f = self.ui.settings_form.clone();
        let mut cfg = self.cfg.clone();
        match f.poll.text.trim().parse::<u64>() {
            Ok(v) => cfg.poll_secs = v,
            Err(_) => {
                self.ui.settings_form.error =
                    Some("invalid value for config key 'poll_secs'".to_string());
                self.redraw();
                return;
            }
        }
        cfg.default_snooze = f.snooze.text.trim().to_string();
        cfg.default_time = f.time.text.trim().to_string();
        cfg.quiet_start = f.quiet_start.text.trim().to_string();
        cfg.quiet_end = f.quiet_end.text.trim().to_string();

        let saved = match &self.cfg_path {
            Some(path) => cfg.save(path),
            None => Err(anyhow!("cannot determine a config directory")),
        };
        match saved {
            Ok(()) => {
                self.ui.settings_form.error = None;
                self.ui.settings_form.saved = true;
                self.ui.settings_form.saved_at = Some(Instant::now());
                self.cfg = cfg;
                if let Ok(t) = self.cfg.default_time_of_day() {
                    self.default_time = t;
                }
                self.notifier =
                    make_notifier(self.toast_queue.clone(), self.cfg.notification_timeout_secs);
            }
            Err(e) => self.ui.settings_form.error = Some(format!("{e:#}")),
        }
        self.redraw();
    }

    /// Applies a pause request: positive minutes pauses that long,
    /// negative resumes now. Mirrors state into the header button.
    fn set_pause(&mut self, minutes: i32, now: Instant) {
        if minutes < 0 {
            self.paused_until = None;
            self.ui.paused = false;
            log::info!("reminders resumed");
            self.ui.notify("Reminders resumed");
        } else {
            self.paused_until = Some(now + Duration::from_secs(minutes as u64 * 60));
            self.ui.paused = true;
            log::info!("reminders paused for {minutes} min");
            self.ui
                .notify(format!("Reminders paused for {minutes} min"));
        }
    }

    fn test_notification(&mut self) {
        let r = Reminder::adhoc(
            "Test reminder",
            "This is how your reminders will look.",
            Local::now(),
        );
        if let Err(e) = self.notifier.fire(&r) {
            self.ui.notify(format!("{e:#}"));
        }
    }

    fn toggle_autostart(&mut self) {
        let on = !self.ui.settings_form.autostart;
        match set_autostart(on) {
            Ok(()) => self.ui.settings_form.autostart = autostart_enabled(),
            Err(e) => self.ui.notify(format!("{e:#}")),
        }
        self.redraw();
    }

    fn export_backup(&mut self) {
        let Some(store) = self.store.clone() else {
            self.ui.notify("no reminder store available");
            return;
        };
        let stamp = Local::now().format("%Y%m%d-%H%M%S");
        let Some(path) = rfd::FileDialog::new()
            .set_file_name(format!("remind-backup-{stamp}.json"))
            .add_filter("Remind backup (*.json)", &["json"])
            .save_file()
        else {
            return;
        };
        match store.export_to(&path) {
            Ok(()) => self
                .ui
                .notify(format!("Backup saved to {}", path.display())),
            Err(e) => self.ui.notify(format!("{e:#}")),
        }
        self.redraw();
    }

    fn import_backup(&mut self) {
        let Some(store) = self.store.clone() else {
            self.ui.notify("no reminder store available");
            return;
        };
        let Some(path) = rfd::FileDialog::new()
            .add_filter("Remind backup (*.json)", &["json"])
            .pick_file()
        else {
            return;
        };
        match store.import_from(&path) {
            Ok(n) => {
                self.reload();
                self.ui.notify(format!("Imported {n} reminder(s)"));
            }
            Err(e) => self.ui.notify(format!("{e:#}")),
        }
        self.redraw();
    }

    fn open_data_dir(&mut self) {
        let dir = self
            .store
            .as_ref()
            .and_then(|s| s.path.parent().map(|p| p.to_path_buf()));
        let Some(dir) = dir else {
            self.ui.notify("no data directory");
            return;
        };
        if let Err(e) = crate::util::open_path(&dir) {
            self.ui.notify(format!("{e:#}"));
        }
    }

    // ------------------------------------------------------------------ input

    fn wheel(&mut self, dy: f32, smooth: bool) {
        if dy == 0.0 {
            return;
        }
        let (x, y) = self.cursor;
        let Some(l) = &self.layout else { return };
        // Line deltas (mouse wheel notches) accumulate into a target that
        // `about_to_wait` eases toward over several frames, like a browser.
        // Pixel deltas (trackpads) are already continuous, so apply them
        // directly and cancel any in-flight glide.
        let mut scrolled = false;
        if let Some(d) = &l.dialog {
            let step = if dy < 0.0 { 1 } else { -1 };
            if d.digit[0].contains(x, y)
                || d.chev_up[0].contains(x, y)
                || d.chev_dn[0].contains(x, y)
            {
                self.step_hour(step);
            } else if d.digit[1].contains(x, y)
                || d.chev_up[1].contains(x, y)
                || d.chev_dn[1].contains(x, y)
            {
                self.step_minute(step);
            } else {
                scroll_by(&mut self.ui.dialog_scroll, dy, smooth);
                scrolled = true;
            }
        } else if l.settings.is_some() {
            scroll_by(&mut self.ui.settings_scroll, dy, smooth);
            scrolled = true;
        } else {
            scroll_by(&mut self.ui.page_scroll, dy, smooth);
            scrolled = true;
        }
        if scrolled {
            self.last_scroll_anim = Instant::now();
        }
        self.redraw();
    }

    fn key(&mut self, key: ui::Key, shift: bool) {
        let now = Local::now();
        // Clipboard editing keys (Ctrl+A/C/X/V) apply to whichever text
        // field is focused; they take priority over app shortcuts.
        let key = if self.mods.control_key() {
            match key {
                ui::Key::Char(c) if c.eq_ignore_ascii_case(&'a') => ui::Key::SelectAll,
                ui::Key::Char(c) if c.eq_ignore_ascii_case(&'c') => ui::Key::Copy,
                ui::Key::Char(c) if c.eq_ignore_ascii_case(&'x') => ui::Key::Cut,
                ui::Key::Char(c) if c.eq_ignore_ascii_case(&'v') => ui::Key::Paste,
                other => other,
            }
        } else {
            key
        };
        let mut clip = ui::Clipboard {
            get: &mut || {
                arboard::Clipboard::new()
                    .ok()
                    .and_then(|mut c| c.get_text().ok())
            },
            set: &mut |s: &str| {
                if let Ok(mut c) = arboard::Clipboard::new() {
                    let _ = c.set_text(s.to_string());
                }
            },
        };
        if self.ui.dialog.is_some() {
            if let Some(a) = self.ui.key(key, shift, now, &mut clip) {
                self.apply(a);
            }
            self.redraw();
            return;
        }

        let ctrl = self.mods.control_key();
        if ctrl {
            // Clipboard keys were already translated to SelectAll/Copy/Cut/
            // Paste above and must reach the focused field (search/settings).
            // Only plain Ctrl+letter shortcuts are consumed here.
            if !matches!(
                key,
                ui::Key::SelectAll | ui::Key::Copy | ui::Key::Cut | ui::Key::Paste
            ) {
                if let ui::Key::Char(c) = key {
                    match c.to_ascii_lowercase() {
                        'n' => self.new_reminder(),
                        'f' => {
                            self.ui.view_settings = false;
                            self.ui.search_focus = true;
                            self.redraw();
                        }
                        ',' => self.open_settings(),
                        _ => {}
                    }
                }
                return;
            }
        }

        if key == ui::Key::Escape {
            if !self.ui.search.text.is_empty() {
                self.ui.search = ui::Input::default();
            } else {
                self.ui.selected.clear();
            }
            self.redraw();
            return;
        }

        if let Some(a) = self.ui.key(key, shift, now, &mut clip) {
            self.apply(a);
        }
        self.redraw();
    }

    fn open_settings(&mut self) {
        self.ui.view_settings = true;
        self.ui.search_focus = false;
        self.load_settings();
        self.redraw();
    }

    fn click(&mut self) {
        let Some(layout) = &self.layout else { return };
        let Some(action) = layout.hit(self.cursor.0, self.cursor.1, self.ui.hovered_card) else {
            // Clicking empty space blurs the search box.
            if self.ui.search_focus {
                self.ui.search_focus = false;
                self.redraw();
            }
            return;
        };
        log::info!("action: {action:?}");
        self.apply(action);
    }

    /// Scrolls the dialog (instantly) so the open menu's anchor sits
    /// near the top of the scrollport — that's what lets the menu
    /// open downward inside a short window instead of flipping up.
    fn scroll_dialog_to_menu_anchor(&mut self) {
        let Some(dl) = self.layout.as_ref().and_then(|l| l.dialog.clone()) else {
            return;
        };
        let Some(d) = &self.ui.dialog else { return };
        let anchor = if d.menu == Some(0) {
            dl.sound
        } else {
            dl.snooze
        };
        let max = (dl.content_h - dl.inner.h).max(0.0);
        let want = (anchor.y + dl.scroll - 56.0).clamp(0.0, max);
        self.ui.dialog_scroll.offset = want;
        self.ui.dialog_scroll.target = want;
    }

    fn apply(&mut self, action: ui::Action) {
        use ui::Action as A;
        match action {
            A::Brand | A::Dashboard => {
                self.ui.view_settings = false;
                self.ui.tag = None;
                self.ui.search_focus = false;
            }
            A::Settings => self.open_settings(),
            A::Tab(tab) => self.ui.tab = tab,
            A::Tag(name) => {
                self.ui.tag = if self.ui.tag.as_deref() == Some(name.as_str()) {
                    None
                } else {
                    Some(name)
                };
                self.ui.view_settings = false;
            }
            A::Fold => self.ui.compact = !self.ui.compact,
            A::ClearTag => self.ui.tag = None,
            A::Test => self.test_notification(),
            A::TogglePause => {
                let now = Instant::now();
                if self.paused_until.is_some_and(|t| t > now) {
                    self.set_pause(-1, now);
                } else {
                    self.set_pause(60, now);
                }
            }
            A::Search(x) => {
                if let Some(l) = &self.layout {
                    self.ui.focus_search_at(l, x, self.scale);
                } else {
                    self.ui.search_focus = true;
                }
                self.ui.poke_caret();
            }
            A::New => self.new_reminder(),
            A::CardToggle(id) => {
                if !self.ui.selected.insert(id) {
                    self.ui.selected.remove(&id);
                }
            }
            A::CardDone(id) => {
                self.mutate(move |db, now| {
                    for r in db.reminders.iter_mut().filter(|r| r.id == id) {
                        r.complete(now);
                    }
                    Ok(())
                });
            }
            A::CardSnooze(id) => {
                let when = self
                    .ui
                    .reminders
                    .iter()
                    .find(|r| r.id == id)
                    .map(|r| format!("{}s", r.snooze_secs))
                    .unwrap_or_else(|| "10m".to_string());
                self.snooze(id, &when);
            }
            A::CardMini(id, mini) => {
                let when = match mini {
                    ui::Mini::Plus10m => "10m",
                    ui::Mini::Plus1h => "1h",
                    ui::Mini::Tomorrow => "tomorrow",
                };
                self.snooze(id, when);
            }
            A::CardEdit(id) => self.edit_reminder(id),
            A::CardDuplicate(id) => {
                self.mutate(move |db, now| {
                    if let Some(mut c) = db.reminders.iter().find(|r| r.id == id).cloned() {
                        c.id = db.alloc_id()?;
                        c.fired = false;
                        c.snoozed_count = 0;
                        c.created = Some(now);
                        if c.due <= now {
                            c.due = now + ChronoDuration::minutes(10);
                        }
                        db.reminders.push(c);
                    }
                    Ok(())
                });
            }
            A::CardRemove(id) => {
                self.ui.selected.remove(&id);
                self.mutate(move |db, _| {
                    db.reminders.retain(|r| r.id != id);
                    Ok(())
                });
            }

            // ----------------------------------------------------- bulk bar
            A::BulkDone => {
                let ids: Vec<u64> = self.ui.selected.iter().copied().collect();
                self.ui.selected.clear();
                self.ui.bulk_armed = false;
                self.mutate(move |db, now| {
                    for r in db.reminders.iter_mut().filter(|r| ids.contains(&r.id)) {
                        r.complete(now);
                    }
                    Ok(())
                });
            }
            A::BulkSnooze => {
                let ids: Vec<u64> = self.ui.selected.iter().copied().collect();
                self.ui.selected.clear();
                self.ui.bulk_armed = false;
                let now = Local::now();
                let Ok(due) = crate::timeparse::parse_due("10m", now, self.default_time) else {
                    return;
                };
                self.mutate(move |db, _| {
                    for r in db.reminders.iter_mut().filter(|r| ids.contains(&r.id)) {
                        r.apply_snooze(due);
                    }
                    Ok(())
                });
            }
            A::BulkDelete => {
                if !self.ui.bulk_armed {
                    self.ui.bulk_armed = true;
                    self.ui.bulk_armed_at = Some(Instant::now());
                } else {
                    let ids: Vec<u64> = self.ui.selected.iter().copied().collect();
                    self.ui.selected.clear();
                    self.ui.bulk_armed = false;
                    self.ui.bulk_armed_at = None;
                    self.mutate(move |db, _| {
                        db.reminders.retain(|r| !ids.contains(&r.id));
                        Ok(())
                    });
                }
            }
            A::BulkClear => {
                self.ui.selected.clear();
                self.ui.bulk_armed = false;
                self.ui.bulk_armed_at = None;
            }

            // ------------------------------------------------------- dialog
            A::DlgClose => self.ui.close_dialog(),
            A::DlgSave => self.save_dialog(),
            A::DlgDelete => {
                let Some(d) = self.ui.dialog.as_mut() else {
                    return;
                };
                if !d.armed {
                    d.armed = true;
                    d.armed_at = Some(Instant::now());
                } else if let Some(id) = d.editing {
                    self.ui.selected.remove(&id);
                    self.ui.close_dialog();
                    self.mutate(move |db, _| {
                        db.reminders.retain(|r| r.id != id);
                        Ok(())
                    });
                }
            }
            A::DlgPlay => {
                if let Some(d) = &self.ui.dialog {
                    let v = dialog_sound_value(d);
                    crate::sound::play_preview(&v, 3.0);
                }
            }
            A::DlgHourUp => self.step_hour(1),
            A::DlgHourDown => self.step_hour(-1),
            A::DlgMinUp => self.step_minute(1),
            A::DlgMinDown => self.step_minute(-1),
            A::DlgAmPm => {
                if let Some(d) = self.ui.dialog.as_mut() {
                    d.pm = !d.pm;
                }
            }
            A::DlgRepeat => {
                if let Some(d) = self.ui.dialog.as_mut() {
                    d.repeat = !d.repeat;
                }
            }
            A::DlgMode(monthly) => {
                if let Some(d) = self.ui.dialog.as_mut() {
                    d.monthly = monthly;
                }
            }
            A::DlgDay(i) => {
                if let Some(d) = self.ui.dialog.as_mut() {
                    if let Some(slot) = d.days.get_mut(i as usize) {
                        *slot = !*slot;
                    }
                }
            }
            A::DlgSound => {
                if let Some(d) = self.ui.dialog.as_mut() {
                    d.menu = Some(0);
                    d.menu_pos = Some(d.sound);
                    d.cal_open = false;
                }
                self.scroll_dialog_to_menu_anchor();
            }
            A::DlgSnooze => {
                if let Some(d) = self.ui.dialog.as_mut() {
                    d.menu = Some(1);
                    d.menu_pos = Some(d.snooze);
                    d.cal_open = false;
                }
                self.scroll_dialog_to_menu_anchor();
            }
            A::DlgField(i, x, y) => {
                if let Some(l) = &self.layout {
                    self.ui.focus_dialog_field(l, i, x, y, self.scale);
                }
                self.ui.poke_caret();
            }
            A::DlgCalendar => {
                let Some(d) = self.ui.dialog.as_mut() else {
                    return;
                };
                if d.cal_open {
                    d.cal_open = false;
                } else {
                    let base = ui::parse_date(d.date.text.trim())
                        .or_else(|| d.first_due(Local::now()).map(|x| x.date_naive()))
                        .unwrap_or_else(|| Local::now().date_naive());
                    d.cal_year = base.year();
                    d.cal_month = base.month();
                    d.cal_open = true;
                    d.menu = None;
                    d.focus = Some(2);
                }
            }
            A::DlgCalPrev | A::DlgCalNext => {
                if let Some(d) = self.ui.dialog.as_mut() {
                    let step = if action == A::DlgCalPrev { -1 } else { 1 };
                    let (year, month) = ui::shift_month(d.cal_year, d.cal_month, step);
                    d.cal_year = year;
                    d.cal_month = month;
                }
            }
            A::DlgCalDay(day) => {
                if let Some(d) = self.ui.dialog.as_mut() {
                    if let Some(date) = NaiveDate::from_ymd_opt(d.cal_year, d.cal_month, day) {
                        d.date = ui::Input::new(date.format("%m/%d/%Y").to_string());
                        d.focus = Some(2);
                        d.cal_open = false;
                    }
                }
            }
            A::DlgCalToday => {
                if let Some(d) = self.ui.dialog.as_mut() {
                    d.date =
                        ui::Input::new(Local::now().date_naive().format("%m/%d/%Y").to_string());
                    d.focus = Some(2);
                    d.cal_open = false;
                }
            }
            A::DlgCalClear => {
                if let Some(d) = self.ui.dialog.as_mut() {
                    d.date = ui::Input::default();
                    d.focus = Some(2);
                    d.cal_open = false;
                }
            }
            A::DlgCalClose => {
                if let Some(d) = self.ui.dialog.as_mut() {
                    d.cal_open = false;
                }
            }
            A::DlgMenuClose => {
                if let Some(d) = self.ui.dialog.as_mut() {
                    d.menu = None;
                    d.menu_pos = None;
                }
            }
            A::DlgNext => {
                if let Some(d) = self.ui.dialog.as_mut() {
                    d.date = ui::Input::default();
                }
            }
            A::DlgMenu(i) => {
                let picked_custom = if let Some(d) = &self.ui.dialog {
                    d.menu == Some(0) && i as usize >= ui::SOUNDS.len()
                } else {
                    false
                };
                if picked_custom {
                    if let Some(path) = pick_sound_file() {
                        if let Some(d) = self.ui.dialog.as_mut() {
                            d.sound = i as usize;
                            d.custom_sound = Some(path.clone());
                            crate::sound::play_preview(&format!("custom:{path}"), 3.0);
                        }
                    }
                } else if let Some(d) = self.ui.dialog.as_mut() {
                    match d.menu {
                        Some(0) => {
                            d.sound = i as usize;
                            let v = dialog_sound_value(d);
                            crate::sound::play_preview(&v, 3.0);
                        }
                        Some(1) => d.snooze = i as usize,
                        _ => {}
                    }
                }
                if let Some(d) = self.ui.dialog.as_mut() {
                    d.menu = None;
                    d.menu_pos = None;
                }
            }

            // ----------------------------------------------------- settings
            A::SetField(i, x) => {
                if let Some(l) = &self.layout {
                    self.ui.focus_settings_field(l, i, x, self.scale);
                }
                self.ui.settings_form.saved = false;
                self.ui.poke_caret();
            }
            A::SetSave => self.save_settings(),
            A::SetTest => self.test_notification(),
            A::SetAutostart => self.toggle_autostart(),
            A::SetOpenDir => self.open_data_dir(),
            A::SetBackup => self.export_backup(),
            A::SetRestore => self.import_backup(),
            A::ToastDismiss => self.ui.toast = None,
        }
        self.redraw();
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let dark = self.resolve_dark(event_loop);
        self.ui.set_dark(dark);
        let start_minimized = std::env::args().any(|a| a == "--minimized");
        let mut attrs = Window::default_attributes()
            .with_title("Remind")
            .with_inner_size(LogicalSize::new(980.0, 660.0))
            .with_min_inner_size(LogicalSize::new(720.0, 480.0))
            .with_visible(!start_minimized);
        // `system` leaves the preference unset so winit delivers ThemeChanged;
        // an explicit config value forces the native frame either way.
        if self.cfg.theme != "system" {
            attrs = attrs.with_theme(Some(if dark {
                winit::window::Theme::Dark
            } else {
                winit::window::Theme::Light
            }));
        }
        let window = match event_loop.create_window(attrs) {
            Ok(w) => Rc::new(w),
            Err(e) => {
                log::error!("cannot create window: {e}");
                event_loop.exit();
                return;
            }
        };
        let context = match softbuffer::Context::new(window.clone()) {
            Ok(c) => c,
            Err(e) => {
                log::error!("cannot create rendering context: {e}");
                event_loop.exit();
                return;
            }
        };
        let surface = match softbuffer::Surface::new(&context, window.clone()) {
            Ok(s) => s,
            Err(e) => {
                log::error!("cannot create rendering surface: {e}");
                event_loop.exit();
                return;
            }
        };

        if let Some(icon) = window_icon() {
            window.set_window_icon(Some(icon));
        }

        // The tray needs the window icon, so it is installed after `set_window_icon`.
        let hwnd = window
            .window_handle()
            .ok()
            .and_then(|h| match h.as_raw() {
                winit::raw_window_handle::RawWindowHandle::Win32(w) => Some(w.hwnd.get()),
                _ => None,
            })
            .unwrap_or(0);
        let tray_ok = hwnd != 0 && tray::install(hwnd);
        if !tray_ok {
            log::warn!("tray unavailable, close will quit");
            // Never start invisible without a way to bring the window back.
            window.set_visible(true);
        }

        self.scale = self.effective_scale(&window);
        self.window = Some(window.clone());
        self.context = Some(context);
        self.surface = Some(surface);
        window.request_redraw();
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let is_main = self.window.as_ref().is_some_and(|w| w.id() == id);
        if !is_main {
            self.toast_event(id, event);
            return;
        }
        match event {
            WindowEvent::CloseRequested => {
                if tray::enabled() {
                    if let Some(w) = &self.window {
                        w.set_visible(false);
                    }
                } else {
                    event_loop.exit();
                }
            }
            WindowEvent::RedrawRequested => self.render(),
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                self.redraw();
            }
            WindowEvent::ModifiersChanged(mods) => {
                self.mods = mods.state();
            }
            WindowEvent::CursorMoved { position, .. } => {
                let next = (
                    position.x as f32 / self.scale,
                    position.y as f32 / self.scale,
                );
                if (next.0 - self.cursor.0).abs() > 0.01 || (next.1 - self.cursor.1).abs() > 0.01 {
                    self.cursor = next;
                    self.redraw();
                }
            }
            WindowEvent::CursorLeft { .. } => {
                self.cursor = (-1.0, -1.0);
                self.redraw();
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } => {
                self.click();
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let (dy, smooth) = match delta {
                    MouseScrollDelta::LineDelta(_, y) => (-y * 100.0, true),
                    MouseScrollDelta::PixelDelta(p) => (-p.y as f32, false),
                };
                self.wheel(dy, smooth);
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state != ElementState::Pressed {
                    return;
                }
                let Some(key) = translate_key(&event.logical_key) else {
                    return;
                };
                let shift = self.mods.shift_key();
                self.key(key, shift);
            }
            WindowEvent::ThemeChanged(theme) => {
                // Only delivered while the window preference is unset, i.e.
                // `theme = "system"`.
                let dark = matches!(theme, winit::window::Theme::Dark);
                if self.cfg.theme == "system" && dark != self.ui.theme.dark {
                    self.ui.set_dark(dark);
                    for t in &self.toasts {
                        t.window.request_redraw();
                    }
                    self.redraw();
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let start = Instant::now();
        let mut dirty = false;

        // Tray requests arrive on the window proc; apply them through winit so
        // its visibility state stays in sync.
        if tray::take_hide() {
            if let Some(w) = &self.window {
                w.set_visible(false);
            }
        }
        if tray::take_show() {
            if let Some(w) = &self.window {
                w.set_visible(true);
                w.set_minimized(false);
                w.focus_window();
                w.request_redraw();
            }
            dirty = true;
        }
        if tray::take_quit() {
            tray::remove();
            event_loop.exit();
            return;
        }
        if let Some(minutes) = tray::take_pause() {
            self.set_pause(minutes, start);
            dirty = true;
        }
        // A fresh TaskbarCreated request attempts immediately; a failed
        // attempt retries every 2s until the shell accepts the icon again.
        let tray_retry_due = tray::take_readd() || self.tray_retry_at.is_some_and(|t| start >= t);
        if tray_retry_due {
            if tray::reinstall() {
                self.tray_retry_at = None;
            } else {
                log::warn!("tray reinstall failed; will retry");
                self.tray_retry_at = Some(start + Duration::from_secs(2));
            }
        }

        if self.last_poll.elapsed() >= POLL {
            self.last_poll = start;
            let changed = self.reload();
            // Countdowns tick once a second, but only paint when visible;
            // a hidden window repaints on its next show anyway.
            let visible = self
                .window
                .as_ref()
                .is_some_and(|w| w.is_visible().unwrap_or(false));
            if changed || visible {
                dirty = true;
            }
        }

        if self
            .ui
            .toast
            .as_ref()
            .is_some_and(|(_, at)| at.elapsed() >= Duration::from_secs(7))
        {
            self.ui.toast = None;
            dirty = true;
        }
        if let Some(d) = &mut self.ui.dialog {
            if d.armed
                && d.armed_at
                    .is_some_and(|t| t.elapsed() >= Duration::from_secs(3))
            {
                d.armed = false;
                dirty = true;
            }
        }
        if self.ui.bulk_armed
            && (self.ui.selected.is_empty()
                || self
                    .ui
                    .bulk_armed_at
                    .is_some_and(|t| t.elapsed() >= Duration::from_secs(3)))
        {
            self.ui.bulk_armed = false;
            self.ui.bulk_armed_at = None;
            dirty = true;
        }
        if self.ui.settings_form.saved
            && self
                .ui
                .settings_form
                .saved_at
                .is_some_and(|t| t.elapsed() >= Duration::from_millis(1800))
        {
            self.ui.settings_form.saved = false;
            dirty = true;
        }

        let poll = Duration::from_secs(self.cfg.poll_secs.max(1));
        // Quiet hours / tray pause: hold all firings. Due reminders stay
        // unfired and fire on the first tick after the hold ends (repeats
        // skip forward via complete(), as after sleep).
        let held = self.paused_until.is_some_and(|t| t > start)
            || self.cfg.in_quiet_hours(Local::now().time());
        // Pause expired on its own: flip the header button back.
        if self.ui.paused && !self.paused_until.is_some_and(|t| t > start) {
            self.ui.paused = false;
            dirty = true;
        }
        // Normal gate: poll elapsed since the last successful tick. After a
        // failure `last_tick` stays behind (so no reminder is skipped), so
        // the normal gate would stay open on every wakeup; retries instead
        // use the attempt gate, spacing them by `poll` as well.
        let tick_due = !held && !self.tick_failed && self.last_tick.elapsed() >= poll;
        let tick_retry_due = !held && self.tick_failed && self.last_tick_attempt.elapsed() >= poll;
        if tick_due || tick_retry_due {
            self.last_tick_attempt = start;
            let now = Local::now();
            if let Some(store) = &self.store {
                match crate::daemon::tick(store, &*self.notifier, now) {
                    Ok(n) => {
                        self.last_tick = start;
                        self.tick_failed = false;
                        if n > 0 {
                            self.reload();
                            dirty = true;
                        }
                    }
                    // Leave last_tick alone so the next spaced cycle retries
                    // instead of losing this tick's reminders.
                    Err(e) => {
                        self.tick_failed = true;
                        log::warn!("tick failed: {e:#}")
                    }
                }
            } else {
                self.last_tick = start;
                self.tick_failed = false;
            }
        }

        // Auto-dismiss popups past the configured timeout, then drop
        // finished closing popups before draining so freed slots can be
        // reused in this same cycle.
        if self.cfg.notification_timeout_secs > 0 {
            let timeout = Duration::from_secs(self.cfg.notification_timeout_secs as u64);
            for i in 0..self.toasts.len() {
                // Hovering a popup defers its auto-dismiss until unhovered.
                let expired = self.toasts[i].closing.is_none()
                    && self.toasts[i].hover.is_none()
                    && self.toasts[i].created.elapsed() >= timeout;
                if expired {
                    self.begin_toast_close(i);
                }
            }
        }
        self.toasts
            .retain(|t| t.closing.is_none_or(|c| c.elapsed() < TOAST_OUT));

        // The notifier only queues: windows are created here, on the loop.
        self.drain_toasts(event_loop);

        let intro_active = |t: &ToastWin| {
            t.closing.is_none() && t.created.elapsed() < TOAST_IN + Duration::from_millis(20)
        };
        let outro_active = |t: &ToastWin| t.closing.is_some_and(|c| c.elapsed() < TOAST_OUT);
        let animating = self
            .toasts
            .iter()
            .any(|t| intro_active(t) || outro_active(t));
        if animating {
            for t in &self.toasts {
                if intro_active(t) || outro_active(t) {
                    t.window.request_redraw();
                }
            }
        }

        // Smooth scrolling: ease the displayed offsets toward the wheel
        // targets. `wheel()` resets the clock, so the first step after a
        // notch is small no matter how long the loop was idle before it.
        let scroll_dt = start.duration_since(self.last_scroll_anim);
        self.last_scroll_anim = start;
        let scrolling = self.ui.animate_scrolls(scroll_dt);
        if scrolling {
            dirty = true;
        }

        let editing = self.ui.editing();
        let blink_due = editing && self.ui.caret_needs_paint();
        if dirty || blink_due {
            self.redraw();
        }
        let wait = if animating || scrolling {
            Duration::from_millis(16)
        } else if editing {
            self.ui.caret_wait().min(POLL)
        } else {
            POLL
        };
        event_loop.set_control_flow(ControlFlow::WaitUntil(start + wait));
    }
}

/// CSS `ease-out` = `cubic-bezier(0, 0, 0.58, 1)`.
fn ease_out(p: f32) -> f32 {
    let x = p.clamp(0.0, 1.0);
    let mut lo = 0.0f32;
    let mut hi = 1.0f32;
    for _ in 0..18 {
        let mid = (lo + hi) * 0.5;
        if bezier_axis(mid, 0.0, 0.58) < x {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    bezier_axis((lo + hi) * 0.5, 0.0, 1.0)
}

fn bezier_axis(t: f32, p1: f32, p2: f32) -> f32 {
    let u = 1.0 - t;
    3.0 * u * u * t * p1 + 3.0 * u * t * t * p2 + t * t * t
}

fn translate_key(key: &WinitKey) -> Option<ui::Key> {
    match key {
        WinitKey::Named(named) => Some(match named {
            NamedKey::Escape => ui::Key::Escape,
            NamedKey::Enter => ui::Key::Enter,
            NamedKey::Tab => ui::Key::Tab,
            NamedKey::Backspace => ui::Key::Backspace,
            NamedKey::Delete => ui::Key::Delete,
            NamedKey::ArrowLeft => ui::Key::Left,
            NamedKey::ArrowRight => ui::Key::Right,
            NamedKey::ArrowUp => ui::Key::Up,
            NamedKey::ArrowDown => ui::Key::Down,
            NamedKey::Home => ui::Key::Home,
            NamedKey::End => ui::Key::End,
            NamedKey::Space => ui::Key::Char(' '),
            _ => return None,
        }),
        WinitKey::Character(s) => Some(ui::Key::Char(s.chars().next()?)),
        _ => None,
    }
}

/// `HKCU\...\Run` is what the Tauri autolaunch plugin uses on Windows, so the
/// native build reads and writes the same place.
fn autostart_enabled() -> bool {
    std::process::Command::new("reg")
        .args(["query", RUN_KEY, "/v", RUN_NAME])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn set_autostart(on: bool) -> anyhow::Result<()> {
    let status = if on {
        let exe = std::env::current_exe()?;
        let value = format!("\"{}\" --minimized", exe.display());
        std::process::Command::new("reg")
            .args([
                "add", RUN_KEY, "/v", RUN_NAME, "/t", "REG_SZ", "/d", &value, "/f",
            ])
            .status()?
    } else {
        // Deleting a value that is not there exits 1; that is fine.
        let _ = std::process::Command::new("reg")
            .args(["delete", RUN_KEY, "/v", RUN_NAME, "/f"])
            .status();
        return Ok(());
    };
    if !status.success() {
        bail!("could not update the login item");
    }
    Ok(())
}

/// The app icon, straight from the brand mark.
fn window_icon() -> Option<Icon> {
    let pixmap = tiny_skia::Pixmap::decode_png(include_bytes!("../assets/logo.png")).ok()?;
    let mut rgba = Vec::with_capacity((pixmap.width() * pixmap.height() * 4) as usize);
    for px in pixmap.pixels() {
        let c = px.demultiply();
        rgba.extend_from_slice(&[c.red(), c.green(), c.blue(), c.alpha()]);
    }
    Icon::from_rgba(rgba, pixmap.width(), pixmap.height()).ok()
}

/// A windows-subsystem binary has no console, so warnings and errors go to a
/// log file next to the reminder store instead of stderr.
fn init_log(level: &str) {
    let mut builder =
        env_logger::Builder::from_env(env_logger::Env::default().default_filter_or(level));
    if let Ok(store_path) = crate::store::default_data_path() {
        if let Some(dir) = store_path.parent() {
            let _ = std::fs::create_dir_all(dir);
            if let Ok(file) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(dir.join("remind.log"))
            {
                builder.target(env_logger::Target::Pipe(Box::new(file)));
            }
        }
    }
    let _ = builder.try_init();
}

// Single-instance guard: a named mutex held for the process lifetime.
// A second launch exits quietly instead of opening a duplicate window
// and tray icon.
#[link(name = "kernel32")]
extern "system" {
    fn CreateMutexW(
        attributes: *const std::ffi::c_void,
        initial_owner: i32,
        name: *const u16,
    ) -> isize;
    fn GetLastError() -> u32;
    fn CloseHandle(handle: isize) -> i32;
}

const ERROR_ALREADY_EXISTS: u32 = 183;

fn claim_single_instance() -> Option<isize> {
    let name: Vec<u16> = "RemindSingleInstance\0".encode_utf16().collect();
    let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    if handle == 0 {
        // Could not create the mutex: run anyway rather than refusing to start.
        return None;
    }
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        unsafe {
            CloseHandle(handle);
        }
        return None;
    }
    Some(handle)
}

/// Offscreen screenshot harness: `REMIND_SHOTS=<dir>` renders seeded
/// screens (dark/light, dashboard/settings/dialog) to PNGs and exits
/// before the event loop, so redesign steps can be diffed visually
/// without driving the real window.
fn render_shots(dir: &std::path::Path) {
    use chrono::Timelike;
    let _ = std::fs::create_dir_all(dir);
    let now = Local::now().with_nanosecond(0).unwrap_or_else(Local::now);
    let mk = |id: u64, msg: &str, due: DateTime<Local>, tags: &[&str]| Reminder {
        id,
        message: msg.into(),
        due,
        repeat_secs: None,
        fired: false,
        created: Some(now - ChronoDuration::days(2)),
        tags: tags.iter().map(|t| t.to_string()).collect(),
        snoozed_count: 0,
        description: "Quarterly report draft needs review before Friday's standup.".into(),
        repeat_days: Vec::new(),
        repeat_month_day: None,
        sound: "chimes".into(),
        snooze_secs: 600,
    };
    let mut weekly = mk(
        4,
        "Water the plants",
        now + ChronoDuration::days(3),
        &["home"],
    );
    weekly.repeat_days = vec![1, 4];
    let mut monthly = mk(
        5,
        "Pay rent",
        now + ChronoDuration::days(9),
        &["money", "home"],
    );
    monthly.repeat_month_day = Some(now.day() as u8);
    let seeded = vec![
        mk(
            1,
            "Call the dentist",
            now - ChronoDuration::hours(2),
            &["health"],
        ),
        mk(
            2,
            "Submit the report",
            now + ChronoDuration::hours(3),
            &["work"],
        ),
        mk(
            3,
            "Buy train tickets",
            now + ChronoDuration::hours(26),
            &["travel"],
        ),
        weekly,
        monthly,
    ];
    let shot = |ui: &mut ui::Ui, name: &str| {
        let layout = ui.layout(980.0, 660.0, 1.0, now);
        if let Some(mut canvas) = Canvas::new(980, 660, 1.0) {
            ui.draw(&mut canvas, &layout, now);
            let _ = canvas.pixmap.save_png(dir.join(name));
            eprintln!("shot {name}");
        }
    };
    for (dark, suffix) in [(true, "dark"), (false, "light")] {
        let mut ui = ui::Ui::new(dark);
        ui.reminders = seeded.clone();
        shot(&mut ui, &format!("dashboard-{suffix}.png"));
    }
    let mut ui = ui::Ui::new(true);
    shot(&mut ui, "dashboard-empty.png");
    let mut ui = ui::Ui::new(true);
    ui.reminders = seeded.clone();
    ui.view_settings = true;
    shot(&mut ui, "settings-dark.png");
    let mut ui = ui::Ui::new(true);
    ui.reminders = seeded.clone();
    let mut dlg = ui::Dialog::new_now(now, 600);
    dlg.focus = Some(0);
    ui.dialog = Some(dlg);
    shot(&mut ui, "dialog-new-dark.png");
    let mut ui = ui::Ui::new(true);
    ui.reminders = seeded.clone();
    let mut dlg = ui::Dialog::from_reminder(&seeded[1]);
    dlg.menu = Some(0);
    dlg.menu_pos = Some(dlg.sound);
    ui.dialog = Some(dlg);
    // Simulate the scrolled-to-anchor state a real menu open produces.
    ui.dialog_scroll.offset = 10000.0;
    ui.dialog_scroll.target = 10000.0;
    shot(&mut ui, "dialog-menu-dark.png");
    let mut ui = ui::Ui::new(true);
    ui.reminders = seeded.clone();
    let mut dlg = ui::Dialog::from_reminder(&seeded[1]);
    dlg.cal_open = true;
    ui.dialog = Some(dlg);
    shot(&mut ui, "dialog-calendar-dark.png");
}

fn main() {
    if let Some(dir) = std::env::var_os("REMIND_SHOTS") {
        render_shots(std::path::Path::new(&dir));
        return;
    }
    let Some(instance_handle) = claim_single_instance() else {
        // Another instance is already running (or mutex creation failed
        // and returned a handle we closed above). Exit quietly.
        eprintln!("Remind is already running");
        return;
    };
    let event_loop = EventLoop::new().expect("event loop");
    event_loop.set_control_flow(ControlFlow::Wait);
    let mut app = App::new();
    if let Err(e) = event_loop.run_app(&mut app) {
        log::error!("event loop failed: {e}");
    }
    unsafe {
        CloseHandle(instance_handle);
    }
}
