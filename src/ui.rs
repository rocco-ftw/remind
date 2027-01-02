//! Dashboard screen, laid out from the same numbers as `app/src/styles.css`.
//!
//! The web app is a 244px sidebar plus a fluid main column whose content is
//! capped at 1100px. Every constant below is copied from the stylesheet; the
//! layout is computed in logical pixels so a screenshot diff at DPR 1 lines up
//! with the Tauri window pixel for pixel.
//!
//! The stylesheet has three breakpoints that matter here: `max-width: 1180px`
//! (compact stat tiles), `max-width: 1100px` (compact page head, 36px h1) and
//! `max-width: 760px` (stacked shell). Chrome rounds box edges to whole device
//! pixels when it paints borders, so the helpers below snap the same way.

use std::collections::HashSet;

use crate::model::Reminder;
use chrono::{DateTime, Datelike, Local, NaiveDate, NaiveTime, TimeZone, Timelike};
use cosmic_text::{Family, Weight};
use tiny_skia::{Color, PathBuilder, Pixmap};

use crate::gfx::{Canvas, R};
use crate::icons;
use crate::text::{TextStyle, TextSystem, SANS_NAME, SERIF_NAME};
use crate::theme::{rgb, rgba, Theme};

pub const SIDEBAR: f32 = 244.0;
/// Height of the sidebar when it collapses into a top bar (`max-width: 760px`).
pub const STACK_TOP: f32 = 57.0;

/// Chrome's `::-webkit-calendar-picker-indicator` glyph for a date input on a
/// dark page: a 13x13 alpha mask sampled from the reference at 1x. The UA
/// renders its 16px asset scaled down, so the source is a soft 1px stroke.
const DATE_PICKER: [[u8; 13]; 13] = [
    [1, 1, 1, 64, 64, 64, 63, 64, 64, 64, 1, 1, 1],
    [1, 127, 192, 127, 127, 127, 127, 127, 127, 127, 127, 127, 1],
    [0, 127, 0, 1, 0, 1, 0, 1, 0, 1, 0, 192, 0],
    [
        64, 255, 192, 192, 192, 192, 192, 192, 192, 192, 192, 255, 64,
    ],
    [63, 127, 0, 1, 0, 1, 0, 1, 0, 1, 0, 192, 63],
    [64, 127, 1, 64, 1, 1, 64, 1, 64, 1, 1, 192, 64],
    [63, 127, 0, 127, 191, 64, 255, 64, 191, 127, 0, 192, 63],
    [64, 127, 1, 1, 64, 1, 64, 1, 1, 64, 1, 192, 64],
    [63, 127, 0, 127, 127, 1, 191, 64, 0, 1, 0, 192, 63],
    [64, 127, 1, 127, 127, 64, 127, 1, 1, 1, 1, 192, 64],
    [0, 191, 0, 0, 0, 0, 0, 0, 0, 0, 0, 191, 0],
    [1, 127, 192, 192, 192, 192, 192, 192, 192, 192, 192, 127, 1],
    [0, 1, 0, 64, 63, 64, 63, 63, 63, 64, 0, 1, 0],
];

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        _ => 30,
    }
}

fn month_label(year: i32, month: u32) -> String {
    NaiveDate::from_ymd_opt(year, month, 1)
        .map(|d| d.format("%B %Y").to_string())
        .unwrap_or_default()
}

fn first_sunday_index(year: i32, month: u32) -> u32 {
    NaiveDate::from_ymd_opt(year, month, 1)
        .map(|d| d.weekday().num_days_from_sunday())
        .unwrap_or(0)
}

pub(crate) fn shift_month(year: i32, month: u32, delta: i32) -> (i32, u32) {
    let idx = year * 12 + month as i32 - 1 + delta;
    (idx.div_euclid(12), idx.rem_euclid(12) as u32 + 1)
}

/// Accepts both the ISO value the date input stores and the `mm/dd/yyyy`
/// form Chrome shows.
pub(crate) fn parse_date(s: &str) -> Option<NaiveDate> {
    let s = s.trim();
    NaiveDate::parse_from_str(s, "%Y-%m-%d")
        .or_else(|_| NaiveDate::parse_from_str(s, "%m/%d/%Y"))
        .ok()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Upcoming,
    Today,
    Done,
    All,
}

impl Tab {
    pub const ALL: [Tab; 4] = [Tab::Upcoming, Tab::Today, Tab::Done, Tab::All];
    pub fn label(self) -> &'static str {
        match self {
            Tab::Upcoming => "Upcoming",
            Tab::Today => "Today",
            Tab::Done => "Done",
            Tab::All => "All",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Key {
    Char(char),
    Backspace,
    Delete,
    Left,
    Right,
    Home,
    End,
    Up,
    Down,
    Tab,
    Enter,
    Escape,
    /// Ctrl+A
    SelectAll,
    /// Ctrl+C
    Copy,
    /// Ctrl+X
    Cut,
    /// Ctrl+V (text supplied by the caller through the clipboard reader)
    Paste,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mini {
    Plus10m,
    Plus1h,
    Tomorrow,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Action {
    Brand,
    Dashboard,
    Settings,
    /// Click x in the search field, for caret placement.
    Search(f32),
    Test,
    /// Toggle the tray-style reminder pause from the dashboard header.
    TogglePause,
    New,
    Tab(Tab),
    Fold,
    Tag(String),
    ClearTag,
    CardToggle(u64),
    CardSnooze(u64),
    CardDone(u64),
    CardEdit(u64),
    CardDuplicate(u64),
    CardRemove(u64),
    CardMini(u64, Mini),

    // Bulk bar
    BulkDone,
    BulkSnooze,
    BulkDelete,
    BulkClear,

    // Reminder dialog
    DlgClose,
    DlgSave,
    DlgDelete,
    DlgPlay,
    DlgHourUp,
    DlgHourDown,
    DlgMinUp,
    DlgMinDown,
    DlgAmPm,
    DlgRepeat,
    /// Repeat mode pills: false = weekly days, true = monthly.
    DlgMode(bool),
    DlgDay(u8),
    DlgSound,
    DlgSnooze,
    /// Dialog field index plus click point, for caret placement.
    DlgField(usize, f32, f32),
    DlgNext,
    DlgMenu(u8),
    DlgMenuClose,
    DlgCalendar,
    DlgCalPrev,
    DlgCalNext,
    DlgCalDay(u32),
    DlgCalToday,
    DlgCalClear,
    DlgCalClose,

    // Settings form
    /// Settings field index plus click x, for caret placement.
    SetField(usize, f32),
    SetSave,
    SetTest,
    SetAutostart,
    SetOpenDir,
    SetBackup,
    SetRestore,

    ToastDismiss,
}

impl Action {
    /// True when the pointer is over a spot where a click starts text entry, so
    /// the OS should show the text I-beam instead of the hand/arrow.
    pub fn is_text_input(&self) -> bool {
        matches!(
            self,
            Action::Search(_) | Action::DlgField(..) | Action::SetField(..)
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Status {
    Upcoming,
    Overdue,
    Done,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CardAction {
    Snooze,
    Done,
    Edit,
    Duplicate,
    Remove,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ChipKind {
    Pill,
    Calendar,
    Repeat,
    Sound,
    Tag,
}

#[derive(Clone, Debug)]
struct Chip {
    rect: R,
    kind: ChipKind,
    text: String,
    hot: bool,
}

#[derive(Clone, Debug)]
pub struct Card {
    pub id: u64,
    rect: R,
    check: R,
    title: R,
    title_text: String,
    actions: R,
    action_rects: Vec<(CardAction, R)>,
    chips: Vec<Chip>,
    nums: Option<R>,
    cells: Vec<R>,
    inner: Option<R>,
    desc_rect: Option<R>,
    desc: String,
    desc_none: bool,
    minis: Vec<(Mini, R)>,
    status: Status,
    overdue: bool,
    done: bool,
    selected: bool,
    time: String,
    countdown: String,
    snoozed: String,
}

impl Card {
    fn shift(&mut self, dx: f32, dy: f32) {
        fn s(r: &mut R, dx: f32, dy: f32) {
            r.x += dx;
            r.y += dy;
        }
        s(&mut self.rect, dx, dy);
        s(&mut self.check, dx, dy);
        s(&mut self.title, dx, dy);
        s(&mut self.actions, dx, dy);
        for (_, r) in &mut self.action_rects {
            s(r, dx, dy);
        }
        for chip in &mut self.chips {
            s(&mut chip.rect, dx, dy);
        }
        if let Some(r) = &mut self.nums {
            s(r, dx, dy);
        }
        for r in &mut self.cells {
            s(r, dx, dy);
        }
        if let Some(r) = &mut self.inner {
            s(r, dx, dy);
        }
        if let Some(r) = &mut self.desc_rect {
            s(r, dx, dy);
        }
        for (_, r) in &mut self.minis {
            s(r, dx, dy);
        }
    }
}

fn ui_action(id: u64, a: CardAction) -> Action {
    match a {
        CardAction::Snooze => Action::CardSnooze(id),
        CardAction::Done => Action::CardDone(id),
        CardAction::Edit => Action::CardEdit(id),
        CardAction::Duplicate => Action::CardDuplicate(id),
        CardAction::Remove => Action::CardRemove(id),
    }
}

// ------------------------------------------------------------- text fields

/// A single-line edit buffer with a caret, mirroring how the web inputs
/// behave for the keys the app actually uses.
#[derive(Clone, Debug, Default)]
pub struct Input {
    pub text: String,
    /// Caret position in characters, not bytes.
    pub caret: usize,
    /// Selection anchor in characters; `None` = no selection.
    /// The selection spans `anchor..caret` (either direction).
    pub anchor: Option<usize>,
}

impl Input {
    pub fn new(text: impl Into<String>) -> Input {
        let text = text.into();
        let caret = text.chars().count();
        Input {
            text,
            caret,
            anchor: None,
        }
    }

    fn byte_at(&self, ch: usize) -> usize {
        self.text
            .char_indices()
            .nth(ch)
            .map_or(self.text.len(), |(i, _)| i)
    }

    /// Selected range as (start, end) char indices, if any.
    pub fn selection(&self) -> Option<(usize, usize)> {
        let a = self.anchor?;
        if a == self.caret {
            None
        } else {
            Some((a.min(self.caret), a.max(self.caret)))
        }
    }

    pub fn select_all(&mut self) {
        self.anchor = Some(0);
        self.caret = self.text.chars().count();
    }

    /// Removes the selection, leaving the caret at its start.
    fn delete_selection(&mut self) -> bool {
        let Some((s, e)) = self.selection() else {
            return false;
        };
        let (bs, be) = (self.byte_at(s), self.byte_at(e));
        self.text.replace_range(bs..be, "");
        self.caret = s;
        self.anchor = None;
        true
    }

    pub fn selected_text(&self) -> String {
        match self.selection() {
            Some((s, e)) => self.text[self.byte_at(s)..self.byte_at(e)].to_string(),
            None => String::new(),
        }
    }

    pub fn insert(&mut self, ch: char) {
        self.delete_selection();
        let at = self.byte_at(self.caret);
        self.text.insert(at, ch);
        self.caret += 1;
        self.anchor = None;
    }

    pub fn insert_str(&mut self, s: &str) {
        self.delete_selection();
        let at = self.byte_at(self.caret);
        self.text.insert_str(at, s);
        self.caret += s.chars().count();
        self.anchor = None;
    }

    pub fn backspace(&mut self) {
        if self.delete_selection() {
            return;
        }
        if self.caret == 0 {
            return;
        }
        let at = self.byte_at(self.caret - 1);
        self.text.remove(at);
        self.caret -= 1;
        self.anchor = None;
    }

    pub fn delete(&mut self) {
        if self.delete_selection() {
            return;
        }
        if self.caret >= self.text.chars().count() {
            return;
        }
        let at = self.byte_at(self.caret);
        self.text.remove(at);
        self.anchor = None;
    }

    pub fn left(&mut self) {
        if self.anchor.is_some() {
            if let Some((s, _)) = self.selection() {
                self.caret = s;
            }
            self.anchor = None;
            return;
        }
        self.caret = self.caret.saturating_sub(1);
    }
    pub fn right(&mut self) {
        if self.anchor.is_some() {
            if let Some((_, e)) = self.selection() {
                self.caret = e;
            }
            self.anchor = None;
            return;
        }
        self.caret = (self.caret + 1).min(self.text.chars().count());
    }
    pub fn home(&mut self) {
        self.caret = 0;
        self.anchor = None;
    }
    pub fn end(&mut self) {
        self.caret = self.text.chars().count();
        self.anchor = None;
    }
}

/// Clipboard access for `edit_input` (Ctrl+C/X/V), supplied by the caller.
pub struct Clipboard<'a> {
    pub get: &'a mut dyn FnMut() -> Option<String>,
    pub set: &'a mut dyn FnMut(&str),
}

/// What a paste into this field is allowed to contain.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PasteKind {
    /// Single-line text: control chars become spaces.
    Line,
    /// Multiline text (description): newlines kept, other controls dropped.
    Text,
    /// Digits only (poll interval).
    Digits,
    /// Digits and ':' (time fields).
    Time,
    /// Digits, '-' and '/' (date field).
    Date,
}

fn sanitize_paste(s: &str, kind: PasteKind) -> String {
    match kind {
        PasteKind::Line => s
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect(),
        PasteKind::Text => s
            .chars()
            .filter(|c| !c.is_control() || *c == '\n')
            .collect(),
        PasteKind::Digits => s.chars().filter(|c| c.is_ascii_digit()).collect(),
        PasteKind::Time => s
            .chars()
            .filter(|c| c.is_ascii_digit() || *c == ':')
            .collect(),
        PasteKind::Date => s
            .chars()
            .filter(|c| c.is_ascii_digit() || *c == '-' || *c == '/')
            .collect(),
    }
}

/// Applies one editing key to a buffer. Returns false for keys it ignores.
/// `paste_kind` sanitizes clipboard text so a paste cannot inject
/// newlines/tabs into single-line fields or non-digits into numeric ones.
fn edit_input(input: &mut Input, key: Key, clip: &mut Clipboard, paste_kind: PasteKind) -> bool {
    match key {
        Key::Char(c) if !c.is_control() => input.insert(c),
        Key::Backspace => input.backspace(),
        Key::Delete => input.delete(),
        Key::Left => input.left(),
        Key::Right => input.right(),
        Key::Home => input.home(),
        Key::End => input.end(),
        Key::SelectAll => input.select_all(),
        Key::Copy => {
            let s = input.selected_text();
            if !s.is_empty() {
                (clip.set)(&s);
            }
        }
        Key::Cut => {
            let s = input.selected_text();
            if !s.is_empty() {
                (clip.set)(&s);
                input.backspace();
            }
        }
        Key::Paste => {
            if let Some(s) = (clip.get)() {
                input.insert_str(&sanitize_paste(&s, paste_kind));
            }
        }
        _ => return false,
    }
    true
}

pub const SOUNDS: [(&str, &str); 5] = [
    ("chimes", "Chimes"),
    ("bell", "Bell"),
    ("pulse", "Pulse"),
    ("digital", "Digital"),
    ("silent", "Silent"),
];

// The keys above must stay in step with the validated list in `model`
// (byte-wise compare: `&str` equality isn't usable in const context).
const _: () = {
    let mut i = 0;
    while i < SOUNDS.len() {
        let (a, b) = (SOUNDS[i].0.as_bytes(), crate::model::SOUNDS[i].as_bytes());
        assert!(a.len() == b.len());
        let mut j = 0;
        while j < a.len() {
            assert!(a[j] == b[j]);
            j += 1;
        }
        i += 1;
    }
};

pub const SNOOZES: [(i64, &str); 5] = [
    (300, "5 minutes"),
    (600, "10 minutes"),
    (900, "15 minutes"),
    (1800, "30 minutes"),
    (3600, "1 hour"),
];

const DAY_SHORT: [&str; 7] = ["Su", "M", "Tu", "We", "Th", "Fr", "Sa"];

/// State of the `<dialog>` from `ReminderDialog.vue`.
#[derive(Clone, Debug)]
pub struct Dialog {
    pub editing: Option<u64>,
    pub title: Input,
    pub desc: Input,
    pub date: Input,
    pub tags: Input,
    pub hour: u32,
    pub minute: u32,
    pub pm: bool,
    pub repeat: bool,
    /// Monthly repeat (on the picked date's day-of-month) instead of weekly.
    pub monthly: bool,
    pub days: [bool; 7],
    pub sound: usize,
    pub snooze: usize,
    /// 0 title, 1 description, 2 date, 3 tags.
    pub focus: Option<usize>,
    pub armed: bool,
    /// When the delete button was armed, for the 3s auto-disarm.
    pub armed_at: Option<std::time::Instant>,
    /// Repeat interval carried over from a CLI-created reminder.
    pub kept: Option<i64>,
    /// Which select popup is open: 0 sound, 1 snooze.
    pub menu: Option<usize>,
    /// Highlighted row while a menu is open (APG select-only:
    /// arrows move this only; the value commits on Enter/click).
    pub menu_pos: Option<usize>,
    /// Chosen custom sound file path (menu index 5), as `custom:<path>` value part.
    pub custom_sound: Option<String>,
    /// Calendar picker shown under the date field.
    pub cal_open: bool,
    /// Month (1-12) and year the calendar is showing.
    pub cal_month: u32,
    pub cal_year: i32,
}

impl Dialog {
    /// `fill()` for a new reminder: now + 5 min, rounded up to 5.
    pub fn new_now(now: DateTime<Local>, snooze_secs: i64) -> Dialog {
        let base = now + chrono::Duration::minutes(5);
        let stamp = base.timestamp();
        let rounded = ((stamp as f64 / 300.0).ceil() as i64) * 300;
        let at = Local.timestamp_opt(rounded, 0).single().unwrap_or(base);
        let h24 = at.hour();
        let snooze = SNOOZES
            .iter()
            .position(|(v, _)| *v == snooze_secs)
            .unwrap_or(1);
        Dialog {
            editing: None,
            title: Input::default(),
            desc: Input::default(),
            date: Input::default(),
            tags: Input::default(),
            hour: h24 % 12,
            minute: at.minute(),
            pm: h24 >= 12,
            repeat: false,
            monthly: false,
            days: [true; 7],
            sound: 0,
            snooze,
            focus: Some(0),
            armed: false,
            armed_at: None,
            kept: None,
            menu: None,
            menu_pos: None,
            custom_sound: None,
            cal_open: false,
            cal_month: at.month(),
            cal_year: at.year(),
        }
        .normalized()
    }

    pub fn from_reminder(r: &Reminder) -> Dialog {
        let h24 = r.due.hour();
        let days = {
            let mut d = [false; 7];
            for day in &r.repeat_days {
                if let Some(slot) = d.get_mut(*day as usize) {
                    *slot = true;
                }
            }
            if r.repeat_days.is_empty() {
                d = [true; 7];
            }
            d
        };
        Dialog {
            editing: Some(r.id),
            title: Input::new(r.message.clone()),
            desc: Input::new(r.description.clone()),
            date: Input::new(r.due.format("%m/%d/%Y").to_string()),
            tags: Input::new(r.tags.join(", ")),
            hour: h24 % 12,
            minute: r.due.minute(),
            pm: h24 >= 12,
            repeat: !r.repeat_days.is_empty() || r.repeat_month_day.is_some(),
            monthly: r.repeat_month_day.is_some(),
            days,
            sound: if r.sound.starts_with("custom:") {
                SOUNDS.len()
            } else {
                SOUNDS.iter().position(|(k, _)| *k == r.sound).unwrap_or(0)
            },
            custom_sound: r.sound.strip_prefix("custom:").map(|p| p.to_string()),
            snooze: SNOOZES
                .iter()
                .position(|(v, _)| *v == r.snooze_secs)
                .unwrap_or(1),
            focus: Some(0),
            armed: false,
            armed_at: None,
            kept: if r.repeat_days.is_empty() && r.repeat_month_day.is_none() {
                r.repeat_secs
            } else {
                None
            },
            menu: None,
            menu_pos: None,
            cal_open: false,
            cal_month: r.due.month(),
            cal_year: r.due.year(),
        }
        .normalized()
    }

    /// CSS shows 12 for midnight/noon; keep the spinner in 1..=12.
    fn normalized(mut self) -> Dialog {
        if self.hour == 0 {
            self.hour = 12;
        }
        self
    }

    pub fn hour24(&self) -> u32 {
        (self.hour % 12) + if self.pm { 12 } else { 0 }
    }

    pub fn days_list(&self) -> Vec<u8> {
        (0..7u8).filter(|i| self.days[*i as usize]).collect()
    }

    /// `firstDue` from the Vue component.
    pub fn first_due(&self, now: DateTime<Local>) -> Option<DateTime<Local>> {
        let h = self.hour24();
        let m = self.minute;
        let date = self.date.text.trim();
        let base = if date.is_empty() {
            let mut d = now
                .date_naive()
                .and_hms_opt(h, m, 0)
                .and_then(|n| Local.from_local_datetime(&n).earliest())?;
            if d <= now {
                d += chrono::Duration::days(1);
            }
            d
        } else {
            let nd = parse_date(date)?;
            let n = nd.and_hms_opt(h, m, 0)?;
            Local.from_local_datetime(&n).earliest()?
        };
        if self.repeat && self.monthly {
            // Monthly: repeat on the base date's day-of-month, scanning
            // forward from today (same anchoring as the weekly scan).
            let dom = base.day();
            let start = base.date_naive().max(now.date_naive());
            let start_dt = start.and_hms_opt(0, 0, 0)?;
            let start_dt = Local.from_local_datetime(&start_dt).earliest()?;
            let time = NaiveTime::from_hms_opt(h, m, 0)?;
            return crate::model::next_on_month_day(dom as u8, start_dt, time, now);
        }
        if self.repeat {
            // Anchor the scan at today when the base date is in the past, so
            // an overdue repeat can still be saved (and resolves forward).
            let start = base.date_naive().max(now.date_naive());
            for i in 0..15 {
                let nd = start + chrono::Duration::days(i);
                let Some(n) = nd.and_hms_opt(h, m, 0) else {
                    continue;
                };
                let Some(c) = Local.from_local_datetime(&n).earliest() else {
                    continue;
                };
                if self.days[c.weekday().num_days_from_sunday() as usize] && c > now {
                    return Some(c);
                }
            }
            return None;
        }
        Some(base)
    }

    /// `problem` from the Vue component, or `None` when the draft is valid.
    pub fn problem(&self, now: DateTime<Local>) -> Option<&'static str> {
        if self.title.text.trim().is_empty() {
            return Some("Add a title.");
        }
        if self.repeat && !self.monthly && !self.days.iter().any(|d| *d) {
            return Some("Pick at least one day.");
        }
        let Some(due) = self.first_due(now) else {
            return Some("Pick a valid date.");
        };
        if self.editing.is_none() && !self.repeat && due <= now {
            return Some("That time is in the past.");
        }
        None
    }

    /// `summary` from the Vue component.
    pub fn summary(&self, now: DateTime<Local>) -> String {
        match self.first_due(now) {
            Some(d) => format!("{} ({})", d.format("%a, %b %-d, %I:%M %p"), rel(d, now)),
            None => String::new(),
        }
    }

    pub fn summary_line(&self, now: DateTime<Local>) -> (String, bool) {
        match self.problem(now) {
            Some(p) => (p.to_string(), true),
            None => (self.summary(now), false),
        }
    }
}

/// Draft fields for the settings screen, plus their edit state.
#[derive(Clone, Debug, Default)]
pub struct SettingsForm {
    pub snooze: Input,
    pub time: Input,
    pub poll: Input,
    pub quiet_start: Input,
    pub quiet_end: Input,
    pub focus: Option<usize>,
    pub autostart: bool,
    pub saved: bool,
    pub saved_at: Option<std::time::Instant>,
    pub error: Option<String>,
}

#[derive(Default)]
pub struct Layout {
    pub brand: R,
    pub nav_dash: R,
    pub nav_views: Vec<(Tab, R)>,
    pub nav_settings: R,
    pub tags: Vec<(String, R)>,
    pub next_block: Option<R>,
    pub head: R,
    /// Content box of `.page-head` (inside its horizontal padding).
    pub header: R,
    pub h1_size: f32,
    /// Topbar height above the page head (0 when stacked).
    pub topbar_h: f32,
    pub lede: bool,
    pub search: R,
    pub btn_export: R,
    pub btn_test: R,
    pub btn_pause: R,
    pub btn_new: R,
    pub scroll: R,
    pub stats: Vec<R>,
    pub queue: R,
    pub seg: R,
    pub tab_rects: Vec<(Tab, R)>,
    pub fold: R,
    /// Active tag chip (`#tag ×`) left of Fold.
    pub tag_chip: Option<R>,
    /// Selection bar shown between the tabs and the cards.
    pub bulk: Option<R>,
    pub bulk_buttons: Vec<(Action, R)>,
    /// `max-width: 760px`: sidebar becomes a top bar and cards force one column.
    pub stacked: bool,
    pub cards: Vec<Card>,
    pub empty: Option<R>,
    pub empty_btn: Option<R>,
    pub thumb: Option<R>,
    pub compact_stats: bool,
    pub dialog: Option<DialogLayout>,
    pub settings: Option<SettingsLayout>,
    /// Toast card and its Dismiss button.
    pub toast: Option<(R, R)>,
}

/// Rects for `ReminderDialog.vue`, in window coordinates (scroll applied).
#[derive(Default, Clone, Debug)]
pub struct DialogLayout {
    pub panel: R,
    pub inner: R,
    pub content_h: f32,
    pub scroll: f32,
    pub h2: R,
    pub del: Option<R>,
    pub chev_up: [R; 3],
    pub digit: [R; 3],
    pub chev_dn: [R; 3],
    pub colon: R,
    pub summary: R,
    pub icon: [R; 6],
    pub field: [R; 4],
    pub next: Option<R>,
    pub check: R,
    pub repeat_label: R,
    /// Weekly / Monthly mode pills, shown when Repeat is on.
    pub mode_weekly: R,
    pub mode_monthly: R,
    /// "on day N of each month" line in monthly mode.
    pub month_note: Option<R>,
    pub days: Vec<R>,
    pub sound: R,
    pub play: R,
    pub snooze: R,
    pub save: R,
    pub cancel: R,
    pub menu: Option<(R, Vec<R>)>,
    pub menu_kind: u8,
    /// Calendar popover, when `Dialog::cal_open`.
    pub calendar: Option<CalendarLayout>,
}

/// Rects for the date picker popover.
#[derive(Clone, Debug, Default)]
pub struct CalendarLayout {
    pub panel: R,
    pub prev: R,
    pub next: R,
    pub title: String,
    pub cells: Vec<(u32, R)>,
    pub today: R,
    pub clear: R,
}

/// Rects and clamped strings for the popup notification window
/// (`Toast.vue`), in window coordinates.
#[derive(Clone, Debug)]
pub struct ToastLayout {
    pub card: R,
    pub logo: R,
    pub head_y: f32,
    pub app_x: f32,
    pub time_x: f32,
    pub time_text: String,
    pub title: R,
    pub title_text: String,
    pub desc: Option<(R, String)>,
    pub snooze: R,
    pub snooze_text: String,
    pub dismiss: R,
}

/// Rects for `Settings.vue`, in window coordinates.
#[derive(Default, Clone, Debug)]
pub struct SettingsLayout {
    pub header: R,
    pub form_x: f32,
    /// Width of `.top` (inside the scroll padding).
    pub top_w: f32,
    /// y of the `.top` border-bottom row.
    pub head_line: f32,
    pub legend: [R; 3],
    pub label: [R; 5],
    pub field: [R; 5],
    pub hint: Option<R>,
    pub test: R,
    pub auto_check: R,
    pub auto_label: R,
    pub open_dir: R,
    pub backup: R,
    pub restore: R,
    pub save: R,
    pub error: Option<R>,
}

impl Layout {
    /// Sidebar chrome (brand, nav, tags) shared by the settings and
    /// dashboard hit paths.
    fn hit_sidebar(&self, x: f32, y: f32) -> Option<Action> {
        if self.brand.contains(x, y) {
            return Some(Action::Brand);
        }
        if self.nav_dash.contains(x, y) {
            return Some(Action::Dashboard);
        }
        for (tab, r) in &self.nav_views {
            if r.contains(x, y) {
                return Some(Action::Tab(*tab));
            }
        }
        if self.nav_settings.contains(x, y) {
            return Some(Action::Settings);
        }
        for (name, r) in &self.tags {
            if r.contains(x, y) {
                return Some(Action::Tag(name.clone()));
            }
        }
        None
    }

    pub fn hit(&self, x: f32, y: f32, hovered_card: Option<u64>) -> Option<Action> {
        // The toast paints over the dialog, so its Dismiss is tested first.
        if let Some((_, dismiss)) = &self.toast {
            if dismiss.contains(x, y) {
                return Some(Action::ToastDismiss);
            }
        }
        // A modal dialog swallows everything underneath it.
        if let Some(d) = &self.dialog {
            if !d.panel.inset(1.0).contains(x, y) {
                // Clicking the dimmed backdrop outside the panel cancels the
                // dialog, the same way `<dialog>` behaves in the webview build.
                return Some(Action::DlgClose);
            }
            // An open date picker is on top of everything else in the dialog.
            if let Some(cal) = &d.calendar {
                for (day, r) in &cal.cells {
                    if r.contains(x, y) {
                        return Some(Action::DlgCalDay(*day));
                    }
                }
                if cal.prev.contains(x, y) {
                    return Some(Action::DlgCalPrev);
                }
                if cal.next.contains(x, y) {
                    return Some(Action::DlgCalNext);
                }
                if cal.today.contains(x, y) {
                    return Some(Action::DlgCalToday);
                }
                if cal.clear.contains(x, y) {
                    return Some(Action::DlgCalClear);
                }
                if cal.panel.contains(x, y) {
                    return None;
                }
                // A click anywhere else only dismisses the picker.
                return Some(Action::DlgCalClose);
            }
            if let Some((menu, items)) = &d.menu {
                for (i, r) in items.iter().enumerate() {
                    if r.contains(x, y) {
                        return Some(Action::DlgMenu(i as u8));
                    }
                }
                if menu.contains(x, y) {
                    return None;
                }
                // Click outside the open menu dismisses the menu only;
                // the dialog stays open (like the calendar picker).
                return Some(Action::DlgMenuClose);
            }
            if d.del.is_some_and(|r| r.contains(x, y)) {
                return Some(Action::DlgDelete);
            }
            for (i, r) in d.chev_up.iter().enumerate() {
                if r.contains(x, y) {
                    return Some(match i {
                        0 => Action::DlgHourUp,
                        1 => Action::DlgMinUp,
                        _ => Action::DlgAmPm,
                    });
                }
            }
            for (i, r) in d.chev_dn.iter().enumerate() {
                if r.contains(x, y) {
                    return Some(match i {
                        0 => Action::DlgHourDown,
                        1 => Action::DlgMinDown,
                        _ => Action::DlgAmPm,
                    });
                }
            }
            if d.digit[2].contains(x, y) {
                return Some(Action::DlgAmPm);
            }
            for (i, r) in d.field.iter().enumerate() {
                if r.contains(x, y) {
                    // The UA calendar indicator sits in the field's right edge.
                    if i == 2 && x >= r.right() - 36.0 {
                        return Some(Action::DlgCalendar);
                    }
                    return Some(Action::DlgField(i, x, y));
                }
            }
            if d.next.is_some_and(|r| r.contains(x, y)) {
                return Some(Action::DlgNext);
            }
            if d.check.contains(x, y) || d.repeat_label.contains(x, y) {
                return Some(Action::DlgRepeat);
            }
            if d.mode_weekly.contains(x, y) {
                return Some(Action::DlgMode(false));
            }
            if d.mode_monthly.contains(x, y) {
                return Some(Action::DlgMode(true));
            }
            for (i, r) in d.days.iter().enumerate() {
                if r.contains(x, y) {
                    return Some(Action::DlgDay(i as u8));
                }
            }
            if d.sound.contains(x, y) {
                return Some(Action::DlgSound);
            }
            if d.play.contains(x, y) {
                return Some(Action::DlgPlay);
            }
            if d.snooze.contains(x, y) {
                return Some(Action::DlgSnooze);
            }
            if d.save.contains(x, y) {
                return Some(Action::DlgSave);
            }
            if d.cancel.contains(x, y) {
                return Some(Action::DlgClose);
            }
            return None;
        }
        if let Some(s) = &self.settings {
            for (i, r) in s.field.iter().enumerate() {
                if r.contains(x, y) {
                    return Some(Action::SetField(i, x));
                }
            }
            if s.test.contains(x, y) {
                return Some(Action::SetTest);
            }
            if s.auto_check.contains(x, y) || s.auto_label.contains(x, y) {
                return Some(Action::SetAutostart);
            }
            if s.open_dir.contains(x, y) {
                return Some(Action::SetOpenDir);
            }
            if s.backup.contains(x, y) {
                return Some(Action::SetBackup);
            }
            if s.restore.contains(x, y) {
                return Some(Action::SetRestore);
            }
            if s.save.contains(x, y) {
                return Some(Action::SetSave);
            }
            if let Some(a) = self.hit_sidebar(x, y) {
                return Some(a);
            }
            return None;
        }
        if let Some(a) = self.hit_sidebar(x, y) {
            return Some(a);
        }
        if self.search.contains(x, y) {
            return Some(Action::Search(x));
        }
        if self.btn_export.contains(x, y) {
            return Some(Action::SetBackup);
        }
        if self.btn_test.contains(x, y) {
            return Some(Action::Test);
        }
        if self.btn_pause.contains(x, y) {
            return Some(Action::TogglePause);
        }
        if self.btn_new.contains(x, y) {
            return Some(Action::New);
        }
        // Scroll-area controls are clipped at the scroll viewport when
        // painted, so they are only hittable inside it; content scrolled
        // under the fixed header must not take clicks there. Header
        // controls above are intentionally not gated.
        let in_scroll = self.scroll.contains(x, y);
        if in_scroll && self.empty_btn.is_some_and(|r| r.contains(x, y)) {
            return Some(Action::New);
        }
        if in_scroll && self.fold.contains(x, y) {
            return Some(Action::Fold);
        }
        if in_scroll && self.tag_chip.is_some_and(|r| r.contains(x, y)) {
            return Some(Action::ClearTag);
        }
        if in_scroll {
            for (action, r) in &self.bulk_buttons {
                if r.contains(x, y) {
                    return Some(action.clone());
                }
            }
            for (tab, r) in &self.tab_rects {
                if r.contains(x, y) {
                    return Some(Action::Tab(*tab));
                }
            }
        }
        if !in_scroll {
            return None;
        }
        for card in &self.cards {
            if card.check.contains(x, y) {
                return Some(Action::CardToggle(card.id));
            }
            // `.card-actions` has `pointer-events: none` until the card is
            // hovered, so clicks fall through to the title while it is hidden.
            if hovered_card == Some(card.id) {
                for (a, r) in &card.action_rects {
                    if r.contains(x, y) {
                        return Some(ui_action(card.id, *a));
                    }
                }
            }
            for (m, r) in &card.minis {
                if r.contains(x, y) {
                    return Some(Action::CardMini(card.id, *m));
                }
            }
        }
        None
    }

    /// Which card the pointer is over, for the hover lift and action reveal.
    pub fn card_at(&self, x: f32, y: f32) -> Option<u64> {
        if !self.scroll.contains(x, y) {
            return None;
        }
        self.cards
            .iter()
            .find(|c| c.rect.contains(x, y))
            .map(|c| c.id)
    }
}

#[derive(Default)]
struct Stats {
    total: usize,
    active: usize,
    overdue: usize,
    upcoming: usize,
    today: usize,
    repeating: usize,
    done: usize,
}

fn stats_of(all: &[Reminder], now: DateTime<Local>) -> Stats {
    let end = now.date_naive().and_hms_opt(23, 59, 59).unwrap();
    let end = Local.from_local_datetime(&end).single().unwrap_or(now);
    let mut s = Stats {
        total: all.len(),
        ..Stats::default()
    };
    for r in all {
        if r.fired {
            s.done += 1;
        } else {
            s.active += 1;
            if r.due < now {
                s.overdue += 1;
            } else if r.due <= end {
                s.today += 1;
            }
        }
        if r.is_repeating() {
            s.repeating += 1;
        }
    }
    s.upcoming = s.active - s.overdue;
    s
}

/// `rel()` from `app/src/time.ts`.
pub fn rel(due: DateTime<Local>, now: DateTime<Local>) -> String {
    let secs = due.signed_duration_since(now).num_seconds() as f64;
    if secs >= 0.0 {
        format!("in {}", span(secs))
    } else {
        format!("{} overdue", span(secs))
    }
}

fn span(secs: f64) -> String {
    let s = secs.abs().round() as i64;
    let d = s / 86_400;
    let h = (s % 86_400) / 3600;
    let m = (s % 3600) / 60;
    let sec = s % 60;
    if d > 0 {
        format!("{d}d {h}h")
    } else if h > 0 {
        format!("{h}h {m:02}m")
    } else if m > 0 {
        format!("{m}m {sec:02}s")
    } else {
        format!("{sec}s")
    }
}

fn sans(size: f32, weight: Weight, color: Color) -> TextStyle<'static> {
    TextStyle::new(Family::Name(SANS_NAME), size, color)
        .weight(weight)
        .tracking(-0.006)
}

/// Text inside a `<button>` or `<input>`: Chrome's UA stylesheet resets
/// `letter-spacing` to `normal`, so these do not inherit the body tracking.
fn sans_control(size: f32, weight: Weight, color: Color) -> TextStyle<'static> {
    TextStyle::new(Family::Name(SANS_NAME), size, color).weight(weight)
}

/// Original heading face: Instrument Serif. Restored for page
/// titles, the dialog heading, and settings legends at their
/// original sizes — sans headings (Inter, then Segoe) were tried
/// and rejected; the serif voice is the app's identity. Body and
/// controls stay Inter.
fn serif(size: f32, color: Color) -> TextStyle<'static> {
    TextStyle::new(Family::Name(SERIF_NAME), size, color).tracking(-0.02)
}

/// Text that inherits the body's `letter-spacing`. CSS computes the value once
/// on `body` (`14px * -0.006em = -0.084px`) and descendants inherit the length,
/// so it does not scale with the font size.
fn body(size: f32, weight: Weight, color: Color) -> TextStyle<'static> {
    TextStyle::new(Family::Name(SANS_NAME), size, color)
        .weight(weight)
        .tracking_px(-0.084)
}

/// `Toast.vue`'s `snoozeLabel`: minutes, or whole hours from 60 up.
fn snooze_label(secs: i64) -> String {
    let m = (secs as f64 / 60.0).round() as i64;
    if m >= 60 && m % 60 == 0 {
        format!("{} hr", m / 60)
    } else {
        format!("{m} min")
    }
}

const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

/// `when` from `ReminderCard.vue`: "Yesterday · 09:32 PM".
fn when_label(due: DateTime<Local>, now: DateTime<Local>) -> String {
    let days = (due.date_naive() - now.date_naive()).num_days();
    let day = if days == 0 {
        "Today".to_string()
    } else if days == 1 {
        "Tomorrow".to_string()
    } else if days == -1 {
        "Yesterday".to_string()
    } else if (2..7).contains(&days) {
        DAYS[due.weekday().num_days_from_sunday() as usize].to_string()
    } else if due.year() == now.year() {
        due.format("%b %-d").to_string()
    } else {
        due.format("%b %-d, %Y").to_string()
    };
    format!("{day} · {}", due.format("%I:%M %p"))
}

/// `repeatText` from `app/src/time.ts`.
fn repeat_text(secs: i64) -> String {
    for (label, unit) in [
        ("w", 604_800),
        ("d", 86_400),
        ("h", 3_600),
        ("m", 60),
        ("s", 1),
    ] {
        if secs % unit == 0 {
            return format!("{}{label}", secs / unit);
        }
    }
    format!("{secs}s")
}

fn repeat_label(r: &Reminder) -> String {
    if let Some(dom) = r.repeat_month_day {
        format!("monthly on day {dom}")
    } else if r.repeat_days.len() == 7 {
        "every day".to_string()
    } else if !r.repeat_days.is_empty() {
        r.repeat_days
            .iter()
            .filter_map(|d| DAYS.get(*d as usize))
            .copied()
            .collect::<Vec<_>>()
            .join(" ")
    } else if let Some(s) = r.repeat_secs {
        format!("every {}", repeat_text(s))
    } else {
        String::new()
    }
}

/// Multiplies a color's alpha, for the `opacity: .85/.9` icons.
fn fade(c: Color, a: f32) -> Color {
    Color::from_rgba8(
        (c.red() * 255.0).round() as u8,
        (c.green() * 255.0).round() as u8,
        (c.blue() * 255.0).round() as u8,
        (a.clamp(0.0, 1.0) * 255.0).round() as u8,
    )
}

/// Component-wise mix of two opaque colors.
fn lerp_color(a: Color, b: Color, k: f32) -> Color {
    let k = k.clamp(0.0, 1.0);
    let mix = |x: f32, y: f32| x + (y - x) * k;
    Color::from_rgba8(
        (mix(a.red(), b.red()) * 255.0).round() as u8,
        (mix(a.green(), b.green()) * 255.0).round() as u8,
        (mix(a.blue(), b.blue()) * 255.0).round() as u8,
        255,
    )
}

/// Device-pixel snapping, matching Chrome's border rasterization.
fn snap(v: f32, scale: f32) -> f32 {
    (v * scale).round() / scale
}

fn snapped(r: R, scale: f32) -> R {
    let x = snap(r.x, scale);
    let y = snap(r.y, scale);
    R::new(
        x,
        y,
        snap(r.right(), scale) - x,
        snap(r.bottom(), scale) - y,
    )
}

/// `.stat`, `.queue`, cards: solid surface fill plus a hairline border.
/// Depth comes from the surface ladder (bg -> surface -> raise), not
/// gradients, highlights, or shadows on resting panels.
fn panel(c: &mut Canvas, t: &Theme, r: R, radius: f32) {
    boxed(c, r, radius, t.surface, t.line);
}

/// Solid background plus a hairline border (icon tiles, fields, buttons).
fn boxed(c: &mut Canvas, r: R, radius: f32, bg: Color, border: Color) {
    let sr = snapped(r, c.scale);
    let rad = snap(radius, c.scale);
    c.fill_rr(sr, rad, bg);
    c.fill_ring_rr(sr, rad, sr.inset(1.0), (rad - 1.0).max(0.0), border);
}

/// Primary button chrome: subtle vertical gradient fill plus ring.
/// No glow shadow or top highlight — the gradient is the only emphasis,
/// and the sole filled button on a screen carries the action.
fn button_chrome_primary(
    c: &mut Canvas,
    r: R,
    radius: f32,
    top: Color,
    bottom: Color,
    border: Color,
) {
    let sr = snapped(r, c.scale);
    c.fill_rr_vgrad(sr, radius, top, bottom);
    c.fill_ring_rr(sr, radius, sr.inset(1.0), (radius - 1.0).max(0.0), border);
}

/// Secondary button chrome: solid fill plus ring, via `boxed`.
fn button_chrome_plain(c: &mut Canvas, r: R, radius: f32, bg: Color, border: Color) {
    boxed(c, r, radius, bg, border);
}

/// Shared `.field`/`textarea.field` chrome: box fill plus 1px ring.
/// Focus swaps the border to `t.ring` (≥3:1 on both themes) — a
/// single 1px outline, no halo or offset ring (user-rejected as thick).
fn field_chrome(c: &mut Canvas, t: Theme, r: R, radius: f32, bg: Color, focused: bool) {
    // Focus = 1px ring-colored border only (same rule as search):
    // the halo + 2px offset ring read as a thick outline.
    boxed(c, r, radius, bg, if focused { t.ring } else { t.line });
}

/// Gradient panel shell: snapped rect, vertical gradient, inset ring,
/// optional mirrored border rows, then the 1px top highlight row.
#[allow(clippy::too_many_arguments)]
fn gradient_panel(
    c: &mut Canvas,
    r: R,
    radius: f32,
    inner_radius: f32,
    highlight_inset: f32,
    top: Color,
    bottom: Color,
    border: Color,
    mirrored_top: Option<Color>,
    mirrored_bottom: Option<Color>,
    highlight: Color,
) {
    let sr = snapped(r, c.scale);
    c.fill_rr_vgrad(sr, radius, top, bottom);
    c.fill_ring_rr(sr, radius, sr.inset(1.0), inner_radius, border);
    if let Some(color) = mirrored_top {
        c.fill(R::new(sr.x + radius, sr.y, sr.w - 2.0 * radius, 1.0), color);
    }
    if let Some(color) = mirrored_bottom {
        c.fill(
            R::new(sr.x + radius, sr.bottom() - 1.0, sr.w - 2.0 * radius, 1.0),
            color,
        );
    }
    c.fill(
        R::new(
            sr.x + highlight_inset,
            sr.y + 1.0,
            sr.w - 2.0 * highlight_inset,
            1.0,
        ),
        highlight,
    );
}

/// Sidebar nav pill background: hover fill, or select fill when active.
fn nav_pill(c: &mut Canvas, t: Theme, r: R, active: bool, hovered: bool) {
    if hovered && !active {
        c.fill_rr(r, 9.0, t.hover);
    }
    if active {
        c.fill_rr(r, 9.0, t.select);
    }
}

/// One scrollable surface: the displayed `offset` eases toward the wheel
/// `target` in `step` (browser-style smooth scrolling) instead of jumping
/// a whole notch per wheel event.
#[derive(Clone, Copy, Default)]
pub struct ScrollState {
    pub offset: f32,
    pub target: f32,
}

impl ScrollState {
    pub fn clamp(&mut self, max: f32) {
        self.offset = self.offset.clamp(0.0, max);
        self.target = self.target.clamp(0.0, max);
    }

    pub fn reset(&mut self) {
        self.offset = 0.0;
        self.target = 0.0;
    }

    /// Exponential easing (about 200ms to settle). Returns true while
    /// still moving, so the caller keeps redrawing at frame rate.
    fn step(&mut self, dt: std::time::Duration) -> bool {
        const TAU_SECS: f32 = 0.09;
        let diff = self.target - self.offset;
        if diff.abs() < 0.5 {
            self.offset = self.target;
            false
        } else {
            let k = 1.0 - (-dt.as_secs_f32() / TAU_SECS).exp();
            self.offset += diff * k;
            true
        }
    }
}

pub struct Ui {
    pub theme: Theme,
    pub text: TextSystem,
    pub reminders: Vec<Reminder>,
    pub tab: Tab,
    pub view_settings: bool,
    pub hover: Option<Action>,
    pub hovered_card: Option<u64>,
    pub tag: Option<String>,
    pub selected: HashSet<u64>,
    pub search: Input,
    /// Mirrors the app's tray pause state for the header button label.
    pub paused: bool,
    pub compact: bool,
    pub dialog: Option<Dialog>,
    pub dialog_scroll: ScrollState,
    pub page_scroll: ScrollState,
    pub settings_scroll: ScrollState,
    pub settings_form: SettingsForm,
    pub search_focus: bool,
    pub toast: Option<(String, std::time::Instant)>,
    /// `bulkArmed` in the webview build: first Delete click arms, second deletes.
    pub bulk_armed: bool,
    pub bulk_armed_at: Option<std::time::Instant>,

    /// Start of the current VS Code-style caret blink phase.
    caret_epoch: std::time::Instant,
    /// Caret visibility at the last paint, so the blink only redraws on flips.
    caret_drawn_on: bool,

    chrome: Option<Chrome>,
    dialog_bg: Option<Pixmap>,
    dialog_bg_panel: Option<R>,
    logo_src: Option<Pixmap>,
    logo: Option<Pixmap>,
    logo_px: u32,
    toast_logo: Option<Pixmap>,
    toast_logo_px: u32,
}

struct Chrome {
    w: u32,
    h: u32,
    scale: f32,
    dark: bool,
    line: bool,
    head_bottom: f32,
    pixmap: Pixmap,
}

impl Ui {
    pub fn new(dark: bool) -> Ui {
        let logo_src = Pixmap::decode_png(include_bytes!("../assets/logo.png")).ok();
        Ui {
            theme: if dark { Theme::dark() } else { Theme::light() },
            text: TextSystem::new(),
            reminders: Vec::new(),
            tab: Tab::Upcoming,
            view_settings: false,
            hover: None,
            hovered_card: None,
            tag: None,
            selected: HashSet::new(),
            search: Input::default(),
            paused: false,
            compact: false,
            dialog: None,
            dialog_scroll: ScrollState::default(),
            page_scroll: ScrollState::default(),
            settings_scroll: ScrollState::default(),
            settings_form: SettingsForm::default(),
            search_focus: false,
            toast: None,
            bulk_armed: false,
            bulk_armed_at: None,
            caret_epoch: std::time::Instant::now(),
            caret_drawn_on: true,
            chrome: None,
            dialog_bg: None,
            dialog_bg_panel: None,
            logo_src,
            logo: None,
            logo_px: 0,
            toast_logo: None,
            toast_logo_px: 0,
        }
    }

    pub fn set_dark(&mut self, dark: bool) {
        if dark == self.theme.dark {
            return;
        }
        self.theme = if dark { Theme::dark() } else { Theme::light() };
        // Both caches are baked with theme colors and keyed only by geometry.
        self.chrome = None;
        self.dialog_bg = None;
        self.dialog_bg_panel = None;
    }

    // ---------------------------------------------------------- caret blink
    // VS Code's default cursor: 530ms on, 530ms off.

    const CARET_PERIOD_MS: u128 = 1060;
    const CARET_ON_MS: u128 = 530;

    /// True while a text input owns keyboard focus.
    pub fn editing(&self) -> bool {
        self.search_focus
            || self.dialog.as_ref().is_some_and(|d| d.focus.is_some())
            || (self.view_settings && self.settings_form.focus.is_some())
    }

    pub fn caret_on(&self) -> bool {
        self.caret_epoch.elapsed().as_millis() % Self::CARET_PERIOD_MS < Self::CARET_ON_MS
    }

    /// Time until the next on/off flip, plus a small wake-up margin.
    pub fn caret_wait(&self) -> std::time::Duration {
        let phase = self.caret_epoch.elapsed().as_millis() % Self::CARET_PERIOD_MS;
        let remain = if phase < Self::CARET_ON_MS {
            Self::CARET_ON_MS - phase
        } else {
            Self::CARET_PERIOD_MS - phase
        };
        std::time::Duration::from_millis(remain.max(1) as u64 + 5)
    }

    /// Restart the blink on a keystroke or focus change, so the caret stays
    /// solid while you type — the same behavior as VS Code.
    pub fn poke_caret(&mut self) {
        self.caret_epoch = std::time::Instant::now();
    }

    /// Caret char index nearest to `target_w` of prefix width.
    fn caret_at_width(
        &mut self,
        text: &str,
        style: &TextStyle,
        scale: f32,
        target_w: f32,
    ) -> usize {
        let chars: Vec<char> = text.chars().collect();
        let n = chars.len();
        let mut lo = 0usize;
        let mut hi = n;
        while lo < hi {
            let mid = (lo + hi).div_ceil(2);
            let cand: String = chars[..mid].iter().collect();
            if self.text.measure(&cand, style, scale).width <= target_w {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        if lo >= n {
            return n;
        }
        let w_lo = {
            let cand: String = chars[..lo].iter().collect();
            self.text.measure(&cand, style, scale).width
        };
        let w_hi = {
            let cand: String = chars[..lo + 1].iter().collect();
            self.text.measure(&cand, style, scale).width
        };
        if (w_hi - target_w).abs() < (target_w - w_lo).abs() {
            lo + 1
        } else {
            lo
        }
    }

    /// Click mapping for a single-line `field()`: the paint-time hscroll
    /// offset (derived from the current caret) is added back so clicks in a
    /// scrolled field land on the glyph under the pointer.
    #[allow(clippy::too_many_arguments)]
    fn click_caret_single(
        &mut self,
        text: &str,
        caret: usize,
        inner_x: f32,
        inner_w: f32,
        style: &TextStyle,
        click_x: f32,
        scale: f32,
    ) -> usize {
        let (_, _, caret_rel) = self.hscroll_window(text, Some(caret), style, scale, inner_w);
        let prefix: String = text.chars().take(caret).collect();
        let prefix_w = self.text.measure(&prefix, style, scale).width;
        let offset = (prefix_w - caret_rel).max(0.0);
        let target = (click_x - inner_x).max(0.0) + offset;
        self.caret_at_width(text, style, scale, target)
    }

    /// Largest char prefix whose wrapped height fits `limit_h`.
    fn prefix_fitting_height(
        &mut self,
        chars: &[char],
        style: &TextStyle,
        scale: f32,
        limit_h: f32,
    ) -> usize {
        let mut lo = 0usize;
        let mut hi = chars.len();
        while lo < hi {
            let mid = (lo + hi).div_ceil(2);
            let cand: String = chars[..mid].iter().collect();
            if self.text.measure(&cand, style, scale).height <= limit_h {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        lo
    }

    /// Click mapping for the description `textarea()`: invert the same
    /// wrapped-prefix segmentation the caret painter uses.
    fn textarea_caret_at(&mut self, text: &str, r: R, x: f32, y: f32, scale: f32) -> usize {
        let chars: Vec<char> = text.chars().collect();
        if chars.is_empty() {
            return 0;
        }
        let style = sans_control(14.0, Weight::NORMAL, self.theme.faint)
            .line_height(1.5)
            .wrap(true)
            .max_width(r.w - 26.0);
        let lh = 21.0;
        // Split into explicit segments on '\n' (segment text excludes it).
        // Measuring the whole text cannot be used for the row count:
        // cosmic-text drops a trailing empty paragraph, so
        // measure("ab\n").height == measure("ab").height. An empty segment
        // still occupies one row (measure("") is 14 * 1.5 = 21 via
        // TextSystem::empty_metrics).
        let mut segments: Vec<(usize, usize)> = Vec::new();
        let mut seg_start = 0usize;
        for (i, &ch) in chars.iter().enumerate() {
            if ch == '\n' {
                segments.push((seg_start, i));
                seg_start = i + 1;
            }
        }
        segments.push((seg_start, chars.len()));
        // Visual row -> (seg_start, seg_end_exclusive_without_newline,
        // row_within_segment).
        let mut rows: Vec<(usize, usize, usize)> = Vec::new();
        for &(start, end) in &segments {
            let seg_text: String = chars[start..end].iter().collect();
            let seg_rows = if seg_text.is_empty() {
                1
            } else {
                ((self.text.measure(&seg_text, &style, scale).height / lh).round() as usize).max(1)
            };
            for row_within in 0..seg_rows {
                rows.push((start, end, row_within));
            }
        }
        let total = rows.len().max(1);
        let row = (((y - (r.y + 12.0)) / lh).floor().max(0.0) as usize).min(total - 1);
        let (seg_start, seg_end, row_within) = rows[row];
        let mut plain = style;
        plain.wrap = false;
        plain.max_width = None;
        let target = (x - (r.x + 12.0)).max(0.0);
        if row_within == 0 {
            let seg: String = chars[seg_start..seg_end].iter().collect();
            seg_start + self.caret_at_width(&seg, &plain, scale, target)
        } else {
            // Soft-wrapped continuation: mirror the caret painter — the
            // largest prefix of the segment still fitting in
            // `row_within` lines starts this visual row.
            let seg_chars = &chars[seg_start..seg_end];
            let sub_start =
                self.prefix_fitting_height(seg_chars, &style, scale, row_within as f32 * lh + 0.5);
            let remainder: String = seg_chars[sub_start..].iter().collect();
            seg_start + sub_start + self.caret_at_width(&remainder, &plain, scale, target)
        }
    }

    /// Focuses the search field and places its caret at click `x`.
    pub fn focus_search_at(&mut self, l: &Layout, x: f32, scale: f32) {
        self.search_focus = true;
        let style = sans_control(13.5, Weight::NORMAL, self.theme.ink);
        let inner_x = l.search.x + 13.0 + 16.0 + 8.0;
        let inner_w = (l.search.right() - 13.0 - inner_x).max(0.0);
        let (text, caret) = (self.search.text.clone(), self.search.caret);
        self.search.caret =
            self.click_caret_single(&text, caret, inner_x, inner_w, &style, x, scale);
    }

    /// Focuses settings field `i` and places its caret at click `x`.
    pub fn focus_settings_field(&mut self, l: &Layout, i: usize, x: f32, scale: f32) {
        let Some(s) = &l.settings else { return };
        let Some(&r) = s.field.get(i) else { return };
        let (text, caret) = match i {
            0 => (
                self.settings_form.snooze.text.clone(),
                self.settings_form.snooze.caret,
            ),
            1 => (
                self.settings_form.time.text.clone(),
                self.settings_form.time.caret,
            ),
            2 => (
                self.settings_form.poll.text.clone(),
                self.settings_form.poll.caret,
            ),
            3 => (
                self.settings_form.quiet_start.text.clone(),
                self.settings_form.quiet_start.caret,
            ),
            4 => (
                self.settings_form.quiet_end.text.clone(),
                self.settings_form.quiet_end.caret,
            ),
            _ => return,
        };
        let style = sans_control(14.0, Weight::NORMAL, self.theme.ink).line_height(1.5);
        let idx = self.click_caret_single(
            &text,
            caret,
            r.x + 13.0,
            (r.w - 26.0).max(0.0),
            &style,
            x,
            scale,
        );
        self.settings_form.focus = Some(i);
        match i {
            0 => self.settings_form.snooze.caret = idx,
            1 => self.settings_form.time.caret = idx,
            2 => self.settings_form.poll.caret = idx,
            3 => self.settings_form.quiet_start.caret = idx,
            _ => self.settings_form.quiet_end.caret = idx,
        }
    }

    /// Focuses dialog field `i` and places its caret at the click point
    /// (`i == 1` is the wrapping textarea, which also uses `y`).
    pub fn focus_dialog_field(&mut self, l: &Layout, i: usize, x: f32, y: f32, scale: f32) {
        let Some(dl) = &l.dialog else { return };
        let Some(&r) = dl.field.get(i) else { return };
        let Some(d0) = &self.dialog else { return };
        let (text, caret) = match i {
            0 => (d0.title.text.clone(), d0.title.caret),
            1 => (d0.desc.text.clone(), d0.desc.caret),
            2 => (d0.date.text.clone(), d0.date.caret),
            3 => (d0.tags.text.clone(), d0.tags.caret),
            _ => return,
        };
        let idx = if i == 1 {
            self.textarea_caret_at(&text, r, x, y, scale)
        } else {
            let style = sans_control(14.0, Weight::NORMAL, self.theme.faint).line_height(1.5);
            self.click_caret_single(
                &text,
                caret,
                r.x + 13.0,
                (r.w - 26.0).max(0.0),
                &style,
                x,
                scale,
            )
        };
        if let Some(d) = self.dialog.as_mut() {
            d.focus = Some(i);
            d.menu = None;
            d.cal_open = false;
            match i {
                0 => d.title.caret = idx,
                1 => d.desc.caret = idx,
                2 => d.date.caret = idx,
                _ => d.tags.caret = idx,
            }
        }
    }

    pub fn caret_needs_paint(&self) -> bool {
        self.caret_drawn_on != self.caret_on()
    }

    /// Eases each displayed scroll offset toward its wheel target with an
    /// exponential decay (about 200ms to settle), so a wheel notch glides
    /// over several frames instead of snapping. Returns true while any
    /// offset is still moving, so the caller keeps redrawing at frame rate.
    pub fn animate_scrolls(&mut self, dt: std::time::Duration) -> bool {
        self.dialog_scroll.step(dt) | self.page_scroll.step(dt) | self.settings_scroll.step(dt)
    }

    /// Opens the reminder dialog. The cached blurred backdrop belongs to the
    /// page underneath, so it has to be dropped.
    pub fn open_dialog(&mut self, d: Dialog) {
        self.dialog_scroll.reset();
        self.dialog_bg = None;
        self.dialog_bg_panel = None;
        self.dialog = Some(d);
    }

    pub fn close_dialog(&mut self) {
        self.dialog = None;
        self.dialog_scroll.reset();
    }

    /// `notify()` from `state.ts`: a dismissable toast at the bottom.
    pub fn notify(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), std::time::Instant::now()));
    }

    /// Handles one key press. Text editing happens in place; anything that
    /// needs the store comes back as an `Action`.
    pub fn key(
        &mut self,
        key: Key,
        shift: bool,
        now: DateTime<Local>,
        clip: &mut Clipboard,
    ) -> Option<Action> {
        // A keystroke restarts the blink phase, keeping the caret solid while
        // you type (VS Code behavior).
        self.poke_caret();
        if let Some(d) = self.dialog.as_mut() {
            // Clipboard keys work even with a menu open: close the menu,
            // then fall through to normal field editing below.
            if d.menu.is_some() && matches!(key, Key::Paste | Key::Copy | Key::Cut | Key::SelectAll)
            {
                d.menu = None;
                d.menu_pos = None;
            }
            if let Some(kind) = d.menu {
                // APG select-only combobox: arrows/Home/End/type-ahead
                // move the highlight only; Enter/Space/Tab commit,
                // Esc closes retaining the prior value. No side
                // effects (preview, file picker) while browsing.
                let n = if kind == 0 {
                    SOUNDS.len() + 1
                } else {
                    SNOOZES.len()
                };
                let cur = d
                    .menu_pos
                    .unwrap_or(if kind == 0 { d.sound } else { d.snooze })
                    .min(n - 1);
                match key {
                    Key::Escape => {
                        d.menu = None;
                        d.menu_pos = None;
                    }
                    Key::Enter | Key::Tab | Key::Char(' ') => {
                        return Some(Action::DlgMenu(cur as u8));
                    }
                    Key::Up => d.menu_pos = Some((cur + n - 1) % n),
                    Key::Down => d.menu_pos = Some((cur + 1) % n),
                    Key::Home => d.menu_pos = Some(0),
                    Key::End => d.menu_pos = Some(n - 1),
                    Key::Char(ch) => {
                        let labels: Vec<String> = if kind == 0 {
                            SOUNDS
                                .iter()
                                .map(|s| s.1.to_string())
                                .chain(std::iter::once("Custom file\u{2026}".to_string()))
                                .collect()
                        } else {
                            SNOOZES.iter().map(|s| format!("Snooze {}", s.1)).collect()
                        };
                        let cl = ch.to_ascii_lowercase();
                        for k in 1..=n {
                            let idx = (cur + k) % n;
                            if labels[idx].to_ascii_lowercase().starts_with(cl) {
                                d.menu_pos = Some(idx);
                                break;
                            }
                        }
                    }
                    _ => {}
                }
                return None;
            }
            if d.cal_open {
                // The picker owns the keyboard: Enter/Tab confirm-close it
                // (Tab is swallowed so focus does not jump), everything else
                // is swallowed too so typing/arrows cannot edit the obscured
                // date field. Escape closes as before.
                match key {
                    Key::Escape | Key::Enter | Key::Tab => d.cal_open = false,
                    _ => {}
                }
                return None;
            }
            match key {
                Key::Escape => return Some(Action::DlgClose),
                Key::Tab => {
                    d.focus = match (d.focus, shift) {
                        (None, true) => Some(3),
                        (None, _) => Some(0),
                        (Some(0), true) => None,
                        (Some(i), true) => Some(i - 1),
                        (Some(3), false) => None,
                        (Some(i), false) => Some(i + 1),
                    };
                    return None;
                }
                Key::Enter => {
                    if d.focus == Some(1) {
                        d.desc.insert('\n');
                    } else if d.problem(now).is_none() {
                        return Some(Action::DlgSave);
                    }
                    return None;
                }
                _ => {}
            }
            if let Some(i) = d.focus {
                let input = match i {
                    0 => &mut d.title,
                    1 => &mut d.desc,
                    2 => &mut d.date,
                    _ => &mut d.tags,
                };
                // The date input holds `mm/dd/yyyy` (ISO is still accepted).
                if i == 2 {
                    if let Key::Char(c) = key {
                        if !(c.is_ascii_digit() || c == '-' || c == '/') {
                            return None;
                        }
                    }
                }
                let kind = match i {
                    1 => PasteKind::Text,
                    2 => PasteKind::Date,
                    _ => PasteKind::Line,
                };
                edit_input(input, key, clip, kind);
            }
            return None;
        }

        if self.view_settings {
            let f = &mut self.settings_form;
            match key {
                Key::Escape => f.focus = None,
                Key::Tab => {
                    f.focus = match (f.focus, shift) {
                        (None, true) => Some(4),
                        (None, _) => Some(0),
                        (Some(0), true) => None,
                        (Some(i), true) => Some(i - 1),
                        (Some(4), false) => None,
                        (Some(i), false) => Some(i + 1),
                    };
                }
                Key::Enter => return Some(Action::SetSave),
                _ => {
                    if let Some(i) = f.focus {
                        let input = match i {
                            0 => &mut f.snooze,
                            1 => &mut f.time,
                            2 => &mut f.poll,
                            3 => &mut f.quiet_start,
                            _ => &mut f.quiet_end,
                        };
                        if i == 2 {
                            if let Key::Char(c) = key {
                                if !c.is_ascii_digit() {
                                    return None;
                                }
                            }
                        }
                        if i == 3 || i == 4 {
                            if let Key::Char(c) = key {
                                if !c.is_ascii_digit() && c != ':' {
                                    return None;
                                }
                            }
                        }
                        let kind = match i {
                            2 => PasteKind::Digits,
                            3 | 4 => PasteKind::Time,
                            _ => PasteKind::Line,
                        };
                        edit_input(input, key, clip, kind);
                    }
                }
            }
            return None;
        }

        if self.search_focus {
            match key {
                Key::Escape | Key::Enter | Key::Tab => self.search_focus = false,
                _ => {
                    edit_input(&mut self.search, key, clip, PasteKind::Line);
                }
            }
        }
        None
    }

    fn stats(&self, now: DateTime<Local>) -> Stats {
        stats_of(&self.reminders, now)
    }

    pub fn layout(&mut self, w: f32, h: f32, scale: f32, now: DateTime<Local>) -> Layout {
        let compact_stats = w <= 860.0;
        let compact_head = w <= 1100.0;
        let stacked = w <= 760.0;

        let (main_x, main_w) = if stacked {
            (0.0, w)
        } else {
            (SIDEBAR, (w - SIDEBAR).max(0.0))
        };
        let pad = if stacked {
            16.0
        } else {
            ((main_w - 1600.0) / 2.0).max(32.0)
        };
        let header_x = main_x + pad;
        let header_w = (main_w - pad * 2.0).max(0.0);

        // Page title: original Instrument Serif, responsive size
        // (stacked 34 / compact_head 36 / default 42), lh = size*1.02.
        let h1_size = if stacked {
            34.0
        } else if compact_head {
            36.0
        } else {
            42.0
        };
        let h1_lh = h1_size * 1.02;
        // `.page-head` and `.top` share the h1 but pad differently.
        let (head_pad_top, head_pad_bottom) = if self.view_settings {
            (24.0, 16.0)
        } else if stacked {
            (20.0, 16.0)
        } else if compact_head {
            (24.0, 16.0)
        } else {
            (32.0, 16.0)
        };
        // Header actions (dashboard only): at narrow non-stacked widths the
        // row would start before the "Dashboard" heading ends. Shrink the
        // search field first (below); if even a 120px field cannot fit
        // beside the heading, drop the actions under it like the stacked
        // column. Wider bands and the stacked path are unaffected.
        let heading_w = if stacked || self.view_settings {
            0.0
        } else {
            self.text
                .measure("Dashboard", &serif(h1_size, self.theme.ink), scale)
                .width
        };
        let test_w = 2.0
            + 30.0
            + 16.0
            + 8.0
            + self
                .text
                .measure(
                    "Test",
                    &sans_control(13.5, Weight::MEDIUM, self.theme.ink),
                    scale,
                )
                .width;
        let export_w = 2.0
            + 30.0
            + 16.0
            + 8.0
            + self
                .text
                .measure(
                    "Export",
                    &sans_control(13.5, Weight::MEDIUM, self.theme.ink),
                    scale,
                )
                .width;
        let new_w = 2.0
            + 30.0
            + 16.0
            + 8.0
            + self
                .text
                .measure(
                    "New reminder",
                    &sans_control(13.5, Weight::MEDIUM, self.theme.ink),
                    scale,
                )
                .width;
        // Pause/Resume toggle: measure the wider label so toggling the
        // pause state never shifts the header layout.
        let pause_w = 2.0
            + 30.0
            + 16.0
            + 8.0
            + ["Pause", "Resume"]
                .iter()
                .map(|s| {
                    self.text
                        .measure(
                            s,
                            &sans_control(13.5, Weight::MEDIUM, self.theme.ink),
                            scale,
                        )
                        .width
                })
                .fold(0.0f32, f32::max);
        // Topbar (breadcrumb left, search middle, actions right) is
        // used when the middle span fits a usable search field;
        // otherwise the classic header row (actions beside/below the
        // title) takes over.
        let crumb_style = sans_control(12.5, Weight::MEDIUM, self.theme.muted);
        let crumb_w = if stacked {
            0.0
        } else {
            24.0 + 6.0
                + self.text.measure("Remind", &crumb_style, scale).width
                + 8.0
                + 8.0
                + 24.0
                + 6.0
                + self
                    .text
                    .measure(
                        if self.view_settings {
                            "Settings"
                        } else {
                            "Dashboard"
                        },
                        &crumb_style,
                        scale,
                    )
                    .width
        };
        // In topbar mode Export/Test/Pause collapse to icon-only
        // (36px each), which frees usable width for the search
        // field at the default window size.
        let right_total = 36.0 + 9.0 + 36.0 + 9.0 + 36.0 + 9.0 + new_w;
        let mid_avail = header_w - crumb_w - 32.0 - right_total;
        let use_topbar = !stacked && mid_avail >= 150.0;

        let lede_h = if compact_head || self.view_settings {
            0.0
        } else {
            8.0 + 14.5 * 1.5
        };
        let actions_below = !stacked
            && !use_topbar
            && !self.view_settings
            && heading_w > 0.0
            && 120.0 + 9.0 + test_w + 9.0 + pause_w + 9.0 + new_w > header_w - heading_w - 16.0;

        // Stacked `.page-head` is a column: h1, 14px gap, then the actions.
        let head_content_h = if (stacked && !self.view_settings) || actions_below {
            h1_lh + lede_h + 14.0 + 36.0
        } else {
            h1_lh + lede_h
        };
        let head_h = head_pad_top + head_content_h + head_pad_bottom + 1.0;
        let topbar_h = if stacked { 0.0 } else { 52.0 };
        let head_y = if stacked { STACK_TOP } else { topbar_h };
        let scroll_y = head_y + head_h;

        let mut l = Layout {
            stacked,
            head: R::new(main_x, head_y, main_w, head_h),
            header: R::new(header_x, head_y + head_pad_top, header_w, head_content_h),
            h1_size,
            topbar_h,
            lede: !stacked && !compact_head && !self.view_settings,
            compact_stats,
            ..Layout::default()
        };

        // Tags are listed in the sidebar; compute them before laying it out.
        let mut tags: Vec<String> = Vec::new();
        for r in &self.reminders {
            for t in &r.tags {
                if !tags.iter().any(|n| n == t) {
                    tags.push(t.clone());
                }
            }
        }
        tags.sort();

        // ------------------------------------------------------------- sidebar
        if stacked {
            // `.side` becomes a horizontal 57px bar: brand, Dashboard, Settings,
            // then each tag; counts, the TAGS label and the next block are hidden.
            let brand_text = self
                .text
                .measure(
                    "Remind",
                    &sans(16.0, Weight::SEMIBOLD, self.theme.ink).tracking(-0.03),
                    scale,
                )
                .width;
            // padding 0 6px + logo 20 + gap 9 + text + padding 0 6px
            let brand_w = 6.0 + 20.0 + 9.0 + brand_text + 6.0;
            l.brand = R::new(12.0, 9.0, brand_w, 38.0);

            let nav_w = |s: &mut Self, label: &str| {
                s.text
                    .measure(
                        label,
                        &sans_control(13.5, Weight(450), s.theme.muted),
                        scale,
                    )
                    .width
                    + 18.0
                    + 15.0
                    + 10.0
            };
            // The brand keeps its 8px right margin, then the 4px flex gap.
            let mut x = l.brand.right() + 8.0 + 4.0;
            let dw = nav_w(self, "Dashboard");
            l.nav_dash = R::new(x, 11.0, dw, 34.0);
            x += dw + 4.0;
            let sw = nav_w(self, "Settings");
            l.nav_settings = R::new(x, 11.0, sw, 34.0);
            x += sw + 4.0;
            for name in tags {
                let tw = nav_w(self, &name);
                if x + tw > w {
                    break;
                }
                l.tags.push((name, R::new(x, 11.0, tw, 34.0)));
                x += tw + 4.0;
            }
        } else {
            l.brand = R::new(12.0, 14.0, 219.0, 38.0);
            let nav_dash_y = 14.0 + 38.0 + 16.0 + 2.0;
            l.nav_dash = R::new(12.0, nav_dash_y, 219.0, 34.0);

            // Views section (dashboard-style sidebar): the four tabs as
            // nav rows with live counts. Label sits 24px above row 1.
            let mut vy = nav_dash_y + 34.0 + 14.0 + 24.0;
            for tab in Tab::ALL {
                l.nav_views.push((tab, R::new(12.0, vy, 219.0, 34.0)));
                vy += 34.0 + 2.0;
            }

            // Settings pinned above the next-reminder card at the bottom.
            let has_next = self.reminders.iter().any(|r| !r.fired);
            let next_h = if has_next { 56.0 } else { 0.0 };
            if has_next {
                l.next_block = Some(R::new(12.0, h - 14.0 - next_h, 219.0, next_h));
            }
            let settings_y = h - 14.0 - next_h - if has_next { 8.0 } else { 0.0 } - 34.0;
            l.nav_settings = R::new(12.0, settings_y, 219.0, 34.0);

            if !tags.is_empty() {
                let mut y = vy + 14.0 + 15.75 + 6.0;
                for name in tags {
                    l.tags.push((name, R::new(12.0, y, 219.0, 34.0)));
                    y += 34.0 + 2.0;
                }
            }
        }

        // ------------------------------------------------------------ settings
        if self.view_settings {
            let (s, thumb) = self.layout_settings(
                main_x,
                main_w,
                scale,
                h - head_y,
                head_h,
                h1_size,
                head_pad_top,
                head_y,
                stacked,
            );
            l.settings = Some(s);
            l.thumb = thumb;
            l.toast = self.layout_toast(w, h, scale);
            if let Some(dlg) = self.dialog.clone() {
                l.dialog = Some(self.layout_dialog(&dlg, w, h, scale, now, stacked));
            }
            return l;
        }

        // -------------------------------------------------------------- header
        // `box-sizing: border-box`: the 1px borders sit outside the 15px padding.
        // (`test_w`/`new_w` were measured above, beside the heading width.)
        let mut search_w = if use_topbar {
            mid_avail.min(420.0)
        } else if stacked {
            (header_w - 18.0 - export_w - test_w - pause_w - new_w).max(0.0)
        } else if compact_head {
            196.0
        } else {
            240.0
        };
        if !stacked && !use_topbar && !actions_below {
            // Shrink the search field (min 120px) so the actions start at
            // or after the heading's end instead of overlapping it.
            let avail = header_w - heading_w - 16.0;
            if search_w + 9.0 + export_w + 9.0 + test_w + 9.0 + pause_w + 9.0 + new_w > avail {
                search_w = (avail - 9.0 - export_w - 9.0 - test_w - 9.0 - pause_w - 9.0 - new_w)
                    .max(120.0);
            }
        } else if actions_below {
            // Full-width row under the heading: fit it exactly, like stacked.
            search_w =
                search_w.min((header_w - 18.0 - export_w - test_w - pause_w - new_w).max(0.0));
        }
        let total = search_w + 9.0 + export_w + 9.0 + test_w + 9.0 + pause_w + 9.0 + new_w;
        let ax = if use_topbar {
            // Search anchors to the right action cluster (pinned to
            // the right edge), never floats centered: the gap belongs
            // between breadcrumb and search, not around the field.
            header_x + header_w - right_total - 16.0 - search_w
        } else if stacked || actions_below {
            header_x
        } else {
            (header_x + header_w - total).max(header_x)
        };
        let ay = if use_topbar {
            head_y - topbar_h + (topbar_h - 36.0) / 2.0
        } else if stacked {
            l.header.y + h1_lh + 14.0
        } else if actions_below {
            l.header.y + h1_lh + lede_h + 14.0
        } else if compact_head {
            l.header.y + (head_content_h - 36.0) / 2.0
        } else {
            l.header.y + head_content_h - 36.0
        };
        // Search is 32px tall, optically centered against the 36px buttons.
        l.search = R::new(ax, ay + 2.0, search_w, 32.0);
        let ew = if use_topbar { 36.0 } else { export_w };
        let tw = if use_topbar { 36.0 } else { test_w };
        let pw = if use_topbar { 36.0 } else { pause_w };
        let export_x = if use_topbar {
            header_x + header_w - right_total
        } else {
            l.search.right() + 9.0
        };
        l.btn_export = R::new(export_x, ay, ew, 36.0);
        let test_x = if use_topbar {
            l.btn_export.right() + 9.0
        } else {
            l.search.right() + 9.0 + ew + 9.0
        };
        l.btn_test = R::new(test_x, ay, tw, 36.0);
        l.btn_pause = R::new(l.btn_test.right() + 9.0, ay, pw, 36.0);
        l.btn_new = R::new(l.btn_pause.right() + 9.0, ay, new_w, 36.0);

        l.scroll = R::new(main_x, scroll_y, main_w, (h - scroll_y).max(0.0));

        // -------------------------------------------------------- scroll area
        let stats_mt = if compact_stats { 18.0 } else { 26.0 };
        let stat_gap = 12.0;
        let stat_h = if compact_stats { 118.0 } else { 132.0 };

        let content_x = main_x + pad;
        let full_w = (main_w - pad * 2.0).max(0.0);
        let stats_top0 = scroll_y + stats_mt;
        let queue_top0 = stats_top0 + stat_h + 12.0;
        let tabs_top0 = queue_top0 + 71.5 + 22.0;
        // `.bulk` is 49px tall (9+9 padding, 29px button, 2px border) and has a
        // 12px bottom margin; it only exists while something is selected.
        let bulk_h = if self.selected.is_empty() {
            0.0
        } else {
            49.0 + 12.0
        };
        let cards_top0 = tabs_top0 + 36.0 + 14.0 + bulk_h;
        let tail_h = cards_top0 - scroll_y;

        let idxs = self.visible(now);
        let empty = idxs.is_empty();

        // Chrome reserves a classic 12px scrollbar only when the content
        // overflows; the gutter narrows every child of `.scroll`.
        let mut content_w = (full_w - 12.0).max(0.0);
        let (mut cards, mut cards_h) = self.layout_cards(
            content_x,
            cards_top0,
            content_w,
            self.compact,
            now,
            &idxs,
            scale,
            stacked,
        );
        let mut content_h = tail_h + if empty { 260.0 } else { cards_h } + 48.0;
        if content_h <= l.scroll.h {
            content_w = full_w;
            let (c2, h2) = self.layout_cards(
                content_x,
                cards_top0,
                content_w,
                self.compact,
                now,
                &idxs,
                scale,
                stacked,
            );
            cards = c2;
            cards_h = h2;
            content_h = tail_h + if empty { 260.0 } else { cards_h } + 48.0;
        }

        let max_scroll = (content_h - l.scroll.h).max(0.0);
        self.page_scroll.clamp(max_scroll);
        let scroll = self.page_scroll.offset;
        if scroll > 0.0 && !empty {
            cards = self
                .layout_cards(
                    content_x,
                    cards_top0 - scroll,
                    content_w,
                    self.compact,
                    now,
                    &idxs,
                    scale,
                    stacked,
                )
                .0;
        }
        let stats_top = stats_top0 - scroll;
        let queue_top = queue_top0 - scroll;
        let tabs_top = tabs_top0 - scroll;
        let cards_top = cards_top0 - scroll;

        l.cards = cards;

        let col_w = (content_w - 2.0 * stat_gap) / 3.0;
        for i in 0..3 {
            l.stats.push(R::new(
                content_x + i as f32 * (col_w + stat_gap),
                stats_top,
                col_w,
                stat_h,
            ));
        }

        l.queue = R::new(content_x, queue_top, content_w, 71.5);

        // Text tabs (Fintrack sub-nav style): icon + label + count,
        // generous hit rects, no shell. Width = 8 pad + 14 icon + 6gap
        // + label + 6gap + count + 8 pad.
        let mut sum_bw = 0.0;
        let mut sx = content_x;
        for tab in Tab::ALL {
            let lw = self
                .text
                .measure(
                    tab.label(),
                    &sans_control(13.0, Weight::NORMAL, self.theme.muted),
                    scale,
                )
                .width;
            let count = self.count_for(tab, now).to_string();
            let cw2 = self
                .text
                .measure(
                    &count,
                    &sans_control(11.0, Weight::NORMAL, self.theme.faint),
                    scale,
                )
                .width;
            let bw = 8.0 + 14.0 + 6.0 + lw + 6.0 + cw2 + 8.0;
            l.tab_rects
                .push((tab, R::new(sx, tabs_top + 4.0, bw, 28.0)));
            sx += bw + 6.0;
            sum_bw += bw;
        }
        l.seg = R::new(content_x, tabs_top, sum_bw + 3.0 * 6.0, 36.0);

        let fold_label = if self.compact { "Unfold" } else { "Fold" };
        let fold_w = 16.0
            + 5.0
            + self
                .text
                .measure(
                    fold_label,
                    &sans_control(13.0, Weight::NORMAL, self.theme.muted),
                    scale,
                )
                .width;
        l.fold = R::new(
            content_x + content_w - fold_w,
            tabs_top + (36.0 - 19.5) / 2.0,
            fold_w,
            19.5,
        );

        if let Some(tag) = &self.tag {
            let hash = format!("#{tag}");
            let chip_style = sans_control(11.5, Weight::NORMAL, self.theme.blue);
            let tw = self.text.measure(&hash, &chip_style, scale).width;
            let xw = self.text.measure("\u{d7}", &chip_style, scale).width;
            let chip_w = 2.0 + 18.0 + tw + 5.0 + xw;
            l.tag_chip = Some(R::new(
                l.fold.x - 10.0 - chip_w,
                tabs_top + (36.0 - 25.25) / 2.0,
                chip_w,
                25.25,
            ));
        }

        if !self.selected.is_empty() {
            let bar = R::new(content_x, tabs_top + 36.0 + 14.0, content_w, 49.0);
            l.bulk = Some(bar);
            let row_y = bar.y + 1.0 + 9.0;
            let label = format!("{} selected", self.selected.len());
            let label_w = self
                .text
                .measure(&label, &sans(13.0, Weight::NORMAL, self.theme.ink), scale)
                .width;
            let mut bx = bar.x + 1.0 + 12.0 + label_w + 9.0;
            let del = if self.bulk_armed {
                "Confirm delete"
            } else {
                "Delete"
            };
            for (action, text) in [
                (Action::BulkDone, "Done"),
                (Action::BulkSnooze, "Snooze 10m"),
                (Action::BulkDelete, del),
            ] {
                let tw = self
                    .text
                    .measure(
                        text,
                        &sans_control(12.5, Weight::MEDIUM, self.theme.ink),
                        scale,
                    )
                    .width;
                let bw = tw + 20.0 + 2.0;
                l.bulk_buttons.push((action, R::new(bx, row_y, bw, 29.0)));
                bx += bw + 9.0;
            }
            let clear_w = self
                .text
                .measure(
                    "Clear",
                    &sans_control(13.0, Weight::NORMAL, self.theme.muted),
                    scale,
                )
                .width;
            l.bulk_buttons
                .push((Action::BulkClear, R::new(bx, row_y, clear_w, 29.0)));
        }

        if empty {
            // Capped, centered panel; when nothing scrolls it also
            // centers vertically in the scroll area instead of
            // floating under the tabs in tall windows.
            let ew = content_w.min(560.0);
            let ex = content_x + (content_w - ew) / 2.0;
            let ey = if max_scroll <= 0.0 {
                (scroll_y + (l.scroll.h - 260.0) / 2.0).max(cards_top)
            } else {
                cards_top
            };
            l.empty = Some(R::new(ex, ey, ew, 260.0));
            if self.reminders.is_empty() {
                let btn_w = 2.0
                    + 30.0
                    + 16.0
                    + 8.0
                    + self
                        .text
                        .measure(
                            "Create your first reminder",
                            &sans_control(13.5, Weight::MEDIUM, self.theme.ink),
                            scale,
                        )
                        .width;
                l.empty_btn = Some(R::new(
                    ex + (ew - btn_w) / 2.0,
                    ey + 72.0 + 21.0 + 10.0,
                    btn_w,
                    36.0,
                ));
            }
        }

        if max_scroll > 0.0 {
            let track = 12.0;
            let th = (l.scroll.h * l.scroll.h / content_h)
                .max(24.0)
                .min(l.scroll.h);
            let ty = l.scroll.y + scroll / max_scroll * (l.scroll.h - th);
            l.thumb = Some(R::new(l.scroll.right() - track, ty, track, th));
        }

        if let Some(dlg) = self.dialog.clone() {
            l.dialog = Some(self.layout_dialog(&dlg, w, h, scale, now, stacked));
        }

        l.toast = self.layout_toast(w, h, scale);

        l
    }

    /// `.toast`: centered above the bottom edge, one line plus a Dismiss link.
    fn layout_toast(&mut self, w: f32, h: f32, scale: f32) -> Option<(R, R)> {
        let (text, at) = self.toast.clone()?;
        if at.elapsed() >= std::time::Duration::from_secs(7) {
            self.toast = None;
            return None;
        }
        let t = self.theme;
        let style = sans(13.0, Weight::NORMAL, t.ink).line_height(1.5);
        let link = sans(13.0, Weight::NORMAL, t.muted).line_height(1.5);
        let max_w = w * 0.8;
        let tw = self
            .text
            .measure(&text, &style, scale)
            .width
            .min(max_w - 90.0);
        let dw = self.text.measure("Dismiss", &link, scale).width;
        let card_w = (tw + 16.0 + dw + 28.0).min(max_w);
        let card_h = 19.5 + 22.0 + 2.0;
        let card = R::new((w - card_w) / 2.0, h - 22.0 - card_h, card_w, card_h);
        let dismiss = R::new(card.right() - 14.0 - dw, card.y + 12.0, dw, 19.5);
        Some((card, dismiss))
    }
    ///
    /// `Settings.vue`: a 560px form of three fieldsets under the `.top` header.
    ///
    /// The whole page is one scroll container, so `.top` is indented by its own
    /// 32px padding and scrolls with the form.
    #[allow(clippy::too_many_arguments)] // CSS layout inputs.
    fn layout_settings(
        &mut self,
        main_x: f32,
        main_w: f32,
        scale: f32,
        view_h: f32,
        head_h: f32,
        h1_size: f32,
        head_pad_top: f32,
        top: f32,
        stacked: bool,
    ) -> (SettingsLayout, Option<R>) {
        let t = self.theme;
        let legend_h = 26.0;
        let text_h = 19.5;
        let field_h = 38.0;
        let label_h = text_h + 6.0 + field_h;
        let gap = 14.0;
        let form_gap = 20.0;
        let btn = |s: &mut Self, label: &str| {
            32.0 + s
                .text
                .measure(label, &sans_control(13.5, Weight::MEDIUM, t.ink), scale)
                .width
        };

        // The form is fixed at 560px, so its height can be measured before the
        // scrollbar gutter is known.
        // No section panels: plain flat form, titles sit on the canvas.
        let panel_pad = 0.0f32;
        let mut form_h = 26.0;
        form_h += panel_pad + legend_h + 10.0 + label_h + gap + label_h + panel_pad; // Defaults panel
        form_h += form_gap;
        form_h += panel_pad
            + legend_h
            + 10.0
            + label_h
            + gap
            + label_h
            + gap
            + label_h
            + gap
            + 18.75
            + gap
            + 36.0
            + panel_pad; // Notifications panel (+ quiet rows)
        form_h += form_gap;
        form_h += panel_pad + legend_h + 10.0 + 20.25 + gap + 36.0 + gap + 36.0 + panel_pad; // System panel (+ backup row)
        form_h += form_gap + 4.0 + 36.0; // actions

        // The error block sits between System and Save in placement, so its
        // height must count toward the scrollable range too — otherwise the
        // Save button can end up below the reachable scroll area.
        let error_h = match &self.settings_form.error {
            Some(err) => {
                let hh = self
                    .text
                    .measure(err, &sans(13.0, Weight::NORMAL, t.muted), scale)
                    .height;
                hh.max(19.5) + form_gap
            }
            None => 0.0,
        };
        form_h += error_h;

        let content_h = head_h + form_h + 48.0;
        let gutter = if content_h > view_h + 0.01 { 12.0 } else { 0.0 };
        let client_w = (main_w - gutter).max(0.0);
        let pad = if stacked {
            16.0
        } else {
            ((client_w - 1600.0) / 2.0).max(32.0)
        };
        let head_pad = if stacked { 16.0 } else { 32.0 };
        let form_x = main_x + pad;
        let top_w = (client_w - pad * 2.0).max(0.0);
        let form_w = top_w.min(560.0);

        let max_scroll = (content_h - view_h).max(0.0);
        self.settings_scroll.clamp(max_scroll);
        let scroll = self.settings_scroll.offset;

        let mut s = SettingsLayout {
            header: R::new(
                form_x + head_pad,
                top + head_pad_top - scroll,
                top_w - head_pad * 2.0,
                h1_size * 1.02,
            ),
            form_x,
            top_w,
            head_line: top + head_h - 1.0 - scroll,
            ..SettingsLayout::default()
        };
        let mut y = top + head_h + 26.0 - scroll;
        let inner_x = form_x + panel_pad;
        let inner_w = (form_w - panel_pad * 2.0).max(0.0);

        // Defaults panel.
        let _p_top = y;
        s.legend[0] = R::new(inner_x, y + panel_pad, inner_w, legend_h);
        y += panel_pad + legend_h + 10.0;
        s.label[0] = R::new(inner_x, y, inner_w, text_h);
        s.field[0] = R::new(inner_x, y + text_h + 6.0, inner_w, field_h);
        y += label_h + gap;
        s.label[1] = R::new(inner_x, y, inner_w, text_h);
        s.field[1] = R::new(inner_x, y + text_h + 6.0, inner_w, field_h);
        y += label_h;
        y += panel_pad + form_gap;

        // Notifications panel.
        let _p_top = y;
        s.legend[1] = R::new(inner_x, y + panel_pad, inner_w, legend_h);
        y += panel_pad + legend_h + 10.0;
        s.label[2] = R::new(inner_x, y, inner_w, text_h);
        s.field[2] = R::new(inner_x, y + text_h + 6.0, inner_w, field_h);
        y += label_h + gap;
        s.label[3] = R::new(inner_x, y, inner_w, text_h);
        s.field[3] = R::new(inner_x, y + text_h + 6.0, inner_w, field_h);
        y += label_h + gap;
        s.label[4] = R::new(inner_x, y, inner_w, text_h);
        s.field[4] = R::new(inner_x, y + text_h + 6.0, inner_w, field_h);
        y += label_h + gap;
        s.hint = Some(R::new(inner_x, y, inner_w, 18.75));
        y += 18.75 + gap;
        let tw = btn(self, "Send test notification");
        s.test = R::new(inner_x, y, tw, 36.0);
        y += 36.0;
        y += panel_pad + form_gap;

        // System panel.
        let _p_top = y;
        s.legend[2] = R::new(inner_x, y + panel_pad, inner_w, legend_h);
        y += panel_pad + legend_h + 10.0;
        s.auto_check = R::new(inner_x, y + (20.25 - 16.0) / 2.0, 16.0, 16.0);
        s.auto_label = R::new(inner_x + 26.0, y, inner_w - 26.0, 20.25);
        y += 20.25 + gap;
        let ow = btn(self, "Open data folder");
        s.open_dir = R::new(inner_x, y, ow, 36.0);
        y += 36.0 + gap;
        let bw = btn(self, "Export backup");
        s.backup = R::new(inner_x, y, bw, 36.0);
        let rw2 = btn(self, "Import backup");
        s.restore = R::new(inner_x + bw + 9.0, y, rw2, 36.0);
        y += 36.0;
        y += panel_pad + form_gap;

        if let Some(err) = &self.settings_form.error {
            let hh = self
                .text
                .measure(err, &sans(13.0, Weight::NORMAL, t.muted), scale)
                .height;
            s.error = Some(R::new(form_x, y, form_w, hh.max(19.5)));
            y += hh.max(19.5) + form_gap;
        }

        y += 4.0;
        let sw = btn(self, "Save");
        s.save = R::new(form_x, y, sw, 36.0);

        let thumb = if gutter > 0.0 {
            let track = R::new(main_x + main_w - 12.0, top, 12.0, view_h);
            let th = (view_h * view_h / content_h).max(24.0).min(view_h);
            let ty = if max_scroll > 0.0 {
                track.y + scroll / max_scroll * (track.h - th)
            } else {
                track.y
            };
            Some(R::new(track.x, ty, track.w, th))
        } else {
            None
        };

        (s, thumb)
    }

    /// `ReminderDialog.vue`: 440px modal, 24px padding, 14px row gap.
    fn layout_dialog(
        &mut self,
        d: &Dialog,
        w: f32,
        h: f32,
        scale: f32,
        now: DateTime<Local>,
        stacked: bool,
    ) -> DialogLayout {
        let t = self.theme;
        let pw = if stacked {
            w * 0.94
        } else {
            440.0f32.min(w * 0.94)
        };
        // 1px borders + 24px padding, plus the 12px scrollbar when the form
        // overflows (Chrome takes the gutter out of the content box).
        let base_cw = pw - 50.0;

        let head_h = 39.0;
        let spinner_h = 122.0;
        let summary_h = 18.75;
        let row_h = 38.0;
        let desc_h = 85.0;
        let check_h = 20.25;
        let gap = 14.0;
        // Persistent label row above each field (text + gap).
        let label_row = 25.5;

        // The "Next occurrence" link sits below the date field; reserve its
        // row (plus the usual gap after it) so Tags starts below it.
        let has_next = !d.date.text.trim().is_empty() && d.editing.is_none();
        let next_extra: f32 = if has_next { 25.5 } else { 0.0 };

        let mut ch: f32 = head_h
            + gap
            + spinner_h
            + gap
            + summary_h
            + gap
            + label_row
            + row_h
            + gap
            + label_row
            + desc_h
            + gap
            + label_row
            + row_h
            + gap
            + next_extra
            + label_row
            + row_h
            + gap
            + check_h
            + gap;
        if d.repeat {
            ch += 36.0 + gap;
        }
        ch += label_row + row_h + gap + label_row + row_h + gap + 4.0 + 36.0;

        let max_h: f32 = (h - 34.0).max(120.0);
        let panel_h: f32 = (ch + 50.0).min(max_h);
        let overflows = ch > panel_h - 50.0 + 0.01;
        let cw = if overflows { base_cw - 12.0 } else { base_cw };
        let px = ((w - pw) / 2.0).round();
        let py = ((h - panel_h) / 2.0).round();
        let inner = R::new(px + 25.0, py + 25.0, cw, panel_h - 50.0);
        let max_dscroll = (ch - inner.h).max(0.0);
        self.dialog_scroll.clamp(max_dscroll);
        let scroll = self.dialog_scroll.offset;
        let ox = inner.x;
        let mut y = inner.y - scroll;

        let mut dl = DialogLayout {
            panel: R::new(px, py, pw, panel_h),
            inner,
            content_h: ch,
            scroll,
            ..DialogLayout::default()
        };

        dl.h2 = R::new(ox, y, cw, head_h);
        if d.editing.is_some() {
            let label = if d.armed { "Confirm" } else { "" };
            let tw = self
                .text
                .measure(label, &sans_control(12.0, Weight::MEDIUM, t.red), scale)
                .width;
            let bw = if d.armed {
                9.0 + 16.0 + 6.0 + tw + 9.0
            } else {
                30.0
            };
            dl.del = Some(R::new(ox + cw - bw, y + 4.5, bw, 30.0));
        }
        y += head_h + gap;

        // Spinner: three 74px columns and the colon.
        let colon_w = self
            .text
            .measure(":", &sans_control(26.0, Weight::MEDIUM, t.faint), scale)
            .width;
        let row_w = 74.0 * 3.0 + 10.0 * 3.0 + colon_w;
        let mut cx = ox + (cw - row_w) / 2.0;
        let col_y = y + 6.0;
        for i in 0..3 {
            dl.chev_up[i] = R::new(cx + 6.0, col_y, 62.0, 24.0);
            dl.digit[i] = R::new(cx, col_y + 28.0, 74.0, 60.0);
            dl.chev_dn[i] = R::new(cx + 6.0, col_y + 92.0, 62.0, 24.0);
            cx += 74.0 + 10.0;
            if i == 0 {
                dl.colon = R::new(cx, y + 43.5, colon_w, 39.0);
                cx += colon_w + 10.0;
            }
        }
        y += spinner_h + gap;

        dl.summary = R::new(ox, y, cw, summary_h);
        y += summary_h + gap;

        let mut icon = |i: usize, x: f32, cy: f32| {
            dl.icon[i] = R::new(x, cy - 7.5, 15.0, 15.0);
        };

        // Title.
        y += label_row;
        icon(0, ox, y + 19.0);
        dl.field[0] = R::new(ox + 32.0, y, cw - 32.0, 38.0);
        y += 38.0 + gap;

        // Description: same gutter as every other row (icon at ox,
        // field at ox+32 full width). The old `.irow.top` cascade bug
        // indented this row by the settings header's 32px pad.
        y += label_row;
        icon(1, ox, y + desc_h / 2.0);
        dl.field[1] = R::new(ox + 32.0, y, cw - 32.0, desc_h);
        y += desc_h + gap;

        // Date.
        y += label_row;
        icon(2, ox, y + 19.0);
        dl.field[2] = R::new(ox + 32.0, y, cw - 32.0, 38.0);
        if has_next {
            dl.next = Some(R::new(ox + 32.0, y + 44.0, 120.0, 19.5));
        }
        y += 38.0 + gap + next_extra;

        // Tags.
        y += label_row;
        icon(3, ox, y + 19.0);
        dl.field[3] = R::new(ox + 32.0, y, cw - 32.0, 38.0);
        y += 38.0 + gap;

        // Repeat.
        dl.check = R::new(ox, y + (check_h - 16.0) / 2.0, 16.0, 16.0);
        let rw = self
            .text
            .measure("Repeat", &sans_control(13.5, Weight::NORMAL, t.ink), scale)
            .width;
        dl.repeat_label = R::new(ox + 26.0, y, rw, check_h);
        if d.repeat && d.kept.is_none() {
            // "every N (set from the CLI)" hint is not shown for day repeats.
        }
        y += check_h + gap;

        if d.repeat {
            // Weekly / Monthly mode pills on the same row as the Repeat label.
            let pill = |s: &mut Self, label: &str| {
                24.0 + s
                    .text
                    .measure(label, &sans_control(12.0, Weight::MEDIUM, t.ink), scale)
                    .width
            };
            let wy = y - check_h - gap;
            let ww = pill(self, "Weekly");
            let mw = pill(self, "Monthly");
            let px0 = ox + 26.0 + rw + 12.0;
            dl.mode_weekly = R::new(px0, wy + (check_h - 28.0) / 2.0, ww, 28.0);
            dl.mode_monthly = R::new(px0 + ww + 6.0, wy + (check_h - 28.0) / 2.0, mw, 28.0);
            if d.monthly {
                dl.month_note = Some(R::new(ox, y, cw, 36.0));
                y += 36.0 + gap;
            } else {
                let dw = (cw - 6.0 * 6.0) / 7.0;
                for i in 0..7 {
                    dl.days
                        .push(R::new(ox + i as f32 * (dw + 6.0), y, dw, 36.0));
                }
                y += 36.0 + gap;
            }
        }

        // Sound + preview.
        y += label_row;
        icon(4, ox, y + 19.0);
        dl.sound = R::new(ox + 32.0, y, cw - 32.0 - 36.0, 38.0);
        dl.play = R::new(ox + 32.0 + (cw - 32.0 - 36.0) + 6.0, y + 4.0, 30.0, 30.0);
        y += 38.0 + gap;

        // Snooze.
        y += label_row;
        icon(5, ox, y + 19.0);
        dl.snooze = R::new(ox + 32.0, y, cw - 32.0, 38.0);
        y += 38.0 + gap + 4.0;

        let save_w = 28.0
            + self
                .text
                .measure("Save", &sans_control(13.5, Weight::MEDIUM, t.ink), scale)
                .width;
        let cancel_w = 28.0
            + self
                .text
                .measure("Cancel", &sans_control(13.5, Weight::MEDIUM, t.ink), scale)
                .width;
        dl.save = R::new(ox + cw - save_w, y, save_w, 36.0);
        dl.cancel = R::new(ox + cw - save_w - 9.0 - cancel_w, y, cancel_w, 36.0);

        if let Some(k) = d.menu {
            let anchor = if k == 0 { dl.sound } else { dl.snooze };
            let items = if k == 0 {
                SOUNDS.len() + 1
            } else {
                SNOOZES.len()
            };
            let mh = items as f32 * 32.0 + 8.0;
            // Preferred below the anchor; flip above when the full menu
            // doesn't fit inside the panel (WinUI Auto placement), and
            // clamp inside the panel as a last resort. Never clip past
            // the panel edge over the footer.
            let below = anchor.bottom() + 4.0;
            let top = if below + mh <= dl.panel.bottom() - 8.0 {
                below
            } else if anchor.y - 4.0 - mh >= dl.panel.y + 8.0 {
                anchor.y - 4.0 - mh
            } else {
                (dl.panel.bottom() - 8.0 - mh).max(dl.panel.y + 8.0)
            };
            let menu = R::new(anchor.x, top, anchor.w, mh);
            let mut rects = Vec::with_capacity(items);
            for i in 0..items {
                rects.push(R::new(
                    menu.x + 4.0,
                    menu.y + 4.0 + i as f32 * 32.0,
                    menu.w - 8.0,
                    32.0,
                ));
            }
            dl.menu = Some((menu, rects));
            dl.menu_kind = k as u8;
        }

        if d.cal_open {
            let pad = 8.0;
            let head_h = 32.0;
            let week_h = 18.0;
            let cell_h = 30.0;
            let foot_h = 30.0;
            let wcal = 264.0;
            let hcal = pad + head_h + week_h + 6.0 * cell_h + foot_h + pad;
            let field = dl.field[2];
            // Prefer below the field, otherwise above it; always inside the panel.
            let x = (field.right() - wcal)
                .max(dl.panel.x + 8.0)
                .min(dl.panel.right() - 8.0 - wcal);
            let mut cy = field.bottom() + 6.0;
            if cy + hcal > dl.panel.bottom() - 8.0 {
                cy = field.y - 6.0 - hcal;
            }
            let y = cy.max(dl.panel.y + 8.0).min(dl.panel.bottom() - 8.0 - hcal);
            let panel = R::new(x.round(), y.round(), wcal, hcal);
            let inner_x = panel.x + pad;
            let head_y = panel.y + pad;
            let mut cal = CalendarLayout {
                panel,
                prev: R::new(inner_x, head_y, 28.0, head_h),
                next: R::new(panel.right() - pad - 28.0, head_y, 28.0, head_h),
                title: month_label(d.cal_year, d.cal_month),
                ..CalendarLayout::default()
            };
            let cw = (wcal - pad * 2.0) / 7.0;
            let grid_y = head_y + head_h + week_h;
            let offset = first_sunday_index(d.cal_year, d.cal_month) as usize;
            for day in 1..=days_in_month(d.cal_year, d.cal_month) {
                let idx = offset + day as usize - 1;
                let col = (idx % 7) as f32;
                let row = (idx / 7) as f32;
                cal.cells.push((
                    day,
                    R::new(inner_x + col * cw, grid_y + row * cell_h, cw, cell_h),
                ));
            }
            let foot_y = grid_y + 6.0 * cell_h + 2.0;
            cal.today = R::new(inner_x, foot_y, 56.0, 24.0);
            cal.clear = R::new(panel.right() - pad - 56.0, foot_y, 56.0, 24.0);
            dl.calendar = Some(cal);
        }

        let _ = now;
        dl
    }

    /// The filtered and sorted view, as indices into `reminders`.
    ///
    /// Mirrors `visible()` from `app/src/state.ts`: Upcoming hides fired
    /// reminders, Today additionally stops at the end of today, Done keeps only
    /// fired ones, and everything sorts by due (newest first in Done).
    fn visible(&self, now: DateTime<Local>) -> Vec<usize> {
        let end = now
            .date_naive()
            .and_hms_opt(23, 59, 59)
            .and_then(|n| Local.from_local_datetime(&n).single())
            .unwrap_or(now);
        let needle = self.search.text.trim().to_lowercase();
        let mut out: Vec<usize> = (0..self.reminders.len())
            .filter(|&i| {
                let r = &self.reminders[i];
                match self.tab {
                    Tab::Upcoming if r.fired => return false,
                    Tab::Today if r.fired || r.due > end => return false,
                    Tab::Done if !r.fired => return false,
                    _ => {}
                }
                if let Some(tag) = &self.tag {
                    if !r.tags.iter().any(|t| t == tag) {
                        return false;
                    }
                }
                needle.is_empty()
                    || r.message.to_lowercase().contains(&needle)
                    || r.tags.iter().any(|t| t.to_lowercase().contains(&needle))
            })
            .collect();
        if self.tab == Tab::Done {
            out.sort_by(|&a, &b| self.reminders[b].due.cmp(&self.reminders[a].due));
        } else {
            out.sort_by(|&a, &b| self.reminders[a].due.cmp(&self.reminders[b].due));
        }
        out
    }

    fn count_for(&self, tab: Tab, now: DateTime<Local>) -> usize {
        self.reminders
            .iter()
            .filter(|r| match tab {
                Tab::Upcoming => !r.fired,
                Tab::Today => !r.fired && r.due.date_naive() <= now.date_naive(),
                Tab::Done => r.fired,
                Tab::All => true,
            })
            .count()
    }

    /// `.cards { grid-template-columns: repeat(auto-fill, minmax(330px, 1fr)) }`
    #[allow(clippy::too_many_arguments)] // CSS layout inputs and shared row context.
    fn layout_cards(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        compact: bool,
        now: DateTime<Local>,
        idxs: &[usize],
        scale: f32,
        stacked: bool,
    ) -> (Vec<Card>, f32) {
        if idxs.is_empty() {
            return (Vec::new(), 0.0);
        }
        let gap = 12.0;
        let cols = if stacked {
            1
        } else {
            (((w + gap) / (330.0 + gap)).floor() as usize).max(1)
        };
        let col_w = (w - gap * (cols - 1) as f32) / cols as f32;

        let mut cards = Vec::with_capacity(idxs.len());
        let mut row_y = y;
        let mut i = 0;
        while i < idxs.len() {
            let end = (i + cols).min(idxs.len());
            let mut row: Vec<(Card, f32)> = Vec::with_capacity(end - i);
            for (k, idx) in idxs.iter().enumerate().take(end).skip(i) {
                let cx = x + (k - i) as f32 * (col_w + gap);
                let (card, h) = self.layout_card(*idx, cx, 0.0, col_w, compact, now, scale);
                row.push((card, h));
            }
            let row_h = row.iter().fold(0.0f32, |m, (_, h)| m.max(*h));
            for (mut card, _) in row {
                card.shift(0.0, row_y);
                cards.push(card);
            }
            row_y += row_h + gap;
            i = end;
        }
        let total = (row_y - y - gap).max(0.0);
        (cards, total)
    }

    /// Lays out one `.card`, including every child row, from the CSS box model.
    #[allow(clippy::too_many_arguments)] // Mirrors the CSS box model inputs.
    fn layout_card(
        &mut self,
        idx: usize,
        x: f32,
        y: f32,
        w: f32,
        compact: bool,
        now: DateTime<Local>,
        scale: f32,
    ) -> (Card, f32) {
        let r = self.reminders[idx].clone();
        let t = self.theme;
        let done = r.fired;
        let overdue = !r.fired && r.due < now;
        let status = if done {
            Status::Done
        } else if overdue {
            Status::Overdue
        } else {
            Status::Upcoming
        };
        let repeating = r.is_repeating();
        let selected = self.selected.contains(&r.id);

        let (border, pad) = (1.0, 16.0);
        let cx = x + border + pad;
        let cw = w - 2.0 * (border + pad);
        let mut yy = y + border + pad;

        let head_h = 21.75;
        let check = R::new(cx, yy + (head_h - 16.0) / 2.0, 16.0, 16.0);
        let title = R::new(cx + 24.0, yy, cw - 24.0, head_h);
        let title_y = yy;
        yy += head_h + 12.0;

        // `.card-actions`: a 33px pill floating over the end of the title.
        let acts: Vec<CardAction> = if !done || repeating {
            vec![
                CardAction::Snooze,
                CardAction::Done,
                CardAction::Edit,
                CardAction::Duplicate,
                CardAction::Remove,
            ]
        } else {
            vec![CardAction::Edit, CardAction::Duplicate, CardAction::Remove]
        };
        let n = acts.len() as f32;
        let box_w = 46.0 + n * 27.0 + (n - 1.0) + 3.0;
        let box_x = (x + w - 14.0) - box_w;
        let box_y = title_y + head_h / 2.0 - 16.5;
        let actions = R::new(box_x, box_y, box_w, 33.0);
        let mut action_rects = Vec::with_capacity(acts.len());
        for (k, a) in acts.iter().enumerate() {
            action_rects.push((
                *a,
                R::new(box_x + 46.0 + k as f32 * 28.0, box_y + 3.0, 27.0, 27.0),
            ));
        }

        // Chips: status pill, then the calendar, repeat, sound and tag chips.
        let status_text = match status {
            Status::Done => "Done",
            Status::Overdue => "Overdue",
            Status::Upcoming => "Upcoming",
        };
        let mut items: Vec<(ChipKind, String, bool, bool)> = Vec::new();
        items.push((ChipKind::Pill, status_text.to_string(), false, false));
        items.push((ChipKind::Calendar, when_label(r.due, now), false, true));
        if repeating {
            items.push((ChipKind::Repeat, repeat_label(&r), false, true));
        }
        items.push((
            ChipKind::Sound,
            match r.sound.strip_prefix("custom:") {
                Some(p) => std::path::Path::new(p)
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| r.sound.clone()),
                None => r.sound.clone(),
            },
            false,
            true,
        ));
        for tag in &r.tags {
            items.push((ChipKind::Tag, format!("#{tag}"), true, false));
        }

        let mut chips = Vec::with_capacity(items.len());
        let mut row_y = yy;
        let mut chip_x = cx;
        let mut row_h = 0.0f32;
        let mut bottom = yy;
        for (kind, text, hot, icon) in items {
            let style = match kind {
                ChipKind::Pill => TextStyle::new(Family::Name(SANS_NAME), 11.0, t.muted)
                    .weight(Weight::MEDIUM)
                    .tracking_px(0.11)
                    .line_height(1.5),
                _ => {
                    body(11.5, Weight::NORMAL, if hot { t.blue } else { t.muted }).line_height(1.5)
                }
            };
            let tw = self.text.measure(&text, &style, scale).width;
            let icon_w = if icon { 17.0 } else { 0.0 };
            let item_w = 20.0 + icon_w + tw;
            if chip_x > cx && chip_x + item_w > cx + cw + 0.01 {
                row_y += row_h + 6.0;
                chip_x = cx;
                row_h = 0.0;
            }
            let h_item = if matches!(kind, ChipKind::Pill) {
                24.5
            } else {
                25.25
            };
            chips.push(Chip {
                rect: R::new(chip_x, row_y + (25.25 - h_item) / 2.0, item_w, h_item),
                kind,
                text,
                hot,
            });
            row_h = row_h.max(25.25);
            bottom = bottom.max(row_y + 25.25);
            chip_x += item_w + 6.0;
        }
        let chips_h = (bottom - yy).max(25.25);
        yy += chips_h + 12.0;

        // `.nums`: a 1px grid with three inset cells.
        let (nums, cells) = if compact {
            (None, Vec::new())
        } else {
            let rect = R::new(cx, yy, cw, 60.75);
            let cell_w = (cw - 6.0) / 3.0;
            let cells = (0..3)
                .map(|i| {
                    R::new(
                        cx + 2.0 + i as f32 * (cell_w + 1.0),
                        yy + 2.0,
                        cell_w,
                        56.75,
                    )
                })
                .collect();
            yy += 60.75 + 12.0;
            (Some(rect), cells)
        };

        // `.inner`: description box.
        let (inner, desc_rect, desc, desc_none) = if compact {
            (None, None, String::new(), false)
        } else {
            let none = r.description.is_empty();
            let text = if none {
                "No description".to_string()
            } else {
                r.description.clone()
            };
            let style = body(14.0, Weight::NORMAL, if none { t.faint } else { t.muted })
                .line_height(1.55)
                .wrap(true)
                .max_width(cw - 26.0);
            // Clamp to 4 lines so a long description cannot make a giant
            // card (toasts clamp to 2; cards now clamp too).
            let text = if none {
                text
            } else {
                self.clamp_lines(&text, &style, 4, scale)
            };
            let m = self.text.measure(&text, &style, scale);
            let th = m.height.max(20.15);
            let h = th + 22.0;
            let inner = R::new(cx, yy, cw, h);
            let desc_rect = R::new(cx + 13.0, yy + 11.0, cw - 26.0, th);
            yy += h + 12.0;
            (Some(inner), Some(desc_rect), text, none)
        };

        // `.card-foot`: the mini snooze buttons are right-aligned.
        let specs = [
            (Mini::Plus10m, "+10m"),
            (Mini::Plus1h, "+1h"),
            (Mini::Tomorrow, "Tomorrow"),
        ];
        let mut widths = [0.0f32; 3];
        for (i, (_, label)) in specs.iter().enumerate() {
            widths[i] = 20.0
                + self
                    .text
                    .measure(label, &sans_control(11.5, Weight::NORMAL, t.muted), scale)
                    .width;
        }
        let total_w: f32 = widths.iter().sum::<f32>() + 8.0 * 2.0;
        let mut mx = cx + cw - total_w;
        let mut minis = Vec::with_capacity(3);
        for ((mini, _), mw) in specs.iter().zip(widths.iter()) {
            minis.push((*mini, R::new(mx, yy + 2.0, *mw, 27.25)));
            mx += *mw + 8.0;
        }
        yy += 29.25;

        let card_h = yy + border + pad - y;
        let time = r.due.format("%I:%M %p").to_string();
        let countdown = if done {
            "done".to_string()
        } else {
            rel(r.due, now)
                .trim_start_matches("in ")
                .trim_end_matches(" overdue")
                .to_string()
        };
        let card = Card {
            id: r.id,
            rect: R::new(x, y, w, card_h),
            check,
            title,
            title_text: r.message.clone(),
            actions,
            action_rects,
            chips,
            nums,
            cells,
            inner,
            desc_rect,
            desc,
            desc_none,
            minis,
            status,
            overdue,
            done,
            selected,
            time,
            countdown,
            snoozed: r.snoozed_count.to_string(),
        };
        (card, card_h)
    }

    pub fn draw(&mut self, c: &mut Canvas, l: &Layout, now: DateTime<Local>) {
        self.caret_drawn_on = self.caret_on();
        self.ensure_chrome(c, l);
        if let Some(chrome) = &self.chrome {
            if chrome.pixmap.width() == c.pixmap.width()
                && chrome.pixmap.height() == c.pixmap.height()
            {
                c.pixmap.data_mut().copy_from_slice(chrome.pixmap.data());
            }
        }

        if self.view_settings {
            self.draw_settings(c, l);
            // `.main` (and its `.scroll`) clips at the top bar on narrow layouts.
            if l.stacked {
                if let Some(chrome) = &self.chrome {
                    let band = ((STACK_TOP * c.scale).round() as u32).min(c.height());
                    c.copy_band(&chrome.pixmap, 0, band, 0, c.width());
                }
            }
        } else {
            self.draw_content(c, l, now);
            // `.scroll` clips its content at the header's bottom edge.
            if let Some(chrome) = &self.chrome {
                let band = ((l.head.bottom() * c.scale).round() as u32).min(c.height());
                let x0 = if l.stacked {
                    0
                } else {
                    (SIDEBAR * c.scale).round() as u32
                };
                c.copy_band(&chrome.pixmap, 0, band, x0, c.width());
            }
        }
        self.draw_sidebar(c, l, now);
        if !self.view_settings {
            self.draw_header(c, l);
        }
        self.draw_scrollbar(c, l);

        if self.dialog.is_some() {
            self.draw_dialog(c, l, now);
        }
        self.draw_toast(c, l);
    }

    // ---------------------------------------------------------------- sidebar

    fn draw_sidebar(&mut self, c: &mut Canvas, l: &Layout, now: DateTime<Local>) {
        let t = self.theme;
        let hover = self.hover.clone();

        if hover == Some(Action::Brand) {
            c.fill_rr(l.brand, 10.0, t.hover);
        }

        let logo_px = (20.0 * c.scale).round().max(1.0) as u32;
        if self.logo_px != logo_px {
            if let Some(src) = &self.logo_src {
                self.logo = crate::gfx::downscale(src, logo_px, logo_px);
                self.logo_px = logo_px;
            }
        }
        if let Some(logo) = &self.logo {
            let pad = if l.stacked { 6.0 } else { 8.0 };
            c.blit(
                logo,
                ((l.brand.x + pad) * c.scale).round() as i32,
                ((l.brand.y + 9.0) * c.scale).round() as i32,
            );
        }
        let pad = if l.stacked { 6.0 } else { 8.0 };
        let style = sans(16.0, Weight::SEMIBOLD, t.ink).tracking(-0.03);
        self.text.draw(
            c,
            l.brand.x + pad + 20.0 + 9.0,
            l.brand.y + (38.0 - 24.0) / 2.0,
            "Remind",
            &style,
        );

        if l.stacked {
            let active = !self.view_settings;
            nav_pill(c, t, l.nav_dash, active, hover == Some(Action::Dashboard));
            self.nav_row(c, l.nav_dash, "grid", "Dashboard", None, active);

            let settings_active = self.view_settings;
            nav_pill(
                c,
                t,
                l.nav_settings,
                settings_active,
                hover == Some(Action::Settings),
            );
            self.nav_row(
                c,
                l.nav_settings,
                "sliders",
                "Settings",
                None,
                settings_active,
            );

            for (name, r) in &l.tags {
                let on = hover == Some(Action::Tag(name.clone()));
                nav_pill(c, t, *r, false, on);
                self.nav_row(c, *r, "tag", name, None, false);
            }
            return;
        }

        let active = !self.view_settings;
        // Fill belongs to the active Views row; Dashboard keeps only
        // the ink label so two rows never highlight at once.
        nav_pill(c, t, l.nav_dash, false, hover == Some(Action::Dashboard));
        self.nav_row(
            c,
            l.nav_dash,
            "grid",
            "Dashboard",
            Some(self.reminders.iter().filter(|r| !r.fired).count()),
            active,
        );

        // Views section: the four tabs as nav rows with live counts.
        let st = self.stats(now);
        let section_label = sans(10.5, Weight::MEDIUM, t.faint).tracking(0.12);
        if let Some((_, first)) = l.nav_views.first() {
            self.text
                .draw(c, 21.0, first.y - 24.0, "VIEWS", &section_label);
        }
        for (tab, r) in &l.nav_views {
            let row_active = !self.view_settings && self.tab == *tab;
            nav_pill(c, t, *r, row_active, hover == Some(Action::Tab(*tab)));
            let (icon, count) = match tab {
                Tab::Upcoming => ("clock", st.upcoming),
                Tab::Today => ("calendar", st.today),
                Tab::Done => ("check", st.done),
                Tab::All => ("layers", st.total),
            };
            self.nav_row(c, *r, icon, tab.label(), Some(count), row_active);
        }

        if !l.tags.is_empty() {
            if let Some((_, first)) = l.tags.first() {
                self.text
                    .draw(c, 21.0, first.y - 24.0, "TAGS", &section_label);
            }
            for (name, r) in &l.tags {
                let count = self
                    .reminders
                    .iter()
                    .filter(|x| x.tags.contains(name))
                    .count();
                let on = hover == Some(Action::Tag(name.clone()));
                nav_pill(c, t, *r, false, on);
                self.nav_row(c, *r, "tag", name, Some(count), false);
            }
        }

        // Settings pinned above the next-reminder card.
        let settings_active = self.view_settings;
        nav_pill(
            c,
            t,
            l.nav_settings,
            settings_active,
            hover == Some(Action::Settings),
        );
        self.nav_row(
            c,
            l.nav_settings,
            "sliders",
            "Settings",
            None,
            settings_active,
        );

        if let (Some(r), Some(next)) = (
            l.next_block,
            self.reminders
                .iter()
                .filter(|r| !r.fired)
                .min_by_key(|r| r.due),
        ) {
            boxed(c, r, 10.0, t.wash(0.02), t.line);
            let av = R::new(r.x + 10.0, r.y + (r.h - 32.0) / 2.0, 32.0, 32.0);
            boxed(c, av, 8.0, t.wash(0.05), t.line);
            icons::draw(c, "bell", av.x + 8.0, av.y + 8.0, 16.0, t.muted);
            let msg = sans(13.0, Weight::MEDIUM, t.ink)
                .ellipsis(true)
                .max_width(r.w - 64.0);
            self.text
                .draw(c, r.x + 52.0, r.y + 9.0, &next.message, &msg);
            let rel_style = sans(12.0, Weight::NORMAL, t.muted);
            self.text.draw(
                c,
                r.x + 52.0,
                r.y + 9.0 + 19.5,
                &rel(next.due, now),
                &rel_style,
            );
        }
    }

    fn nav_row(
        &mut self,
        c: &mut Canvas,
        r: R,
        icon: &str,
        label: &str,
        count: Option<usize>,
        active: bool,
    ) {
        let t = self.theme;
        let color = if active { t.ink } else { t.muted };
        icons::draw(
            c,
            icon,
            r.x + 9.0,
            r.center_y() - 7.5,
            15.0,
            fade(color, 0.85),
        );
        let style = sans_control(13.5, Weight(450), color);
        self.text.draw(
            c,
            r.x + 9.0 + 15.0 + 10.0,
            r.y + (34.0 - 20.25) / 2.0,
            label,
            &style,
        );
        if let Some(n) = count {
            let cs = sans_control(11.5, Weight::NORMAL, t.faint);
            self.text.draw_right(
                c,
                r.right() - 9.0,
                r.y + (34.0 - 17.25) / 2.0,
                &n.to_string(),
                &cs,
            );
        }
    }

    // ----------------------------------------------------------------- header

    /// Breadcrumb topbar (Fintrack-style): icon-box + section ›
    /// icon-box + page, hairline along the bottom. Painted in both
    /// views; search/actions only exist on the dashboard path.
    fn draw_topbar(&mut self, c: &mut Canvas, l: &Layout) {
        if l.topbar_h <= 0.0 {
            return;
        }
        let t = self.theme;
        let bar = R::new(l.head.x, l.head.y - l.topbar_h, l.head.w, l.topbar_h);
        c.hline(bar.x, bar.bottom() - 1.0, bar.w, t.line);
        let cy = bar.y + bar.h / 2.0;
        // Align with the sidebar's 16px content inset, not the
        // wider page pad used by the title/cards below.
        let mut x = l.head.x + 16.0;
        let first = sans_control(12.5, Weight::NORMAL, t.muted);
        let second_style = sans_control(12.5, Weight::MEDIUM, t.ink);
        for (icon, label, style) in [
            ("layers", "Remind", &first),
            (
                if self.view_settings {
                    "sliders"
                } else {
                    "grid"
                },
                if self.view_settings {
                    "Settings"
                } else {
                    "Dashboard"
                },
                &second_style,
            ),
        ] {
            let bx = R::new(x, cy - 12.0, 24.0, 24.0);
            boxed(c, bx, 7.0, t.wash(0.04), t.line);
            icons::draw(c, icon, bx.x + 5.5, bx.y + 5.5, 13.0, t.muted);
            let tw = self.text.measure(label, style, c.scale).width;
            self.text.draw(c, bx.right() + 6.0, cy - 8.5, label, style);
            x = bx.right() + 6.0 + tw + 8.0;
            if label == "Remind" {
                self.text.draw(c, x, cy - 8.5, "\u{203a}", &first);
                x += 16.0;
            }
        }
    }

    fn draw_header(&mut self, c: &mut Canvas, l: &Layout) {
        self.draw_topbar(c, l);
        let t = self.theme;
        let style = serif(l.h1_size, t.ink).line_height(1.02);
        self.text
            .draw(c, l.header.x, l.header.y, "Dashboard", &style);
        if l.lede {
            let lede = sans(14.0, Weight::NORMAL, t.muted).line_height(20.0 / 14.0);
            self.text.draw(
                c,
                l.header.x,
                l.header.y + l.h1_size * 1.02 + 8.0,
                "Your upcoming reminders, at a glance.",
                &lede,
            );
        }

        let t = self.theme;
        let search_hot = matches!(self.hover, Some(Action::Search(_)));
        // Focus = 1px ring-colored border only. The old halo + 2px
        // offset solid ring read as a thick outline; the border swap
        // is enough (ring token is ≥3:1 on both themes).
        boxed(
            c,
            l.search,
            8.0,
            // Solid fill: a translucent wash let the header gradient
            // bleed through and read as a washed-out gray field.
            t.raise,
            if self.search_focus {
                t.ring
            } else if search_hot {
                t.line_strong
            } else {
                t.line
            },
        );
        let icon = 14.0;
        icons::draw(
            c,
            "search",
            l.search.x + 11.0,
            l.search.y + (l.search.h - icon) / 2.0,
            icon,
            t.faint,
        );
        let text_x = l.search.x + 11.0 + icon + 7.0;
        let text_y = l.search.y + (l.search.h - 20.25) / 2.0;
        let style = sans_control(13.5, Weight::NORMAL, t.ink);
        let mut caret_rel = 0.0f32;
        if self.search.text.is_empty() {
            // Shortcut hint yields when the field is too narrow for
            // both the placeholder and the chip at readable widths.
            let show_chip = l.topbar_h > 0.0 && !self.search_focus && l.search.w >= 210.0;
            let ph = sans_control(13.5, Weight::NORMAL, t.faint)
                .ellipsis(true)
                .max_width(
                    (l.search.w - (text_x - l.search.x) - if show_chip { 68.0 } else { 13.0 })
                        .max(40.0),
                );
            self.text
                .draw(c, text_x, text_y, "Search reminders...", &ph);
            // ⌘K-style shortcut hint at the field's right edge.
            if show_chip {
                // ⌘ is drawn as a vector icon, not a text glyph:
                // U+2318 is absent from Inter/Segoe UI, and at MEDIUM
                // weight cosmic-text's fallback weight filter skips
                // Segoe UI Symbol and lands on Yu Gothic Medium —
                // an oversized CJK glyph squished over the F.
                // Icon + separate F text is deterministic.
                let hs = sans_control(10.5, Weight::MEDIUM, t.faint);
                let tw = self.text.measure("F", &hs, c.scale).width;
                let content_w = 11.0 + 3.0 + tw;
                let chip = R::new(
                    l.search.right() - 10.0 - (content_w + 16.0),
                    l.search.y + (l.search.h - 20.0) / 2.0,
                    content_w + 16.0,
                    20.0,
                );
                boxed(c, chip, 5.0, t.wash(0.05), t.line);
                let start_x = chip.x + (chip.w - content_w) / 2.0;
                icons::draw(
                    c,
                    "command",
                    start_x,
                    chip.y + (chip.h - 11.0) / 2.0,
                    11.0,
                    t.faint,
                );
                self.text
                    .draw_centered_cap(c, start_x + 14.0, chip, "F", &hs);
            }
        } else {
            // Inner width: text starts after the icon, ends 13px before the
            // right edge, mirroring the field padding.
            let inner_w = (l.search.right() - 13.0 - text_x).max(0.0);
            let search_text = self.search.text.clone();
            let search_caret = self.search.caret;
            let (visible, shift, rel) =
                self.hscroll_window(&search_text, Some(search_caret), &style, c.scale, inner_w);
            caret_rel = rel;
            if let Some((s, e)) = self.search.selection() {
                let caret_w = {
                    let pre: String = search_text.chars().take(search_caret).collect();
                    self.text.measure(&pre, &style, c.scale).width
                };
                let offset_s = (caret_w - rel).max(0.0);
                let mut w_of = |n: usize| {
                    let pre: String = search_text.chars().take(n).collect();
                    self.text.measure(&pre, &style, c.scale).width
                };
                let x0 = (text_x + w_of(s) - offset_s).max(text_x);
                let x1 = (text_x + w_of(e) - offset_s).min(text_x + inner_w);
                if x1 > x0 {
                    c.fill(R::new(x0, text_y, x1 - x0, 20.25), t.brand_bg);
                }
            }
            self.text.draw(c, text_x + shift, text_y, &visible, &style);
        }
        if self.search_focus && self.caret_on() {
            c.fill(
                R::new(
                    text_x + caret_rel,
                    l.search.y + (l.search.h - 18.0) / 2.0,
                    1.0,
                    18.0,
                ),
                t.ink,
            );
        }

        if l.btn_test.w < 48.0 {
            self.icon_button(
                c,
                l.btn_export,
                "export",
                false,
                self.hover == Some(Action::SetBackup),
            );
            self.icon_button(
                c,
                l.btn_test,
                "bell",
                false,
                self.hover == Some(Action::Test),
            );
            self.icon_button(
                c,
                l.btn_pause,
                if self.paused { "play" } else { "pause" },
                self.paused,
                self.hover == Some(Action::TogglePause),
            );
        } else {
            self.button(
                c,
                l.btn_export,
                "export",
                "Export",
                false,
                self.hover == Some(Action::SetBackup),
            );
            self.button(
                c,
                l.btn_test,
                "bell",
                "Test",
                false,
                self.hover == Some(Action::Test),
            );
            self.button(
                c,
                l.btn_pause,
                if self.paused { "play" } else { "pause" },
                if self.paused { "Resume" } else { "Pause" },
                self.paused,
                self.hover == Some(Action::TogglePause),
            );
        }
        self.button(
            c,
            l.btn_new,
            "plus",
            "New reminder",
            true,
            self.hover == Some(Action::New),
        );
    }

    /// Icon-only header button (topbar mode): centered 16px glyph,
    /// plain chrome or primary gradient when `primary` (paused state).
    fn icon_button(&mut self, c: &mut Canvas, r: R, icon: &str, primary: bool, hovered: bool) {
        let t = self.theme;
        if primary {
            button_chrome_primary(
                c,
                r,
                8.0,
                t.primary_top(),
                t.primary_bottom(),
                t.primary_border(),
            );
            icons::draw(
                c,
                icon,
                r.x + (r.w - 16.0) / 2.0,
                r.y + (r.h - 16.0) / 2.0,
                16.0,
                Color::WHITE,
            );
        } else {
            button_chrome_plain(
                c,
                r,
                8.0,
                t.wash(if hovered { 0.06 } else { 0.02 }),
                if hovered { t.wash(0.22) } else { t.line },
            );
            icons::draw(
                c,
                icon,
                r.x + (r.w - 16.0) / 2.0,
                r.y + (r.h - 16.0) / 2.0,
                16.0,
                t.ink,
            );
        }
    }

    fn button(
        &mut self,
        c: &mut Canvas,
        r: R,
        icon: &str,
        label: &str,
        primary: bool,
        hovered: bool,
    ) {
        let t = self.theme;
        if primary {
            let (top, bottom) = if hovered {
                (rgb(0x2f6fe0), rgb(0x1d55d8))
            } else {
                (t.primary_top(), t.primary_bottom())
            };
            button_chrome_primary(
                c,
                r,
                8.0,
                top,
                bottom,
                if hovered {
                    rgba(150, 195, 255, 0.7)
                } else {
                    t.primary_border()
                },
            );
        } else {
            button_chrome_plain(
                c,
                r,
                8.0,
                t.wash(if hovered { 0.06 } else { 0.02 }),
                if hovered { t.wash(0.22) } else { t.line },
            );
        }

        let fg = if primary { Color::WHITE } else { t.ink };
        let style = sans_control(13.5, Weight::MEDIUM, fg);
        let icon_x = r.x + 16.0;
        icons::draw(c, icon, icon_x, r.center_y() - 8.0, 16.0, fg);
        // Cap-height centered so the label sits optically centered with
        // the icon instead of 1px low (line-box centering artifact).
        self.text
            .draw_centered_cap(c, icon_x + 16.0 + 8.0, r, label, &style);
    }

    /// `.btn.small`, with the `.danger` variant used by Confirm delete.
    fn small_button(&mut self, c: &mut Canvas, r: R, label: &str, danger: bool, hovered: bool) {
        let t = self.theme;
        let (fg, border) = if danger {
            (
                t.red,
                if hovered {
                    rgba(255, 120, 125, 0.45)
                } else {
                    rgba(255, 120, 125, 0.3)
                },
            )
        } else {
            (t.ink, if hovered { t.wash(0.22) } else { t.line_strong })
        };
        let bg = if hovered {
            if danger {
                t.red_bg
            } else {
                t.wash(0.06)
            }
        } else {
            t.wash(0.02)
        };
        button_chrome_plain(c, r, 9.0, bg, border);
        let style = sans_control(12.5, Weight::MEDIUM, fg).line_height(1.5);
        let m = self.text.measure(label, &style, c.scale);
        self.text
            .draw_centered_cap(c, r.x + (r.w - m.width) / 2.0, r, label, &style);
    }

    // ---------------------------------------------------------------- content

    fn draw_content(&mut self, c: &mut Canvas, l: &Layout, now: DateTime<Local>) {
        let t = self.theme;
        let s = self.stats(now);
        let compact = l.compact_stats;

        let next = self
            .reminders
            .iter()
            .filter(|r| !r.fired)
            .min_by_key(|r| r.due);
        let next_in = match next {
            Some(r) => rel(r.due, now)
                .trim_start_matches("in ")
                .trim_end_matches(" overdue")
                .to_string(),
            None => "—".to_string(),
        };
        let next_late = next.is_some_and(|r| r.due < now);

        // Fintrack-style stat cards: icon+label row with a delta pill,
        // big numeral, sub-label, and a real-data viz along the bottom
        // (created-history ticks / next-7-days due bars / time-to-due
        // progress bar). Three cards: Active, Due today, Next up.
        let next_title = next
            .map(|r| r.message.clone())
            .unwrap_or_else(|| "Nothing scheduled".into());
        let next_tag = next.and_then(|r| r.tags.first().cloned());
        let created_ticks: Vec<usize> = (0..14)
            .map(|d| {
                let day = now.date_naive() - chrono::Duration::days(13 - d);
                self.reminders
                    .iter()
                    .filter(|r| r.created.is_some_and(|c| c.date_naive() == day))
                    .count()
            })
            .collect();
        let due_bars: Vec<usize> = (0..7)
            .map(|d| {
                let day = now.date_naive() + chrono::Duration::days(d);
                self.reminders
                    .iter()
                    .filter(|r| !r.fired && r.due.date_naive() == day)
                    .count()
            })
            .collect();
        let progress = match next {
            Some(r) if r.due < now => 1.0f32,
            Some(r) => match r.created {
                Some(created) if r.due > created => ((now - created).num_seconds() as f32
                    / (r.due - created).num_seconds() as f32)
                    .clamp(0.0, 1.0),
                _ => 0.0,
            },
            None => 0.0,
        };

        struct StatCard {
            icon: &'static str,
            label: &'static str,
            value: String,
            sub: String,
            sub_red: bool,
            pill: String,
            pill_bg: Color,
            pill_fg: Color,
        }
        let cards = [
            StatCard {
                icon: "layers",
                label: "Active",
                value: s.active.to_string(),
                sub: format!("{} repeating \u{b7} {} total", s.repeating, s.total),
                sub_red: false,
                pill: format!("{} today", s.today),
                pill_bg: t.blue_bg,
                pill_fg: t.blue,
            },
            StatCard {
                icon: "clock",
                label: "Due today",
                value: s.today.to_string(),
                sub: if s.overdue > 0 {
                    format!("{} overdue", s.overdue)
                } else {
                    "All on time".into()
                },
                sub_red: s.overdue > 0,
                pill: if s.overdue > 0 {
                    format!("{} late", s.overdue)
                } else {
                    "On track".into()
                },
                pill_bg: if s.overdue > 0 { t.red_bg } else { t.green_bg },
                pill_fg: if s.overdue > 0 { t.red } else { t.green },
            },
            StatCard {
                icon: "bell",
                label: "Next up",
                value: next_in.clone(),
                sub: next_title,
                sub_red: next_late,
                pill: next_tag
                    .map(|tag| format!("#{tag}"))
                    .unwrap_or_else(|| "Scheduled".into()),
                pill_bg: if next_late { t.red_bg } else { t.brand_bg },
                pill_fg: if next_late { t.red } else { t.blue },
            },
        ];

        for (i, r) in l.stats.iter().enumerate() {
            let card = &cards[i];
            panel(c, &t, *r, 10.0);

            let ic = R::new(r.x + 16.0, r.y + 14.0, 26.0, 26.0);
            boxed(c, ic, 8.0, t.wash(0.035), t.line);
            icons::draw(c, card.icon, ic.x + 6.0, ic.y + 6.0, 14.0, fade(t.ink, 0.9));
            let lstyle = sans(12.5, Weight::MEDIUM, t.muted).line_height(1.5);
            self.text
                .draw(c, ic.right() + 10.0, r.y + 17.0, card.label, &lstyle);

            if r.w >= 160.0 {
                let pstyle = sans(11.0, Weight::MEDIUM, card.pill_fg);
                let tw = self.text.measure(&card.pill, &pstyle, c.scale).width;
                let pr = R::new(r.right() - 16.0 - (tw + 16.0), r.y + 16.0, tw + 16.0, 22.0);
                c.fill_rr(pr, 11.0, card.pill_bg);
                self.text
                    .draw(c, pr.x + 8.0, pr.y + 2.0, &card.pill, &pstyle);
            }

            let vsize = if compact { 24.0 } else { 30.0 };
            let vstyle = sans(vsize, Weight::MEDIUM, t.ink).line_height(1.1);
            self.text
                .draw(c, r.x + 16.0, r.y + 46.0, &card.value, &vstyle);

            let sstyle = sans(
                12.0,
                Weight::NORMAL,
                if card.sub_red { t.red } else { t.muted },
            )
            .line_height(1.5)
            .ellipsis(true)
            .max_width(r.w - 32.0);
            self.text
                .draw(c, r.x + 16.0, r.y + 82.0, &card.sub, &sstyle);

            // Bottom viz, from real reminder data.
            let viz_base = r.bottom() - 14.0;
            let avail = r.w - 32.0;
            match i {
                0 => {
                    let n = created_ticks.len() as f32;
                    let step = avail / n;
                    let barw = (step - 2.0).clamp(2.0, 5.0);
                    let maxv = created_ticks.iter().copied().max().unwrap_or(0) as f32;
                    for (j, v) in created_ticks.iter().enumerate() {
                        let h = 4.0 + (*v as f32 / maxv.max(1.0)) * 10.0;
                        let col = if j + 1 == created_ticks.len() {
                            t.brand
                        } else {
                            fade(t.brand, 0.5)
                        };
                        c.fill_rr(
                            R::new(r.x + 16.0 + j as f32 * step, viz_base - h, barw, h),
                            2.0,
                            col,
                        );
                    }
                }
                1 => {
                    let n = due_bars.len() as f32;
                    let step = avail / n;
                    let barw = (step - 4.0).clamp(3.0, 10.0);
                    let maxv = due_bars.iter().copied().max().unwrap_or(0) as f32;
                    for (j, v) in due_bars.iter().enumerate() {
                        let h = 4.0 + (*v as f32 / maxv.max(1.0)) * 14.0;
                        let col = if j == 0 {
                            if s.overdue > 0 {
                                t.red
                            } else {
                                t.brand
                            }
                        } else {
                            t.wash(0.28)
                        };
                        c.fill_rr(
                            R::new(r.x + 16.0 + j as f32 * step, viz_base - h, barw, h),
                            2.0,
                            col,
                        );
                    }
                }
                _ => {
                    let track = R::new(r.x + 16.0, viz_base - 6.0, avail, 6.0);
                    c.fill_rr(track, 3.0, t.wash(0.08));
                    if progress > 0.0 {
                        c.fill_rr(
                            R::new(track.x, track.y, (track.w * progress).max(6.0), track.h),
                            3.0,
                            if next_late { t.red } else { t.brand },
                        );
                    }
                }
            }
        }

        // ---------------------------------------------------------- overview
        panel(c, &t, l.queue, 16.0);
        let qx = l.queue.x + 19.0;
        let qy = l.queue.y + 17.0;

        let strong = sans(13.0, Weight::MEDIUM, t.ink).line_height(1.5);
        self.text.draw(c, qx, qy, "Overview", &strong);

        let items: [(&str, usize, Color); 3] = [
            ("Upcoming", s.upcoming, t.brand),
            ("Overdue", s.overdue, t.red),
            ("Done", s.done, t.wash(0.17)),
        ];
        let lstyle = sans(12.0, Weight::NORMAL, t.muted).line_height(1.5);
        let bstyle = sans(12.0, Weight::MEDIUM, t.ink).line_height(1.5);
        // The legend is 18px tall inside the 19.5px head, so it sits 0.75px down.
        let ly = qy + 0.75;
        let mut widths = [0.0f32; 3];
        for (i, (label, n, _)) in items.iter().enumerate() {
            let text = format!("{label} ");
            widths[i] = 12.0
                + self.text.measure(&text, &lstyle, c.scale).width
                + self.text.measure(&n.to_string(), &bstyle, c.scale).width;
        }
        let total: f32 = widths.iter().sum::<f32>() + 16.0 * 2.0;
        let mut x = l.queue.right() - 19.0 - total;
        for (i, (label, n, color)) in items.iter().enumerate() {
            let dot = R::new(x, ly + 7.0, 6.0, 6.0);
            if i == 0 {
                c.fill_rr_hgrad_stops(dot, 3.0, &[(0.0, rgba(63, 182, 247, 0.55)), (1.0, t.brand)]);
            } else {
                c.circle(dot.x + 3.0, dot.y + 3.0, 3.0, *color);
            }
            let lw = self
                .text
                .measure(&format!("{label} "), &lstyle, c.scale)
                .width;
            self.text.draw(c, x + 12.0, ly, label, &lstyle);
            self.text
                .draw(c, x + 12.0 + lw, ly, &n.to_string(), &bstyle);
            x += widths[i] + 16.0;
        }

        let bar = R::new(qx, qy + 19.5 + 12.0, l.queue.w - 38.0, 6.0);
        c.fill_rr(bar, 3.0, t.wash(0.06));
        // `.bar i` has no flex sizing, so the three pills shrink proportionally
        // when the 2px gaps push the total past the track.
        let mut widths = [
            bar.w * s.upcoming as f32 / s.total.max(1) as f32,
            bar.w * s.overdue as f32 / s.total.max(1) as f32,
            bar.w * s.done as f32 / s.total.max(1) as f32,
        ];
        let sum: f32 = widths.iter().sum();
        let avail = bar.w - 4.0;
        if sum > avail {
            for w in &mut widths {
                *w *= avail / sum;
            }
        }
        let mut bx = bar.x;
        for (i, w) in widths.iter().enumerate() {
            if *w > 0.5 {
                if i == 0 {
                    c.fill_rr_hgrad_stops(
                        R::new(bx, bar.y, *w, bar.h),
                        3.0,
                        &[(0.0, rgba(63, 182, 247, 0.55)), (1.0, t.brand)],
                    );
                } else {
                    c.fill_rr(
                        R::new(bx, bar.y, *w, bar.h),
                        3.0,
                        if i == 1 { t.red } else { t.wash(0.17) },
                    );
                }
            }
            bx += *w + 2.0;
        }

        // --------------------------------------------------------------- tabs
        // Text tabs: icon + label + count, pill-fill on the active tab.
        for (tab, r) in &l.tab_rects {
            let on = self.tab == *tab;
            let hovered = self.hover == Some(Action::Tab(*tab));
            let color = if on || hovered { t.ink } else { t.muted };
            let icon = match tab {
                Tab::Upcoming => "clock",
                Tab::Today => "calendar",
                Tab::Done => "check",
                Tab::All => "layers",
            };
            // Pill-fill active tab (Fintrack sub-nav style): filled
            // rounded rect behind icon+label+count, hover gets a
            // lighter wash. No underline.
            let pill = R::new(r.x + 1.0, r.y + 1.0, r.w - 2.0, 26.0);
            if on {
                c.fill_rr(snapped(pill, c.scale), 8.0, t.select);
            } else if hovered {
                c.fill_rr(snapped(pill, c.scale), 8.0, t.wash(0.04));
            }
            icons::draw(
                c,
                icon,
                r.x + 8.0,
                r.y + (28.0 - 14.0) / 2.0,
                14.0,
                fade(color, 0.9),
            );
            let weight = if on { Weight::MEDIUM } else { Weight::NORMAL };
            let style = sans_control(13.0, weight, color).line_height(1.5);
            let m = self.text.measure(tab.label(), &style, c.scale);
            let label_x = r.x + 8.0 + 14.0 + 6.0;
            self.text
                .draw(c, label_x, r.y + (28.0 - 19.5) / 2.0, tab.label(), &style);
            let cs = sans_control(11.0, Weight::NORMAL, t.faint).line_height(1.5);
            let n = self.count_for(*tab, now);
            self.text.draw(
                c,
                label_x + m.width + 6.0,
                r.y + (28.0 - 16.5) / 2.0,
                &n.to_string(),
                &cs,
            );
        }

        if let (Some(chip), Some(tag)) = (l.tag_chip, self.tag.clone()) {
            let hovered = self.hover == Some(Action::ClearTag);
            let sr = snapped(chip, c.scale);
            c.fill_rr(sr, 8.0, t.brand_bg);
            c.fill_ring_rr(sr, 8.0, sr.inset(1.0), 7.0, t.brand_line);
            let fg = if hovered { t.ink } else { t.blue };
            let style = sans_control(11.5, Weight::NORMAL, fg).line_height(1.5);
            let hash = format!("#{tag}");
            let tw = self.text.measure(&hash, &style, c.scale).width;
            self.text
                .draw(c, chip.x + 10.0, chip.y + 4.0, &hash, &style);
            self.text
                .draw(c, chip.x + 10.0 + tw + 5.0, chip.y + 4.0, "\u{d7}", &style);
        }

        let fold_label = if self.compact { "Unfold" } else { "Fold" };
        icons::draw(
            c,
            if self.compact { "chevDown" } else { "chevUp" },
            l.fold.x,
            l.fold.y + 1.75,
            16.0,
            t.faint,
        );
        let fold_style = sans_control(13.0, Weight::NORMAL, t.muted).line_height(1.5);
        self.text
            .draw(c, l.fold.x + 21.0, l.fold.y, fold_label, &fold_style);

        if let Some(bar) = l.bulk {
            boxed(c, bar, 12.0, t.wash(0.035), t.line);
            let label = format!("{} selected", self.selected.len());
            let lstyle = sans(13.0, Weight::NORMAL, t.ink).line_height(1.5);
            self.text.draw(
                c,
                bar.x + 13.0,
                bar.y + 10.0 + (29.0 - 19.5) / 2.0,
                &label,
                &lstyle,
            );
            for (action, r) in &l.bulk_buttons {
                match action {
                    Action::BulkClear => {
                        let color = if self.hover == Some(Action::BulkClear) {
                            t.ink
                        } else {
                            t.muted
                        };
                        let style = sans_control(13.0, Weight::NORMAL, color).line_height(1.5);
                        self.text
                            .draw(c, r.x, r.y + (29.0 - 19.5) / 2.0, "Clear", &style);
                    }
                    Action::BulkDelete => {
                        let armed = self.bulk_armed;
                        self.small_button(
                            c,
                            *r,
                            if armed { "Confirm delete" } else { "Delete" },
                            true,
                            self.hover == Some(Action::BulkDelete),
                        );
                    }
                    Action::BulkDone => self.small_button(
                        c,
                        *r,
                        "Done",
                        false,
                        self.hover == Some(Action::BulkDone),
                    ),
                    Action::BulkSnooze => self.small_button(
                        c,
                        *r,
                        "Snooze 10m",
                        false,
                        self.hover == Some(Action::BulkSnooze),
                    ),
                    _ => {}
                }
            }
        }

        let cards = l.cards.clone();
        for card in &cards {
            self.draw_card(c, card);
        }

        if let Some(empty) = l.empty {
            // Borderless empty state: message (and first-run CTA) sit
            // directly on the canvas — a card around nothing is noise.
            let pstyle = sans(14.0, Weight::NORMAL, t.muted).line_height(1.5);
            let msg = if self.reminders.is_empty() {
                "No reminders yet."
            } else {
                "Nothing matches this view."
            };
            let text_y = if l.empty_btn.is_some() {
                empty.y + 72.0
            } else {
                empty.y + (260.0 - 21.0) / 2.0
            };
            self.text
                .draw_center(c, empty.x, empty.w, text_y, msg, &pstyle);
            if let Some(btn) = l.empty_btn {
                self.button(
                    c,
                    btn,
                    "plus",
                    "Create your first reminder",
                    true,
                    self.hover == Some(Action::New),
                );
            }
        }
    }

    fn draw_card(&mut self, c: &mut Canvas, card: &Card) {
        let hovered = self.hovered_card == Some(card.id);
        let mut card = card.clone();
        if hovered {
            // `.card:hover { transform: translateY(-1px) }`
            card.shift(0.0, -1.0);
        }
        if !card.done {
            self.paint_card(c, &card, hovered);
            return;
        }
        // `.card.done { opacity: .62 }` needs a group, so render the whole card
        // into a local pixmap and composite it once.
        let scale = c.scale;
        let px0 = (card.rect.x * scale).floor();
        let py0 = (card.rect.y * scale).floor();
        let px1 = (card.rect.right() * scale).ceil();
        let py1 = (card.rect.bottom() * scale).ceil();
        let (w, h) = ((px1 - px0) as u32, (py1 - py0) as u32);
        let Some(mut off) = Canvas::new(w, h, scale) else {
            return;
        };
        card.shift(-px0 / scale, -py0 / scale);
        self.paint_card(&mut off, &card, hovered);
        c.blit_alpha(&off.pixmap, px0 as i32, py0 as i32, 0.62);
    }

    fn paint_card(&mut self, c: &mut Canvas, card: &Card, hovered: bool) {
        let t = self.theme;
        let scale = c.scale;
        let sr = snapped(card.rect, scale);
        let rad = snap(16.0, scale);

        // Solid surface shell; selection lifts one ladder step (raise).
        // Priority: hover < selected < overdue (border only, by design).
        let fill = if card.selected { t.raise } else { t.surface };
        c.fill_rr(sr, rad, fill);
        let mut border = t.line;
        if hovered {
            border = t.wash(0.14);
        }
        if card.selected {
            border = t.wash(0.28);
        }
        if card.overdue {
            border = rgba(255, 120, 125, 0.22);
        }
        c.fill_ring_rr(sr, rad, sr.inset(1.0), (rad - 1.0).max(0.0), border);

        // Checkbox.
        if card.selected {
            let cr = snapped(card.check, scale);
            boxed(c, card.check, 5.0, t.brand, t.brand);
            let mut pb = PathBuilder::new();
            pb.move_to(cr.x + 3.6, cr.y + 8.1);
            pb.line_to(cr.x + 6.4, cr.y + 10.9);
            pb.line_to(cr.x + 11.4, cr.y + 5.9);
            if let Some(path) = pb.finish() {
                c.stroke_path(&path, 1.6, Color::WHITE);
            }
        } else {
            boxed(c, card.check, 5.0, t.wash(0.03), t.wash(0.24));
        }

        // Title.
        let title_style = TextStyle::new(
            Family::Name(SANS_NAME),
            14.5,
            if card.done { t.muted } else { t.ink },
        )
        .weight(Weight::MEDIUM)
        .tracking_px(-0.145)
        .line_height(1.5)
        .ellipsis(true)
        .max_width(card.title.w);
        self.text.draw(
            c,
            card.title.x,
            card.title.y,
            &card.title_text,
            &title_style,
        );

        // Chips.
        for chip in &card.chips {
            let cr = snapped(chip.rect, scale);
            match chip.kind {
                ChipKind::Pill => {
                    let (bg, line, fg) = match card.status {
                        Status::Done => (t.wash(0.03), t.line, t.muted),
                        Status::Overdue => (t.red_bg, rgba(255, 143, 147, 0.24), t.red),
                        Status::Upcoming => (
                            t.wash(0.045),
                            t.wash(0.1),
                            if t.dark { rgb(0xd2d4d5) } else { t.ink },
                        ),
                    };
                    c.fill_rr(cr, cr.h / 2.0, bg);
                    c.fill_ring_rr(
                        cr,
                        cr.h / 2.0,
                        cr.inset(1.0),
                        (cr.h / 2.0 - 1.0).max(0.0),
                        line,
                    );
                    let style = TextStyle::new(Family::Name(SANS_NAME), 11.0, fg)
                        .weight(Weight::MEDIUM)
                        .tracking_px(0.11)
                        .line_height(1.5);
                    self.text
                        .draw(c, chip.rect.x + 10.0, chip.rect.y + 4.0, &chip.text, &style);
                }
                _ => {
                    let (bg, line, fg) = if chip.hot {
                        (t.brand_bg, t.brand_line, t.blue)
                    } else {
                        (t.wash(0.025), t.line, t.muted)
                    };
                    c.fill_rr(cr, 8.0, bg);
                    c.fill_ring_rr(cr, 8.0, cr.inset(1.0), 7.0, line);
                    let icon = match chip.kind {
                        ChipKind::Calendar => "calendar",
                        ChipKind::Repeat => "repeat",
                        ChipKind::Sound => "bell",
                        _ => "",
                    };
                    if !icon.is_empty() {
                        icons::draw(
                            c,
                            icon,
                            chip.rect.x + 10.0,
                            chip.rect.y + 6.625,
                            12.0,
                            fade(fg, 0.8),
                        );
                    }
                    let tx = chip.rect.x + if icon.is_empty() { 10.0 } else { 27.0 };
                    let style = body(11.5, Weight::NORMAL, fg).line_height(1.5);
                    self.text.draw(c, tx, chip.rect.y + 4.0, &chip.text, &style);
                }
            }
        }

        // Numbers.
        if let Some(nr) = card.nums {
            let nr = snapped(nr, scale);
            let nrad = snap(12.0, scale);
            c.fill_rr(nr, nrad, t.wash(0.05));
            if let Some(mask) = c.rr_mask(nr.inset(1.0), (nrad - 1.0).max(0.0)) {
                for cell in &card.cells {
                    c.fill_rr_masked(*cell, 0.0, t.wash(0.018), &mask);
                }
            }
            let label = TextStyle::new(Family::Name(SANS_NAME), 9.5, t.faint)
                .weight(Weight::MEDIUM)
                .tracking_px(1.045)
                .line_height(1.5);
            let value = body(13.0, Weight::MEDIUM, t.ink).line_height(1.5);
            for (i, cell) in card.cells.iter().enumerate() {
                let (l, v) = match i {
                    0 => ("TIME", card.time.as_str()),
                    1 => ("COUNTDOWN", card.countdown.as_str()),
                    _ => ("SNOOZED", card.snoozed.as_str()),
                };
                self.text
                    .draw_center(c, cell.x + 8.0, cell.w - 16.0, cell.y + 10.0, l, &label);
                let mut vs = value;
                vs.color = if i == 1 {
                    if card.overdue {
                        t.red
                    } else {
                        t.blue
                    }
                } else {
                    t.ink
                };
                self.text
                    .draw_center(c, cell.x + 8.0, cell.w - 16.0, cell.y + 27.25, v, &vs);
            }
        }

        // Description.
        if let Some(inner) = card.inner {
            boxed(c, inner, 12.0, t.wash(0.018), t.line);
            if let Some(d) = card.desc_rect {
                let style = body(
                    14.0,
                    Weight::NORMAL,
                    if card.desc_none { t.faint } else { t.muted },
                )
                .line_height(1.55)
                .wrap(true)
                .max_width(d.w);
                self.text.draw(c, d.x, d.y, &card.desc, &style);
            }
        }

        // Footer mini buttons.
        for (mini, r) in &card.minis {
            let br = snapped(*r, scale);
            c.fill_rr(br, 8.0, t.wash(0.025));
            c.fill_ring_rr(br, 8.0, br.inset(1.0), 7.0, t.line);
            let label = match mini {
                Mini::Plus10m => "+10m",
                Mini::Plus1h => "+1h",
                Mini::Tomorrow => "Tomorrow",
            };
            let style = sans_control(11.5, Weight::NORMAL, t.muted).line_height(1.5);
            self.text.draw(c, r.x + 10.0, r.y + 5.0, label, &style);
        }

        // Floating actions, only on hover.
        if hovered {
            let ar = snapped(card.actions, scale);
            let arad = snap(10.0, scale);
            let fade_at = 32.0 / card.actions.w;
            c.fill_rr_hgrad_stops(
                ar,
                arad,
                &[
                    (0.0, Color::TRANSPARENT),
                    (fade_at, t.surface_fade),
                    (1.0, t.surface_fade),
                ],
            );
            for (a, br) in &card.action_rects {
                let (icon, color) = match a {
                    CardAction::Snooze => ("snooze", t.amber),
                    CardAction::Done => ("check", t.blue),
                    CardAction::Edit => ("pencil", t.muted),
                    CardAction::Duplicate => ("copy", t.muted),
                    CardAction::Remove => ("trash", t.red),
                };
                icons::draw(c, icon, br.x + 6.5, br.y + 6.5, 14.0, color);
            }
        }
    }

    // --------------------------------------------------------------- settings

    fn draw_settings(&mut self, c: &mut Canvas, l: &Layout) {
        let Some(s) = l.settings.clone() else { return };
        self.draw_topbar(c, l);
        let t = self.theme;
        let f = self.settings_form.clone();

        let h1 = serif(l.h1_size, t.ink).line_height(1.02);
        self.text.draw(c, s.header.x, s.header.y, "Settings", &h1);
        if s.head_line > -1.0 {
            c.hline(s.form_x, s.head_line, s.top_w, t.line);
        }

        // Plain section titles on the canvas (no panels, no tiles).
        let legend_style = sans(14.0, Weight::SEMIBOLD, t.ink);
        for (i, text) in ["Defaults", "Notifications", "System"].iter().enumerate() {
            let lr = s.legend[i];
            self.text
                .draw_centered_cap(c, lr.x, lr, text, &legend_style);
        }

        let label = sans(13.0, Weight::NORMAL, t.muted).line_height(1.5);
        for (i, text) in [
            "Quick snooze duration (row and bulk buttons)",
            "Time for date-only reminders (HH:MM)",
            "Check interval (seconds)",
            "Quiet hours start (HH:MM, same as end = off)",
            "Quiet hours end (HH:MM, may wrap past midnight)",
        ]
        .iter()
        .enumerate()
        {
            self.text.draw(c, s.label[i].x, s.label[i].y, text, &label);
        }

        let inputs = [&f.snooze, &f.time, &f.poll, &f.quiet_start, &f.quiet_end];
        for (i, (field, value)) in s.field.iter().zip(inputs).enumerate() {
            self.field(
                c,
                *field,
                f.focus == Some(i),
                &value.text,
                Some(value.caret),
                value.selection(),
                "",
                t.ink,
            );
        }

        if let Some(hint) = s.hint {
            let style = sans(12.5, Weight::NORMAL, t.faint).line_height(1.5);
            self.text.draw(
                c,
                hint.x,
                hint.y,
                "Applies after a restart. Sound and snooze are set per reminder.",
                &style,
            );
        }

        self.plain_button(
            c,
            s.test,
            "Send test notification",
            self.hover == Some(Action::SetTest),
        );

        // `label.inline`: a 16px checkbox and the text 10px later.
        let checked = f.autostart;
        self.checkbox(c, s.auto_check, checked);
        let inline = sans(13.5, Weight::NORMAL, t.ink).line_height(1.5);
        self.text.draw(
            c,
            s.auto_label.x,
            s.auto_label.y,
            "Launch at login, minimized to tray",
            &inline,
        );

        self.plain_button(
            c,
            s.open_dir,
            "Open data folder",
            self.hover == Some(Action::SetOpenDir),
        );
        self.plain_button(
            c,
            s.backup,
            "Export backup",
            self.hover == Some(Action::SetBackup),
        );
        self.plain_button(
            c,
            s.restore,
            "Import backup",
            self.hover == Some(Action::SetRestore),
        );

        if let Some(err) = s.error {
            let style = sans(13.0, Weight::NORMAL, t.red).line_height(1.5);
            self.text.draw(
                c,
                err.x,
                err.y,
                &f.error.clone().unwrap_or_default(),
                &style,
            );
        }

        self.primary_button(c, s.save, "Save", self.hover == Some(Action::SetSave));
        if f.saved {
            let style = sans(12.5, Weight::NORMAL, t.faint).line_height(1.5);
            self.text.draw(
                c,
                s.save.right() + 9.0,
                s.save.y + (36.0 - 18.75) / 2.0,
                "Saved",
                &style,
            );
        }
    }

    /// Horizontal scroll window for a single-line field: returns the visible
    /// substring (a clip by character range, so glyphs never spill past the
    /// field), how far to shift it from the field's text x, and the caret's
    /// x relative to that text x. Short text is returned unchanged at 0, so
    /// normal painting is pixel-identical.
    fn hscroll_window(
        &mut self,
        text: &str,
        caret: Option<usize>,
        style: &TextStyle,
        scale: f32,
        inner_w: f32,
    ) -> (String, f32, f32) {
        let chars: Vec<char> = text.chars().collect();
        let n = chars.len();
        let caret_idx = caret.unwrap_or(0).min(n);
        let prefix_caret: String = chars[..caret_idx].iter().collect();
        let prefix_w = self.text.measure(&prefix_caret, style, scale).width;
        let total_w = self.text.measure(text, style, scale).width;
        if inner_w <= 0.0 || total_w <= inner_w {
            return (text.to_string(), 0.0, prefix_w);
        }
        let avail = (inner_w - 2.0).max(1.0);
        let offset = (prefix_w - avail).max(0.0).min((total_w - avail).max(0.0));
        let caret_rel = prefix_w - offset;
        // First character whose prefix reaches the window's left edge.
        let mut lo = 0usize;
        let mut hi = n;
        while lo < hi {
            let mid = (lo + hi) / 2;
            let cand: String = chars[..mid].iter().collect();
            if self.text.measure(&cand, style, scale).width >= offset {
                hi = mid;
            } else {
                lo = mid + 1;
            }
        }
        let start = lo;
        let start_w = {
            let cand: String = chars[..start].iter().collect();
            self.text.measure(&cand, style, scale).width
        };
        // Last character whose prefix fits inside the window's right edge.
        let mut lo = start;
        let mut hi = n;
        while lo < hi {
            let mid = (lo + hi).div_ceil(2);
            let cand: String = chars[..mid].iter().collect();
            if self.text.measure(&cand, style, scale).width <= offset + avail {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        let end = lo.max(start).max(caret_idx);
        let visible: String = chars[start..end.min(n)].iter().collect();
        (visible, start_w - offset, caret_rel)
    }

    /// A `.field`: 38px, radius 10, 12px inline padding, optional caret.
    #[allow(clippy::too_many_arguments)] // Drawing parameters mirror the CSS field.
    fn field(
        &mut self,
        c: &mut Canvas,
        r: R,
        focused: bool,
        text: &str,
        caret: Option<usize>,
        selection: Option<(usize, usize)>,
        placeholder: &str,
        color: Color,
    ) {
        let t = self.theme;
        field_chrome(
            c,
            t,
            r,
            8.0,
            t.wash(if focused { 0.04 } else { 0.024 }),
            focused,
        );

        let style = sans_control(14.0, Weight::NORMAL, color).line_height(1.5);
        let top = r.y + (38.0 - 21.0) / 2.0;
        let x = r.x + 13.0;
        // Long text scrolls horizontally so the caret end stays visible
        // instead of spilling past the field's right edge.
        let mut caret_rel = 0.0f32;
        if text.is_empty() {
            let ph = sans_control(14.0, Weight::NORMAL, t.faint).line_height(1.5);
            self.text.draw(c, x, top, placeholder, &ph);
        } else {
            let inner_w = (r.w - 26.0).max(0.0);
            let (visible, shift, rel) = self.hscroll_window(text, caret, &style, c.scale, inner_w);
            caret_rel = rel;
            if let Some((s, e)) = selection {
                // Screen x of a prefix width: x + w - offset, with
                // offset = prefix_w(caret) - caret_rel (same derivation
                // as click_caret_single).
                let caret_w = caret.map_or(0.0, |ci| {
                    let pre: String = text.chars().take(ci).collect();
                    self.text.measure(&pre, &style, c.scale).width
                });
                let offset = (caret_w - rel).max(0.0);
                let mut w_of = |n: usize| {
                    let pre: String = text.chars().take(n).collect();
                    self.text.measure(&pre, &style, c.scale).width
                };
                let x0 = (x + w_of(s) - offset).max(x);
                let x1 = (x + w_of(e) - offset).min(x + inner_w);
                if x1 > x0 {
                    c.fill(R::new(x0, top, x1 - x0, 21.0), t.brand_bg);
                }
            }
            self.text.draw(c, x + shift, top, &visible, &style);
        }
        if caret.is_some() && focused && self.caret_on() {
            c.fill(R::new(x + caret_rel, r.y + 9.0, 1.0, 20.0), color);
        }
    }

    /// `textarea.field`: 10px block padding, 21px lines.
    /// Chrome's built-in date picker indicator, ink at `right - 28.4`.
    fn date_indicator(&mut self, c: &mut Canvas, field: R) {
        let t = self.theme;
        let x = (field.right() - 28.4).round();
        let y = field.y + 12.0;
        for (row, alphas) in DATE_PICKER.iter().enumerate() {
            for (col, a) in alphas.iter().enumerate() {
                if *a > 0 {
                    c.fill(
                        R::new(x + col as f32, y + row as f32, 1.0, 1.0),
                        t.wash(*a as f32 / 255.0),
                    );
                }
            }
        }
    }

    /// The date picker popover: month header, weekday row, day grid, footer.
    fn draw_calendar(
        &mut self,
        c: &mut Canvas,
        cal: &CalendarLayout,
        dlg: &Dialog,
        now: DateTime<Local>,
    ) {
        let t = self.theme;
        c.drop_shadow(cal.panel, 0.0, 14.0, 34.0, -14.0, rgba(0, 0, 0, 0.9));
        let ps = snapped(cal.panel, c.scale);
        c.fill_rr(ps, 10.0, t.bg);
        c.fill_ring_rr(ps, 10.0, ps.inset(1.0), 9.0, t.line_strong);

        let title = sans_control(13.5, Weight::MEDIUM, t.ink);
        self.text.draw_center(
            c,
            cal.panel.x,
            cal.panel.w,
            cal.panel.y + 12.0,
            &cal.title,
            &title,
        );

        for (r, name, action) in [
            (&cal.prev, "chevLeft", Action::DlgCalPrev),
            (&cal.next, "chevRight", Action::DlgCalNext),
        ] {
            let hovered = self.hover == Some(action);
            if hovered {
                let sr = snapped(*r, c.scale);
                c.fill_rr(sr, 8.0, t.hover);
                c.fill_ring_rr(sr, 8.0, sr.inset(1.0), 7.0, t.line);
            }
            icons::draw(
                c,
                name,
                r.x + (r.w - 14.0) / 2.0,
                r.y + (r.h - 14.0) / 2.0,
                14.0,
                if hovered { t.ink } else { t.muted },
            );
        }

        let wd = sans_control(11.0, Weight::MEDIUM, t.faint);
        let cw = (cal.panel.w - 16.0) / 7.0;
        for (i, label) in ["S", "M", "T", "W", "T", "F", "S"].iter().enumerate() {
            let x = cal.panel.x + 8.0 + i as f32 * cw;
            self.text.draw_center(
                c,
                x,
                cw,
                cal.panel.y + 40.0 + (18.0 - 14.0) / 2.0,
                label,
                &wd,
            );
        }

        let selected = parse_date(dlg.date.text.trim());
        let today = now.date_naive();
        for (day, r) in &cal.cells {
            let date = NaiveDate::from_ymd_opt(dlg.cal_year, dlg.cal_month, *day);
            let is_sel = date.is_some() && date == selected;
            let is_today = date == Some(today);
            let hovered = self.hover == Some(Action::DlgCalDay(*day));
            let sr = snapped(*r, c.scale);
            if is_sel {
                c.fill_rr(sr, 8.0, t.brand);
            } else if hovered {
                c.fill_rr(sr, 8.0, t.hover);
            } else if is_today {
                c.fill_ring_rr(sr, 8.0, sr.inset(1.0), 7.0, t.brand_line);
            }
            let style = sans_control(
                12.5,
                if is_sel {
                    Weight::MEDIUM
                } else {
                    Weight::NORMAL
                },
                if is_sel { rgb(0xffffff) } else { t.ink },
            );
            let text = day.to_string();
            let m = self.text.measure(&text, &style, c.scale);
            self.text
                .draw_center(c, r.x, r.w, r.y + (r.h - m.height) / 2.0, &text, &style);
        }

        for (r, label, action) in [
            (&cal.today, "Today", Action::DlgCalToday),
            (&cal.clear, "Clear", Action::DlgCalClear),
        ] {
            let hovered = self.hover == Some(action);
            if hovered {
                let sr = snapped(*r, c.scale);
                c.fill_rr(sr, 7.0, t.hover);
            }
            let style = sans_control(12.0, Weight::MEDIUM, if hovered { t.ink } else { t.blue });
            self.text
                .draw_center(c, r.x, r.w, r.y + (r.h - 18.0) / 2.0, label, &style);
        }
    }

    #[allow(clippy::too_many_arguments)] // Drawing parameters mirror the CSS textarea.
    fn textarea(
        &mut self,
        c: &mut Canvas,
        r: R,
        focused: bool,
        text: &str,
        caret: Option<usize>,
        selection: Option<(usize, usize)>,
        placeholder: &str,
        color: Color,
    ) {
        let t = self.theme;
        field_chrome(
            c,
            t,
            r,
            8.0,
            t.wash(if focused { 0.04 } else { 0.024 }),
            focused,
        );

        let x = r.x + 12.0;
        let top = r.y + 12.0;
        let style = sans_control(14.0, Weight::NORMAL, color)
            .line_height(1.5)
            .wrap(true)
            .max_width(r.w - 26.0);
        if text.is_empty() {
            let ph = sans_control(14.0, Weight::NORMAL, t.faint).line_height(1.5);
            self.text.draw(c, x, top, placeholder, &ph);
        } else {
            // Selection highlight: one rect per visual row segment of the
            // selected range (same segmentation as the caret painter).
            if let Some((sel_s, sel_e)) = selection {
                let lh = 21.0f32;
                let chars: Vec<char> = text.chars().collect();
                let total_rows =
                    (self.text.measure(text, &style, c.scale).height / lh).round() as usize;
                let mut plain = style;
                plain.wrap = false;
                plain.max_width = None;
                for row in 0..total_rows.max(1) {
                    let lo =
                        self.prefix_fitting_height(&chars, &style, c.scale, row as f32 * lh + 0.5);
                    let mut seg_s = lo;
                    if seg_s < chars.len() && chars[seg_s] == '\n' {
                        seg_s += 1;
                    }
                    let seg_e = self.prefix_fitting_height(
                        &chars,
                        &style,
                        c.scale,
                        (row + 1) as f32 * lh + 0.5,
                    );
                    let a = sel_s.max(seg_s);
                    let b = sel_e.min(seg_e);
                    if b > a {
                        let seg_a: String = chars[seg_s..a].iter().collect();
                        let wa = self.text.measure(&seg_a, &plain, c.scale).width;
                        let seg_b: String = chars[seg_s..b].iter().collect();
                        let wb = self.text.measure(&seg_b, &plain, c.scale).width;
                        c.fill(
                            R::new(x + wa, top + row as f32 * lh, wb - wa, lh),
                            t.brand_bg,
                        );
                    }
                }
            }
            self.text.draw(c, x, top, text, &style);
        }
        if focused && self.caret_on() {
            if let Some(caret) = caret {
                let prefix: String = text.chars().take(caret).collect();
                let explicit = prefix.matches('\n').count();
                // Wrapped line count comes from the shaped height (21px
                // lines at 14px/1.5); it exceeds the explicit-newline count
                // only when soft wrap has added rows before the caret.
                let lh = 21.0;
                let wrapped =
                    (self.text.measure(&prefix, &style, c.scale).height / lh).round() as usize;
                let (row, w) = if wrapped > explicit + 1 {
                    // Soft-wrapped: the last break is the largest prefix
                    // still fitting in `wrapped - 1` lines (prefix heights
                    // are monotonic, and measuring prefixes from the start
                    // reproduces the real wrap breaks). The caret sits
                    // after that break on the final wrapped line.
                    let chars: Vec<char> = prefix.chars().collect();
                    let limit = (wrapped - 1) as f32 * lh + 0.5;
                    let mut lo = 0usize;
                    let mut hi = chars.len();
                    while lo < hi {
                        let mid = (lo + hi).div_ceil(2);
                        let cand: String = chars[..mid].iter().collect();
                        if self.text.measure(&cand, &style, c.scale).height <= limit {
                            lo = mid;
                        } else {
                            hi = mid - 1;
                        }
                    }
                    let mut start = lo;
                    if start < chars.len() && chars[start] == '\n' {
                        start += 1;
                    }
                    let seg: String = chars[start..].iter().collect();
                    let mut plain = style;
                    plain.wrap = false;
                    plain.max_width = None;
                    (wrapped - 1, self.text.measure(&seg, &plain, c.scale).width)
                } else {
                    let last = prefix.rsplit('\n').next().unwrap_or("");
                    (explicit, self.text.measure(last, &style, c.scale).width)
                };
                c.fill(R::new(x + w, top + row as f32 * lh + 2.0, 1.0, 17.0), color);
            }
        }
    }

    /// The app's custom checkbox, including the rotated check mark.
    fn checkbox(&mut self, c: &mut Canvas, r: R, checked: bool) {
        let t = self.theme;
        let sr = snapped(r, c.scale);
        c.fill_rr(sr, 5.0, if checked { t.brand } else { t.wash(0.03) });
        c.fill_ring_rr(
            sr,
            5.0,
            sr.inset(1.0),
            4.0,
            if checked { t.brand } else { t.wash(0.24) },
        );
        if checked {
            // `border-left/bottom` 1.6px on a 7x4 box rotated -45deg.
            let (cx, cy) = (r.x + 7.5, r.y + 8.0);
            let d = std::f32::consts::FRAC_1_SQRT_2;
            let (dx, dy) = (d, d);
            let mut pb = PathBuilder::new();
            pb.move_to(cx - 3.5 * dx + 2.0 * dy, cy - 3.5 * dy - 2.0 * dx);
            pb.line_to(cx - 0.5 * dx, cy - 0.5 * dy);
            pb.line_to(cx + 3.5 * dx + 2.0 * dy, cy + 3.5 * dy - 2.0 * dx);
            if let Some(path) = pb.finish() {
                c.stroke_path(&path, 1.6, Color::WHITE);
            }
        }
    }

    fn plain_button(&mut self, c: &mut Canvas, r: R, label: &str, hovered: bool) {
        let t = self.theme;
        button_chrome_plain(
            c,
            r,
            8.0,
            t.wash(if hovered { 0.06 } else { 0.02 }),
            if hovered { t.wash(0.22) } else { t.line },
        );
        let style = sans_control(13.5, Weight::MEDIUM, t.ink);
        let m = self.text.measure(label, &style, c.scale);
        self.text.draw(
            c,
            r.x + (r.w - m.width) / 2.0,
            r.y + (36.0 - 20.25) / 2.0,
            label,
            &style,
        );
    }

    fn primary_button(&mut self, c: &mut Canvas, r: R, label: &str, hovered: bool) {
        let t = self.theme;
        let (top, bottom) = if hovered {
            (rgb(0x2f6fe0), rgb(0x1d55d8))
        } else {
            (t.primary_top(), t.primary_bottom())
        };
        button_chrome_primary(
            c,
            r,
            8.0,
            top,
            bottom,
            if hovered {
                rgba(150, 195, 255, 0.7)
            } else {
                t.primary_border()
            },
        );
        let style = sans_control(13.5, Weight::MEDIUM, Color::WHITE);
        let m = self.text.measure(label, &style, c.scale);
        self.text.draw(
            c,
            r.x + (r.w - m.width) / 2.0,
            r.y + (36.0 - 20.25) / 2.0,
            label,
            &style,
        );
    }

    // ---------------------------------------------------------------- dialog

    fn draw_dialog(&mut self, c: &mut Canvas, l: &Layout, now: DateTime<Local>) {
        let (Some(dlg), Some(dl)) = (self.dialog.clone(), l.dialog.clone()) else {
            return;
        };
        let t = self.theme;

        // Backdrop: `blur(6px)` then rgba(0,0,0,0.66). The page behind the
        // modal cannot change while it is open, so blur once. The panel's
        // 70px shadow is static too, so it is baked into the same cache: a
        // full-canvas Gaussian would otherwise cost more than the rest of the
        // dialog every frame.
        let stale = self
            .dialog_bg
            .as_ref()
            .is_none_or(|p| p.width() != c.width() || p.height() != c.height())
            || self.dialog_bg_panel != Some(dl.panel);
        if stale {
            let mut bg = Canvas::from_pixmap(crate::gfx::blur(&c.pixmap, 7), c.scale);
            bg.dim(0.66);
            bg.drop_shadow(dl.panel, 0.0, 30.0, 70.0, -30.0, rgba(0, 0, 0, 0.95));
            self.dialog_bg = Some(bg.pixmap);
            self.dialog_bg_panel = Some(dl.panel);
        }
        if let Some(bg) = &self.dialog_bg {
            c.pixmap.data_mut().copy_from_slice(bg.data());
        }

        // Panel gradient, 1px border, inset line.
        let sr = snapped(dl.panel, c.scale);
        let (dlg_top, dlg_bot) = t.dialog_grad();
        let grad = |k: f32| lerp_color(dlg_top, dlg_bot, k);
        // Chrome composites the horizontal border rows against the mirrored
        // end of the gradient (background-origin is the padding box), so the
        // rows are painted after the ring instead of under it.
        let _ = &grad;
        // Full-black panel matching the app canvas (not the grey
        // popover tone): fields/borders carry the separation.
        boxed(c, dl.panel, 12.0, t.bg, t.line_strong);

        // The scrollport is the padding box (panel inset by its 1px border).
        let stride = c.width() as usize * 4;
        let pad_top = ((sr.y + 1.0) * c.scale).round() as u32;
        let pad_bot = ((sr.bottom() - 1.0) * c.scale).round() as u32;
        let mut keep: Vec<(u32, Vec<u8>)> = Vec::new();
        for (y0, y1) in [(0u32, pad_top), (pad_bot, c.height())] {
            if y1 > y0 {
                let a = y0 as usize * stride;
                let b = y1 as usize * stride;
                keep.push((y0, c.pixmap.data()[a..b].to_vec()));
            }
        }

        // -------------------------------------------------------------- head
        let title = if dlg.editing.is_some() {
            "Edit reminder"
        } else {
            "New reminder"
        };
        let h2 = serif(26.0, t.ink)
            .line_height(39.0 / 26.0)
            .tracking_px(-0.39);
        self.text.draw(c, dl.h2.x, dl.h2.y, title, &h2);

        if let Some(r) = dl.del {
            let hovered = self.hover == Some(Action::DlgDelete);
            let sr2 = snapped(r, c.scale);
            if dlg.armed {
                c.fill_rr(sr2, 8.0, t.red_bg);
                c.fill_ring_rr(sr2, 8.0, sr2.inset(1.0), 7.0, rgba(255, 120, 125, 0.35));
                icons::draw(
                    c,
                    "trash",
                    r.x + 9.0,
                    r.y + (30.0 - 16.0) / 2.0,
                    16.0,
                    t.red,
                );
                let style = sans_control(12.0, Weight::MEDIUM, t.red);
                self.text.draw(
                    c,
                    r.x + 9.0 + 16.0 + 6.0,
                    r.y + (30.0 - 18.0) / 2.0,
                    "Confirm",
                    &style,
                );
            } else {
                if hovered {
                    c.fill_rr(sr2, 8.0, t.hover);
                    c.fill_ring_rr(sr2, 8.0, sr2.inset(1.0), 7.0, rgba(255, 120, 125, 0.32));
                }
                icons::draw(
                    c,
                    "trash",
                    r.x + (r.w - 16.0) / 2.0,
                    r.y + (r.h - 16.0) / 2.0,
                    16.0,
                    if hovered { t.red } else { t.muted },
                );
            }
        }

        // ----------------------------------------------------------- spinner
        for i in 0..3 {
            let (up, down) = (dl.chev_up[i], dl.chev_dn[i]);
            let (hu, hd) = (
                self.hover
                    == Some(match i {
                        0 => Action::DlgHourUp,
                        1 => Action::DlgMinUp,
                        _ => Action::DlgAmPm,
                    }),
                self.hover
                    == Some(match i {
                        0 => Action::DlgHourDown,
                        1 => Action::DlgMinDown,
                        _ => Action::DlgAmPm,
                    }),
            );
            for (r, hovered, icon) in [(up, hu, "chevUp"), (down, hd, "chevDown")] {
                if hovered {
                    c.fill_rr(snapped(r, c.scale), 7.0, t.select);
                }
                icons::draw(
                    c,
                    icon,
                    r.x + (62.0 - 14.0) / 2.0,
                    r.y + (24.0 - 14.0) / 2.0,
                    14.0,
                    if hovered { t.ink } else { t.faint },
                );
            }
        }
        for (i, &r) in dl.digit.iter().enumerate() {
            let sr2 = snapped(r, c.scale);
            c.fill_rr(sr2, 8.0, t.wash(0.03));
            c.fill_ring_rr(sr2, 8.0, sr2.inset(1.0), 7.0, t.line);
            let top = r.y + 1.0 + (58.0 - 42.0) / 2.0;
            if i == 2 {
                let style = sans_control(18.0, Weight::MEDIUM, t.muted)
                    .line_height(42.0 / 18.0)
                    .tracking_px(0.72);
                self.text.draw_center(
                    c,
                    r.x + 1.0,
                    r.w - 2.0,
                    top,
                    if dlg.pm { "PM" } else { "AM" },
                    &style,
                );
            } else {
                let value = if i == 0 { dlg.hour } else { dlg.minute };
                let style = sans_control(28.0, Weight::NORMAL, t.ink).line_height(42.0 / 28.0);
                self.text
                    .draw_center(c, r.x + 1.0, r.w - 2.0, top, &format!("{value:02}"), &style);
            }
        }
        let colon = sans_control(26.0, Weight::MEDIUM, t.faint).line_height(39.0 / 26.0);
        self.text.draw(c, dl.colon.x, dl.colon.y, ":", &colon);

        // ----------------------------------------------------------- summary
        let (line, err) = dlg.summary_line(now);
        let style = sans(12.5, Weight::NORMAL, if err { t.red } else { t.muted }).line_height(1.5);
        self.text
            .draw_center(c, dl.summary.x, dl.summary.w, dl.summary.y, &line, &style);

        // ------------------------------------------------------------ fields
        for (i, r) in dl.icon.iter().enumerate() {
            let name = ["pencil", "text", "calendar", "tag", "bell", "snooze"][i];
            icons::draw(c, name, r.x, r.y, 15.0, t.faint);
        }

        let focus = dlg.focus;
        // Persistent labels above fields (placeholders are examples only).
        let field_label = sans(12.5, Weight::MEDIUM, t.muted).line_height(1.5);
        for (rect, text) in [
            (dl.field[0], "Title"),
            (dl.field[1], "Description (optional)"),
            (dl.field[2], "Date"),
            (dl.field[3], "Tags (optional)"),
            (dl.sound, "Sound"),
            (dl.snooze, "Snooze"),
        ] {
            self.text.draw(c, rect.x, rect.y - 25.5, text, &field_label);
        }
        self.field(
            c,
            dl.field[0],
            focus == Some(0),
            &dlg.title.text,
            Some(dlg.title.caret),
            dlg.title.selection(),
            "",
            t.faint,
        );
        self.textarea(
            c,
            dl.field[1],
            focus == Some(1),
            &dlg.desc.text,
            Some(dlg.desc.caret),
            dlg.desc.selection(),
            "",
            t.faint,
        );
        // `textarea { resize: vertical }` paints Chrome's 3-groove corner grip.
        {
            let f = dl.field[1];
            let cx = f.right() - 2.0;
            let cy = f.bottom() - 2.0;
            for k in 0..3 {
                for step in 0..5 {
                    let x = (cx - 4.0 * k as f32 - step as f32).round();
                    let y = (cy - step as f32).round();
                    c.fill(R::new(x, y, 1.0, 1.0), t.wash(0.16));
                }
            }
        }

        // The native date field prints its value as the locale short date.
        self.field(
            c,
            dl.field[2],
            focus == Some(2),
            &dlg.date.text,
            Some(dlg.date.caret),
            dlg.date.selection(),
            "mm/dd/yyyy",
            t.faint,
        );
        self.date_indicator(c, dl.field[2]);
        if let Some(r) = dl.next {
            let style = sans(13.0, Weight::NORMAL, t.muted).line_height(1.5);
            let hovered = self.hover == Some(Action::DlgNext);
            self.text.draw(
                c,
                r.x,
                r.y,
                "Next occurrence",
                &sans(13.0, Weight::NORMAL, if hovered { t.ink } else { t.muted }).line_height(1.5),
            );
            let _ = style;
        }

        self.field(
            c,
            dl.field[3],
            focus == Some(3),
            &dlg.tags.text,
            Some(dlg.tags.caret),
            dlg.tags.selection(),
            "work, home",
            t.faint,
        );

        // ------------------------------------------------------------ repeat
        self.checkbox(c, dl.check, dlg.repeat);
        let repeat = sans(13.5, Weight::NORMAL, t.ink).line_height(1.5);
        self.text
            .draw(c, dl.repeat_label.x, dl.repeat_label.y, "Repeat", &repeat);
        if !dlg.repeat {
            if let Some(secs) = dlg.kept {
                let hint = sans(12.0, Weight::NORMAL, t.faint).line_height(1.5);
                let x = dl.repeat_label.x + dl.repeat_label.w + 10.0;
                self.text.draw(
                    c,
                    x,
                    dl.repeat_label.y + (20.25 - 18.0) / 2.0,
                    &format!("every {} (set from the CLI)", repeat_text(secs)),
                    &hint,
                );
            }
        }

        if dlg.repeat {
            for (label, r, on, action) in [
                (
                    "Weekly",
                    dl.mode_weekly,
                    !dlg.monthly,
                    Action::DlgMode(false),
                ),
                (
                    "Monthly",
                    dl.mode_monthly,
                    dlg.monthly,
                    Action::DlgMode(true),
                ),
            ] {
                let hovered = self.hover == Some(action);
                let sr2 = snapped(r, c.scale);
                c.fill_rr(sr2, 8.0, if on { t.btn_bg } else { t.wash(0.02) });
                c.fill_ring_rr(
                    sr2,
                    8.0,
                    sr2.inset(1.0),
                    7.0,
                    if on {
                        t.btn_bg
                    } else if hovered {
                        t.line_strong
                    } else {
                        t.line
                    },
                );
                let color = if on {
                    t.btn_fg
                } else if hovered {
                    t.ink
                } else {
                    t.muted
                };
                let style = sans_control(12.0, Weight::MEDIUM, color);
                let m = self.text.measure(label, &style, c.scale);
                self.text.draw(
                    c,
                    r.x + (r.w - m.width) / 2.0,
                    r.y + (r.h - m.height) / 2.0,
                    label,
                    &style,
                );
            }
        }
        if let Some(r) = dl.month_note {
            let dom = parse_date(dlg.date.text.trim())
                .map_or_else(|| Local::now().day().to_string(), |d| d.day().to_string());
            let note = sans(13.0, Weight::NORMAL, t.muted).line_height(1.5);
            self.text.draw(
                c,
                r.x,
                r.y + (r.h - 19.5) / 2.0,
                &format!("on day {dom} of each month"),
                &note,
            );
        }

        for (i, r) in dl.days.iter().enumerate() {
            let on = dlg.days[i];
            let hovered = self.hover == Some(Action::DlgDay(i as u8));
            let sr2 = snapped(*r, c.scale);
            c.fill_rr(sr2, 8.0, if on { t.btn_bg } else { t.wash(0.02) });
            c.fill_ring_rr(
                sr2,
                8.0,
                sr2.inset(1.0),
                7.0,
                if on {
                    t.btn_bg
                } else if hovered {
                    t.line_strong
                } else {
                    t.line
                },
            );
            let color = if on {
                t.btn_fg
            } else if hovered {
                t.ink
            } else {
                t.muted
            };
            let style = sans_control(12.0, Weight::MEDIUM, color);
            let m = self.text.measure(DAY_SHORT[i], &style, c.scale);
            self.text.draw_center(
                c,
                r.x,
                r.w,
                r.y + (36.0 - m.height) / 2.0,
                DAY_SHORT[i],
                &style,
            );
        }

        // -------------------------------------------------------- sound/snooze
        let sound_label: String = if dlg.sound >= SOUNDS.len() {
            match &dlg.custom_sound {
                Some(p) => std::path::Path::new(p)
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "Custom file".to_string()),
                None => "Custom file…".to_string(),
            }
        } else {
            SOUNDS[dlg.sound].1.to_string()
        };
        self.select_box(
            c,
            dl.sound,
            &sound_label,
            self.hover == Some(Action::DlgSound),
        );
        let play_hover = self.hover == Some(Action::DlgPlay);
        let play = snapped(dl.play, c.scale);
        if play_hover {
            c.fill_rr(play, 8.0, t.hover);
            c.fill_ring_rr(play, 8.0, play.inset(1.0), 7.0, t.line);
        }
        icons::draw(
            c,
            "play",
            dl.play.x + (30.0 - 15.0) / 2.0,
            dl.play.y + (30.0 - 15.0) / 2.0,
            15.0,
            if play_hover { t.ink } else { t.muted },
        );

        let snooze = format!("Snooze {}", SNOOZES[dlg.snooze].1);
        self.select_box(c, dl.snooze, &snooze, self.hover == Some(Action::DlgSnooze));

        // ----------------------------------------------------------- actions
        let problem = dlg.problem(now).is_some();
        if problem {
            self.primary_button_disabled(c, dl.save, "Save");
        } else {
            self.primary_button(c, dl.save, "Save", self.hover == Some(Action::DlgSave));
        }
        self.plain_button(c, dl.cancel, "Cancel", self.hover == Some(Action::DlgClose));

        // Put back everything outside the scrollport, then repaint the border.
        for (y0, rows) in keep {
            let a = y0 as usize * stride;
            c.pixmap.data_mut()[a..a + rows.len()].copy_from_slice(&rows);
        }

        // --------------------------------------------------------- scrollbar
        if dl.content_h > dl.inner.h + 0.01 {
            let track = R::new(
                dl.panel.right().floor() - 13.0,
                dl.panel.y + 1.0,
                12.0,
                dl.panel.h - 2.0,
            );
            let scroll_h = dl.content_h + 48.0;
            let th = (track.h * track.h / scroll_h).max(24.0).min(track.h);
            let maxs = (dl.content_h - dl.inner.h).max(0.0);
            let ty = track.y
                + 1.0
                + if maxs > 0.0 {
                    dl.scroll / maxs * (track.h - th - 2.0)
                } else {
                    0.0
                };
            self.scrollbar(c, R::new(track.x, ty, track.w, th));
        }

        // -------------------------------------------------------------- menu
        if let Some((menu, items)) = &dl.menu {
            c.drop_shadow(*menu, 0.0, 14.0, 34.0, -14.0, rgba(0, 0, 0, 0.9));
            let ms = snapped(*menu, c.scale);
            c.fill_rr(ms, 8.0, t.bg);
            c.fill_ring_rr(ms, 8.0, ms.inset(1.0), 7.0, t.line_strong);
            for (i, r) in items.iter().enumerate() {
                let hovered = self.hover == Some(Action::DlgMenu(i as u8));
                let chosen = if dl.menu_kind == 0 {
                    dlg.sound == i
                } else {
                    dlg.snooze == i
                };
                // Selected ≠ hovered: checkmark + select background is
                // the committed value; hover/active is a lighter wash.
                // Reserve the check slot in every row (no label shift).
                // "Custom file…" is a separate action: divider above it.
                if dl.menu_kind == 0 && i == SOUNDS.len() {
                    c.hline(r.x + 6.0, r.y, r.w - 12.0, t.line);
                }
                if chosen {
                    c.fill_rr(*r, 7.0, t.select);
                    icons::draw(
                        c,
                        "check",
                        r.x + 10.0,
                        r.y + (32.0 - 13.0) / 2.0,
                        13.0,
                        t.ink,
                    );
                } else if hovered || dlg.menu_pos == Some(i) {
                    c.fill_rr(*r, 7.0, t.wash(0.06));
                }
                let label = if dl.menu_kind == 0 {
                    if i >= SOUNDS.len() {
                        "Custom file…".to_string()
                    } else {
                        SOUNDS[i].1.to_string()
                    }
                } else {
                    format!("Snooze {}", SNOOZES[i].1)
                };
                let style = sans_control(
                    13.5,
                    if chosen {
                        Weight::MEDIUM
                    } else {
                        Weight::NORMAL
                    },
                    if chosen || hovered || dlg.menu_pos == Some(i) {
                        t.ink
                    } else {
                        t.muted
                    },
                );
                self.text
                    .draw(c, r.x + 32.0, r.y + (32.0 - 20.25) / 2.0, &label, &style);
            }
        }

        if let Some(cal) = &dl.calendar {
            self.draw_calendar(c, cal, &dlg, now);
        }
    }

    fn select_box(&mut self, c: &mut Canvas, r: R, label: &str, hovered: bool) {
        let t = self.theme;
        let sr = snapped(r, c.scale);
        c.fill_rr(sr, 8.0, t.wash(0.024));
        c.fill_ring_rr(
            sr,
            8.0,
            sr.inset(1.0),
            7.0,
            if hovered { t.wash(0.14) } else { t.line },
        );
        let style = sans_control(14.0, Weight::NORMAL, t.faint).line_height(1.5);
        self.text
            .draw(c, r.x + 13.0, r.y + (38.0 - 21.0) / 2.0, label, &style);
        icons::draw(
            c,
            "chevDown",
            r.right() - 19.0,
            r.y + (38.0 - 12.0) / 2.0,
            12.0,
            t.faint,
        );
    }

    /// `opacity: .4` on the disabled Save button, via a local layer.
    fn primary_button_disabled(&mut self, c: &mut Canvas, r: R, label: &str) {
        let s = c.scale;
        let m = 40.0f32;
        let w = ((r.w + m * 2.0) * s).round() as u32;
        let h = ((r.h + m * 2.0) * s).round() as u32;
        let Some(pm) = Pixmap::new(w, h) else { return };
        let mut tmp = Canvas::from_pixmap(pm, s);
        self.primary_button(&mut tmp, R::new(m, m, r.w, r.h), label, false);
        c.blit_alpha(
            &tmp.pixmap,
            ((r.x - m) * s).round() as i32,
            ((r.y - m) * s).round() as i32,
            0.4,
        );
    }

    // ----------------------------------------------------------------- toast

    fn draw_toast(&mut self, c: &mut Canvas, l: &Layout) {
        let Some((card, dismiss)) = l.toast else {
            return;
        };
        let Some((text, _)) = self.toast.clone() else {
            return;
        };
        let t = self.theme;
        c.drop_shadow(card, 0.0, 24.0, 50.0, -24.0, rgba(0, 0, 0, 0.95));
        let (banner_top, banner_bottom) = t.toast_banner();
        gradient_panel(
            c,
            card,
            14.0,
            13.0,
            14.0,
            banner_top,
            banner_bottom,
            t.line_strong,
            None,
            None,
            if t.dark {
                rgba(255, 255, 255, 0.08)
            } else {
                rgba(255, 255, 255, 0.9)
            },
        );
        let style = sans(13.0, Weight::NORMAL, t.ink)
            .line_height(1.5)
            .ellipsis(true)
            .max_width(dismiss.x - 16.0 - (card.x + 14.0));
        self.text
            .draw(c, card.x + 14.0, card.y + 12.0, &text, &style);
        let link = sans(
            13.0,
            Weight::NORMAL,
            if self.hover == Some(Action::ToastDismiss) {
                t.ink
            } else {
                t.muted
            },
        )
        .line_height(1.5);
        self.text.draw(c, dismiss.x, dismiss.y, "Dismiss", &link);
    }

    // ------------------------------------------------------ popup window

    /// Lays out one `Toast.vue` card. The popup is a fixed 380x172 window with
    /// a 12px transparent gutter; the card is a flex column whose footer is
    /// pinned to the bottom.
    pub fn layout_toast_card(&mut self, r: &Reminder, w: f32, h: f32, scale: f32) -> ToastLayout {
        let t = self.theme;
        let card = R::new(12.0, 12.0, (w - 24.0).max(0.0), (h - 24.0).max(0.0));
        let cx = card.x + 17.0;
        let cw = (card.w - 34.0).max(1.0);
        let cy = card.y + 15.0;

        // Header: 12px/1.5 line box, 16px logo centered in it.
        let head_h = 18.0;
        let head = body(12.0, Weight::NORMAL, t.muted).line_height(1.5);
        let time = format!("{}", r.due.format("%I:%M %p"));
        let time_w = self.text.measure(&time, &head, scale).width;

        // Title: 15px/1.32, -0.01em, two lines max.
        let title_style = sans(15.0, Weight::SEMIBOLD, t.ink)
            .line_height(1.32)
            .tracking_px(-0.15)
            .wrap(true)
            .max_width(cw);
        let title_text = self.clamp_lines(&r.message, &title_style, 2, scale);
        let title_h = self.text.measure(&title_text, &title_style, scale).height;
        let title = R::new(cx, cy + head_h + 6.0 + 2.0, cw, title_h);

        // Description: 12.5px/1.5 muted, two lines max.
        let desc = if r.description.trim().is_empty() {
            None
        } else {
            let style = body(12.5, Weight::NORMAL, t.muted)
                .line_height(1.5)
                .wrap(true)
                .max_width(cw);
            let text = self.clamp_lines(&r.description, &style, 2, scale);
            let dh = self.text.measure(&text, &style, scale).height;
            Some((R::new(cx, title.bottom() + 6.0, cw, dh), text))
        };

        // Footer buttons: 30px high, 0 12 padding, radius 10, 12.5px/500.
        let btn = sans_control(12.5, Weight::MEDIUM, t.ink).line_height(1.5);
        let dismiss_text = "Dismiss";
        let dismiss_w = 2.0 + 24.0 + self.text.measure(dismiss_text, &btn, scale).width;
        let by = card.bottom() - 15.0 - 30.0;
        let dismiss = R::new(card.right() - 17.0 - dismiss_w, by, dismiss_w, 30.0);
        let snooze_text = format!("Snooze {}", snooze_label(r.snooze_secs));
        let snooze_w = 2.0 + 24.0 + self.text.measure(&snooze_text, &btn, scale).width;
        let snooze = R::new(dismiss.x - 8.0 - snooze_w, by, snooze_w, 30.0);

        ToastLayout {
            card,
            logo: R::new(cx, cy + 1.0, 16.0, 16.0),
            head_y: cy,
            app_x: cx + 16.0 + 8.0,
            time_x: card.right() - 17.0 - time_w,
            time_text: time,
            title,
            title_text,
            desc,
            snooze,
            snooze_text,
            dismiss,
        }
    }

    /// Draws the popup card. `alpha`/`dy` implement `toast-in` (opacity 0→1,
    /// translateY 8→0); at rest this paints straight into the window canvas.
    pub fn draw_toast_card(
        &mut self,
        c: &mut Canvas,
        l: &ToastLayout,
        hover: Option<u8>,
        alpha: f32,
        dy: f32,
    ) {
        if alpha >= 0.999 && dy.abs() < 0.01 {
            self.paint_toast_card(c, l, hover, 0.0);
            return;
        }
        let Some(pm) = Pixmap::new(c.width(), c.height()) else {
            return;
        };
        let mut tmp = Canvas::from_pixmap(pm, c.scale);
        self.paint_toast_card(&mut tmp, l, hover, dy);
        c.blit_alpha(&tmp.pixmap, 0, 0, alpha);
    }

    fn paint_toast_card(&mut self, c: &mut Canvas, l: &ToastLayout, hover: Option<u8>, dy: f32) {
        let t = self.theme;
        let card = R::new(l.card.x, l.card.y + dy, l.card.w, l.card.h);

        // `.toast-card`: shadow, gradient, hairline, inset top highlight.
        c.drop_shadow(card, 0.0, 24.0, 50.0, -22.0, rgba(0, 0, 0, 0.9));
        let rad = snap(16.0, c.scale);
        let (toast_top, toast_bottom) = t.toast_grad();
        gradient_panel(
            c,
            card,
            rad,
            (rad - 1.0).max(0.0),
            16.0,
            toast_top,
            toast_bottom,
            t.line_strong,
            None,
            None,
            if t.dark {
                rgba(255, 255, 255, 0.07)
            } else {
                rgba(255, 255, 255, 0.9)
            },
        );

        // Header.
        self.ensure_toast_logo(c.scale);
        if let Some(logo) = &self.toast_logo {
            c.blit(
                logo,
                (l.logo.x * c.scale).round() as i32,
                ((l.logo.y + dy) * c.scale).round() as i32,
            );
        }
        let head = body(12.0, Weight::NORMAL, t.muted).line_height(1.5);
        let app = body(12.0, Weight::MEDIUM, t.muted).line_height(1.5);
        let y = l.head_y + dy;
        self.text.draw(c, l.app_x, y, "Remind", &app);
        self.text.draw(c, l.time_x, y, &l.time_text, &head);

        // Title and description.
        let title_style = sans(15.0, Weight::SEMIBOLD, t.ink)
            .line_height(1.32)
            .tracking_px(-0.15)
            .wrap(true)
            .max_width(l.title.w);
        self.text
            .draw(c, l.title.x, l.title.y + dy, &l.title_text, &title_style);
        if let Some((r, text)) = &l.desc {
            let style = body(12.5, Weight::NORMAL, t.muted)
                .line_height(1.5)
                .wrap(true)
                .max_width(r.w);
            self.text.draw(c, r.x, r.y + dy, text, &style);
        }

        // Footer.
        self.toast_button(
            c,
            R::new(l.snooze.x, l.snooze.y + dy, l.snooze.w, l.snooze.h),
            &l.snooze_text,
            false,
            hover == Some(0),
        );
        self.toast_button(
            c,
            R::new(l.dismiss.x, l.dismiss.y + dy, l.dismiss.w, l.dismiss.h),
            "Dismiss",
            true,
            hover == Some(1),
        );
    }

    fn ensure_toast_logo(&mut self, scale: f32) {
        let px = (16.0 * scale).round().max(1.0) as u32;
        if self.toast_logo_px == px && self.toast_logo.is_some() {
            return;
        }
        if let Some(src) = &self.logo_src {
            self.toast_logo = crate::gfx::downscale(src, px, px);
            self.toast_logo_px = px;
        }
    }

    fn toast_button(&mut self, c: &mut Canvas, r: R, label: &str, primary: bool, hovered: bool) {
        let t = self.theme;
        if primary {
            let (top, bottom) = if hovered {
                (rgb(0x2f6fe0), rgb(0x1d55d8))
            } else {
                (t.primary_top(), t.primary_bottom())
            };
            let rad = snap(8.0, c.scale);
            button_chrome_primary(
                c,
                r,
                rad,
                top,
                bottom,
                if hovered {
                    rgba(150, 195, 255, 0.7)
                } else {
                    t.primary_border()
                },
            );
        } else {
            button_chrome_plain(
                c,
                r,
                8.0,
                t.wash(if hovered { 0.06 } else { 0.02 }),
                if hovered { t.wash(0.22) } else { t.line },
            );
        }
        let fg = if primary { Color::WHITE } else { t.ink };
        let style = sans_control(12.5, Weight::MEDIUM, fg).line_height(1.5);
        let m = self.text.measure(label, &style, c.scale);
        self.text.draw(
            c,
            r.x + (r.w - m.width) / 2.0,
            r.y + (30.0 - 18.75) / 2.0,
            label,
            &style,
        );
    }

    /// Truncates `text` to at most `lines` wrapped lines, adding an ellipsis.
    fn clamp_lines(&mut self, text: &str, style: &TextStyle, lines: usize, scale: f32) -> String {
        let limit = style.size * style.line_height * lines as f32 + 0.01;
        if self.text.measure(text, style, scale).height <= limit {
            return text.to_string();
        }
        let mut lo = 0usize;
        let mut hi = text.chars().count();
        while lo < hi {
            let mid = (lo + hi).div_ceil(2);
            let candidate: String = text.chars().take(mid).collect::<String>() + "…";
            if self.text.measure(&candidate, style, scale).height <= limit {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        text.chars().take(lo).collect::<String>() + "…"
    }

    fn scrollbar(&mut self, c: &mut Canvas, r: R) {
        let t = self.theme;
        let s = c.scale;
        let outer = snapped(r, s);
        let inner = R::new(outer.x + 3.0, outer.y + 3.0, outer.w - 6.0, outer.h - 6.0);
        c.fill_rr(inner, 3.0, t.wash(0.12));
        // The opaque `t.bg` ring matches the canvas only in dark mode; in
        // light mode it shows as a mismatched halo on the dialog panel.
        if t.dark {
            c.fill_ring_rr(outer, 6.0, inner, 3.0, t.bg);
        }
    }

    fn draw_scrollbar(&mut self, c: &mut Canvas, l: &Layout) {
        let Some(thumb) = l.thumb else { return };
        self.scrollbar(c, thumb);
    }

    // ---------------------------------------------------------------- chrome

    fn ensure_chrome(&mut self, c: &Canvas, l: &Layout) {
        let (w, h, scale, dark) = (c.width(), c.height(), c.scale, self.theme.dark);
        let head_bottom = l.head.bottom();
        // `.page-head` (dashboard) has a fixed rule; the settings `.top` rule
        // scrolls with the page and is painted by `draw_settings`.
        let line = !self.view_settings;
        if let Some(ch) = &self.chrome {
            if ch.w == w
                && ch.h == h
                && (ch.scale - scale).abs() < 1e-4
                && ch.dark == dark
                && ch.line == line
                && (ch.head_bottom - head_bottom).abs() < 1e-4
            {
                return;
            }
        }
        let Some(mut pixmap) = Pixmap::new(w, h) else {
            return;
        };
        paint_chrome(&mut pixmap, w, h, scale, &self.theme, l.stacked);
        let mut canvas = Canvas::from_pixmap(pixmap, scale);
        let logical_w = w as f32 / scale;
        if l.stacked {
            // The sidebar collapses into a 57px bar with a bottom border.
            canvas.hline(0.0, STACK_TOP - 1.0, logical_w, self.theme.line);
        } else {
            canvas.vline(SIDEBAR - 1.0, 0.0, h as f32 / scale, self.theme.line);
        }
        if line {
            let line_y = ((head_bottom * scale).round() - 1.0) / scale;
            let x0 = if l.stacked { 0.0 } else { SIDEBAR };
            canvas.hline(x0, line_y, logical_w - x0, self.theme.line);
        }
        self.chrome = Some(Chrome {
            w,
            h,
            scale,
            dark,
            line,
            head_bottom,
            pixmap: canvas.pixmap,
        });
    }
}

/// Flat canvas: solid theme background, no gradient rays or washes.
/// (The old Resend-style blue ray stack read as a blue light in the
/// background and fought the flat dashboard surfaces; removed.)
fn paint_chrome(pixmap: &mut Pixmap, _w: u32, _h: u32, _scale: f32, t: &Theme, _stacked: bool) {
    pixmap.fill(t.bg);
}
