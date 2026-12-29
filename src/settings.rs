//! The settings window: a floating sidebar and grouped cards, in the manner of Telegram on iPad and Mac.
use cosmic_text::Align;
use tiny_skia::Pixmap;

use crate::canvas::*;

use crate::jobs::{Job, JobState};
use dictagram::subs::{STYLES, Style};

#[path = "onboard.rs"]
pub mod onboard;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tab { Dictation, Files, Languages, Models, History, About }

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Item { Win(u8),
    Tab(Tab), Subs(Style), Shortcut, Language, Mixed, Paragraphs, Paste, Enter, PasteNote, Autostart, Words,
    File, FileLangs, Format(&'static str), Stop, Copy, Folder, Close, Auto, Archive(&'static str), Select(&'static str), Download(usize), Remove(usize),
    Pause(usize), Discard(usize), CopyLink(usize), Row(usize), ModelsOpen, ModelsMove, Import,
    Mic, Silence, KeepHistory, ClearHistory, Entry(usize), Expand(&'static str), Use(&'static str, usize),
    TalkKey(&'static str), PanelSize(&'static str), KeepReady(u32), Sounds, NoPeriod, Digits, Reset, Web(&'static str), DataFolder, 
    Forget(usize), Export, Unqueue(usize), OutHere, OutPick,
    Start, Unstage(usize), ClearStaged, Setup, Onboard(u8), Pick(usize),
}

/// What `ARMED` holds while "reset" or "clear history" waits for its second click.
pub const ARM_RESET: usize = usize::MAX - 1;
pub const ARM_CLEAR: usize = usize::MAX - 2;

#[derive(Clone)]
pub enum State {
    Missing,
    /// Half downloaded and not running: bytes kept.
    Partial(u64),
    Loading { done: u64, total: u64, speed: f32, waiting: Option<u64>, core: bool, queued: bool },
    Failed(String),
    Installed,
}

/// One downloadable model file, as the Models page lists it.
/// The language whose list of models is open.
pub static OPEN: std::sync::Mutex<&str> = std::sync::Mutex::new("");

/// The model whose trash button was pressed once and now asks "Delete?".
pub static ARMED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(usize::MAX);

/// The models a new user needs: the best one for each keyboard language.
pub fn starter(codes: &[&str], files: &[&'static str]) -> Vec<&'static str> {
    let mut out = Vec::new();
    for &code in codes {
        let want = if code == "en" { "en-ru-uk" } else { code };
        let stem = |f: &'static str| f.trim_end_matches(".tzf");
        let found = files.iter().copied().find(|f| stem(f) == want)
            .or_else(|| files.iter().copied().filter(|f| stem(f).split('-').any(|c| c == code)).min_by_key(|f| f.len()));
        if let Some(f) = found.filter(|f| !out.contains(f)) {
            out.push(f);
        }
    }
    out
}

/// Languages with several models get a drop-down that lists each one.
fn with_models(m: &Model, rows: Vec<Row>) -> Vec<Row> {
    let open = *OPEN.lock().unwrap();
    let mut out = Vec::new();
    for mut r in rows {
        let Some(code) = r.badge else { out.push(r); continue };
        let stem = |p: &Pack| p.file.trim_end_matches(".tzf");
        let packs: Vec<&Pack> = m.packs.iter().filter(|p| stem(p).split('-').any(|c| c == code)).collect();
        if packs.len() < 2 {
            if let Some(p) = packs.first().filter(|p| matches!(p.state, State::Installed)) {
                r.note = r.note.replace("Downloaded", &format!("Model: {}", p.file));
                r.extra = Some(("Delete", Item::Remove(p.pack)));
            }
            out.push(r);
            continue;
        }
        let name = r.label.clone();
        let parked = match r.right { Right::Parked(chosen) => Some(chosen), _ => None };
        r.right = Right::Value(if open == code { "Hide".into() } else { format!("{} models", packs.len()) });
        r.item = Some(Item::Expand(code));
        r.extra = None;
        let order: &[&str] = match code { "en" => &["en-ru-uk", "en-es-it-pt", "en-fa"], "fa" => &["fa", "en-fa"], "bn" => &["bn"], _ => &[] };
        let have: Vec<&str> = packs.iter().filter(|p| matches!(p.state, State::Installed)).map(|p| stem(p)).collect();
        let saved = std::fs::read_to_string(std::path::Path::new(&m.folder).join(format!("{code}.use"))).unwrap_or_default();
        let used = have.iter().find(|h| **h == saved.trim()).or_else(|| order.iter().find_map(|o| have.iter().find(|h| *h == o))).or(have.first()).copied();
        if let Some(p) = packs.iter().find(|p| used == Some(stem(p))) {
            r.note = r.note.replace("Downloaded", &format!("Model: {}", p.file));
        }
        if !have.is_empty() {
            (r.right, r.item) = match parked {
                Some(chosen) => (Right::Parked(chosen), Some(Item::Select(code))),
                None => (Right::Nothing, None),
            };
        }
        out.push(r);
        if have.is_empty() && open != code {
            continue;
        }
        for p in &packs {
            let size = mb(p.bytes as u64);
            let (right, item, extra) = match p.state {
                State::Installed if used == Some(stem(p)) => (Right::Chosen, Some(Item::Use(code, p.pack)), None),
                State::Installed => (Right::Pill("Use"), Some(Item::Use(code, p.pack)), None),
                _ => actions(&p.state, p.pack),
            };
            let extra = if matches!(p.state, State::Installed) { Some(("Delete", Item::Remove(p.pack))) } else { extra };
            let note = match &p.state {
                State::Installed => format!("{}  \u{b7}  {}", if used == Some(stem(p)) { "In use now" } else { "Downloaded" }, p.file),
                State::Missing => format!("{size}  \u{b7}  {}", p.file),
                State::Partial(done) => format!("Paused, {} of {size} kept", mb(*done)),
                State::Failed(e) => e.clone(),
                state => progress_note(state),
            };
            let label = if stem(p).contains('-') { p.title.clone() } else { format!("{} only", p.title) };
            out.push(Row { label, note, right, item, extra, badge: Some("sub") });
        }
        if !have.is_empty() {
            let chosen = m.languages.iter().any(|l| l.code == code && l.selected);
            let right = Right::Switch(chosen);
            out.push(Row { label: format!("Always dictate in {name}"), note: "Instead of Auto-Detect".into(), right, item: Some(if chosen { Item::Auto } else { Item::Select(code) }), extra: None, badge: Some("sub") });
        }
    }
    out
}

#[derive(Clone)]
pub struct Pack {
    pub pack: usize,
    pub file: &'static str,
    pub title: String,
    pub bytes: u32,
    pub state: State,
}

#[derive(Clone)]
pub struct Lang {
    pub code: &'static str,
    pub pack: usize,
    pub name: &'static str,
    pub native: &'static str,
    pub mb: u32,
    /// Other languages that come in the same download.
    pub with: String,
    pub state: State,
    /// There is a keyboard for it on this PC.
    pub suggested: bool,
    pub selected: bool,
    pub archived: bool,
}

pub struct Model {
    /// Set while the first run is on screen.
    pub onboard: Option<onboard::Onboard>,
    pub tab: Tab,
    pub job: Option<Job>,
    pub queue: Vec<String>,
    /// Chosen but not started yet.
    pub staged: Vec<String>,
    pub subtitles: Style,
    pub file_langs: Vec<(&'static str, bool)>,
    pub formats: String,
    pub shortcut: String,
    pub talk: String,
    pub panel: String,
    pub sounds: bool,
    pub no_period: bool,
    pub latin_digits: bool,
    pub keep_ready: u32,
    pub out_dir: String,
    pub language: String,
    pub language_note: String,
    pub mixed: bool,
    pub paragraphs: bool,
    pub paste: bool,
    pub enter: bool,
    pub paste_note: bool,
    pub autostart: bool,
    pub mic: String,
    pub silence: String,
    pub packs: Vec<Pack>,
    pub folder: String,
    pub space: String,
    pub keep_history: bool,
    /// (when, text), newest first.
    pub history: Vec<(String, String)>,
    pub languages: Vec<Lang>,
    pub query: String,
    pub status: String,
    pub hover: Option<Item>,
    /// The switch that is moving, and how far it got (0..1).
    pub flip: Option<(Item, f32)>,
    /// How far a newly shown page has slid in (0..1).
    pub entered: f32,
}

const WHITE: Rgba = [244,245,248,255];
const GREY: Rgba = [138,138,138,255];
const BLUE: Rgba = [65,156,255,255]; // the app icon's blue
const LINK: Rgba = BLUE;
const GREEN: Rgba = [76,190,110,255];
const RED: Rgba = [232,115,122,255];
const PURPLE: Rgba = [160,130,230,255];
const CARD: Rgba = [28,28,28,255];
const EDGE: Rgba = [38,38,38,255];

enum Right {
    /// An archived language; true when it is the one chosen.
    Parked(bool), Switch(bool), Value(String), Nothing, Pill(&'static str), Chosen, Progress(u32) }

struct Row {
    label: String,
    note: String,
    right: Right,
    item: Option<Item>,
    /// Language code for a round avatar.
    badge: Option<&'static str>,
    /// A quiet action shown under the pointer, beside the main one.
    extra: Option<(&'static str, Item)>,
}

fn row(label: &str, note: &str, right: Right, item: Item) -> Row {
    Row { label: label.into(), note: note.into(), right, item: Some(item), extra: None, badge: None }
}

fn mb(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1_000_000.0)
}

/// What a download is doing, in one line.
fn progress_note(state: &State) -> String {
    match *state {
        State::Loading { queued: true, .. } => "Waiting for its turn".into(),
        State::Loading { done, total, waiting: Some(s), .. } => format!("No connection, trying again in {s} s  \u{b7}  {} of {} kept", mb(done), mb(total)),
        State::Loading { done, total, speed, core, .. } => {
            let what = if core { "Core files first  \u{b7}  " } else { "" };
            let left = if speed > 1.0 { (total.saturating_sub(done) as f32 / speed) as u64 } else { 0 };
            let eta = match left { 0 => String::new(), 1..60 => format!("  \u{b7}  {left} s left"), _ => format!("  \u{b7}  {} min left", left.div_ceil(60)) };
            format!("{what}{} of {}  \u{b7}  {:.0} KB/s{eta}", mb(done), mb(total), speed / 1000.0)
        }
        _ => String::new(),
    }
}

/// The main button and the quiet one for a model file in this state.
fn actions(state: &State, pack: usize) -> (Right, Option<Item>, Option<(&'static str, Item)>) {
    match *state {
        State::Missing => (Right::Pill("Download"), Some(Item::Download(pack)), Some(("Copy link", Item::CopyLink(pack)))),
        State::Partial(_) => (Right::Pill("Resume"), Some(Item::Download(pack)), Some(("Discard", Item::Discard(pack)))),
        State::Failed(_) => (Right::Pill("Retry"), Some(Item::Download(pack)), Some(("Discard", Item::Discard(pack)))),
        State::Loading { done, total, .. } => (Right::Progress((done * 100 / total.max(1)).min(99) as u32), Some(Item::Pause(pack)), Some(("Cancel", Item::Discard(pack)))),
        State::Installed => (Right::Nothing, None, Some(("Delete", Item::Remove(pack)))),
    }
}

#[derive(Clone, Copy)]
enum Icon { Mic, Transcribe, Globe, Box, Clock, Key, Lines, Check, Enter, Power, Swap, Folder, Pen, Bin, Sound, Number, Stop, Reset, Link, Save, Size, Chip, Info,  Note }

fn icon_of(i: Item) -> Option<Icon> {
    Some(match i {
        Item::Shortcut => Icon::Key, Item::Language | Item::FileLangs => Icon::Globe, Item::Mixed => Icon::Swap,
        Item::Paragraphs => Icon::Lines, Item::Words => Icon::Pen, Item::Mic | Item::Auto => Icon::Mic,
        Item::Silence | Item::KeepHistory => Icon::Clock, Item::ClearHistory => Icon::Bin,
        Item::Paste => Icon::Check, Item::Enter => Icon::Enter, Item::PasteNote => Icon::Note, Item::Autostart => Icon::Power,
        Item::ModelsOpen | Item::ModelsMove | Item::DataFolder => Icon::Folder, Item::Import => Icon::Box,
        Item::Sounds => Icon::Sound, Item::Digits => Icon::Number, Item::NoPeriod => Icon::Stop,
        Item::Reset => Icon::Reset, Item::Web(_) => Icon::Link, Item::Export => Icon::Save,
        _ => return None,
    })
}

fn ease(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

struct Page<'a> {
    p: &'a mut Painter,
    pix: Pixmap,
    hits: Vec<(Area, Item)>,
    s: f32,
    x: f32,
    y: f32,
    w: f32,
    hover: Option<Item>,
    flip: Option<(Item, f32)>,
    glow: f32,
    pending: Option<String>,
    terse: bool,
    entered: f32,
    card_no: usize,
}

impl Page<'_> {
    #[allow(clippy::too_many_arguments)]
    fn text(&mut self, t: &str, x: f32, y: f32, w: f32, size: f32, c: Rgba, bold: bool, align: Option<Align>) -> f32 {
        let s = self.s;
        self.p.text(&mut self.pix, t, x, y, w, size * s, c, bold, align).1
    }

    /// `t` cut to a single line of this width.
    fn fit(&mut self, t: &str, width: f32, size: f32) -> String {
        self.p.fit(t, width, size * self.s)
    }

    fn card(&mut self, a: Area, r: f32) {
        crate::overlay::slab(&mut self.pix, a, (r + 6.0) * self.s, [12, 12, 15], true, self.s);
    }

    fn icon(&mut self, kind: Icon, x: f32, y: f32, c: Rgba) {
        let g = match kind {
            Icon::Transcribe => return self.sheet_wave(x + 14.0 * self.s, y + 14.0 * self.s, c),
            Icon::Mic => '\u{E720}', Icon::Globe => '\u{E774}', Icon::Box => '\u{E896}',
            Icon::Clock => '\u{E81C}', Icon::Key => '\u{E765}', Icon::Lines => '\u{E8E4}', Icon::Check => '\u{E77F}',
            Icon::Enter => '\u{E751}', Icon::Power => '\u{E7E8}', Icon::Swap => '\u{E8AB}', Icon::Folder => '\u{E8B7}', Icon::Pen => '\u{E70F}', Icon::Bin => '\u{E74D}',
            Icon::Sound => '\u{E767}', Icon::Number => '\u{E8EF}', Icon::Stop => '\u{E915}', Icon::Reset => '\u{E72C}', Icon::Link => '\u{E71B}', Icon::Save => '\u{E74E}', Icon::Size => '\u{E740}', Icon::Chip => '\u{E950}', Icon::Info => '\u{E946}', Icon::Note => '\u{E8BD}',
        };
        let s = self.s;
        self.p.glyph(&mut self.pix, g, x + 14.0 * s, y + 14.0 * s, 16.0 * s, c);
    }

    /// A sheet with a sound wave on it: a recording that becomes text.
    fn sheet_wave(&mut self, cx: f32, cy: f32, c: Rgba) {
        let s = self.s;
        let at = |x: f32, y: f32| (cx + x * s, cy + y * s);
        let sheet = [at(-6.5, -8.0), at(2.0, -8.0), at(6.5, -3.5), at(6.5, 8.0), at(-6.5, 8.0)];
        crate::canvas::stroke_polygon(&mut self.pix, &sheet, c, 1.2 * s);
        crate::canvas::line(&mut self.pix, at(2.0, -8.0), at(2.0, -3.5), c, 1.2 * s);
        crate::canvas::line(&mut self.pix, at(2.0, -3.5), at(6.5, -3.5), c, 1.2 * s);
        for (x, h) in [(-3.3, 1.0), (-1.1, 3.4), (1.1, 2.2), (3.3, 0.8)] {
            crate::canvas::line(&mut self.pix, at(x, 2.5 - h), at(x, 2.5 + h), c, 1.2 * s);
        }
    }

    fn tile(&mut self, i: Icon, x: f32, y: f32) {
        let s = self.s;
        disc(&mut self.pix, x + 15.0 * s, y + 15.0 * s, 16.0 * s, [255, 255, 255, 20]);
        self.icon(i, x + s, y + s, [255, 255, 255, 255]);
    }

    /// The heading of the next card.
    fn title(&mut self, t: &str) {
        self.pending = Some(t.into());
    }

    fn switch(&mut self, x: f32, y: f32, on: bool, item: Option<Item>) {
        let s = self.s;
        let t = match self.flip { Some((i, t)) if Some(i) == item => ease(t), _ => 1.0 };
        let at = if on { t } else { 1.0 - t };
        let track = [x, y, 42.0 * s, 24.0 * s];
        if at < 1.0 {
            fill(&mut self.pix, track, 12.0 * s, [72, 72, 76, 255]);
        }
        if at > 0.0 {
            crate::canvas::face(&mut self.pix, track, 12.0 * s, s, at);
        }
        disc(&mut self.pix, x + (12.0 + 18.0 * at) * s, y + 12.0 * s, 10.0 * s, [255, 255, 255, 255]);
    }

    /// The lit header. It only moves for a moment after the window opens, so it is painted into a
    /// picture of its own and copied until something about it changes: scrolling costs nothing.
    fn hero(&mut self, keys: &str, tall: f32, paint: fn(&mut Self, &str, Area, f32)) {
        type Kept = Option<((u32, u32, u32, String), Pixmap)>;
        thread_local!(static KEPT: std::cell::RefCell<Kept> = Default::default());
        let (s, wide, high) = (self.s, self.w.round(), (tall * self.s).round());
        let pad = (28.0 * s).ceil() + 1.0; // as far as the light reaches
        let moment = (self.entered.min(2.4) * 30.0).floor() / 30.0;
        let wanted = (wide as u32, s.to_bits(), moment.to_bits(), keys.to_string());
        KEPT.with_borrow_mut(|kept| {
            if kept.as_ref().is_none_or(|k| k.0 != wanted) {
                let empty = Pixmap::new((wide + 2.0 * pad) as u32, (high + 2.0 * pad) as u32).expect("header size");
                let page = std::mem::replace(&mut self.pix, empty);
                paint(self, keys, [pad, pad, wide, high], moment);
                *kept = Some((wanted, std::mem::replace(&mut self.pix, page)));
            }
            let picture = &kept.as_ref().expect("just made").1;
            lay(&mut self.pix, picture, (self.x.round() - pad) as i32, (self.y.round() - pad) as i32);
        });
        self.y += (tall + 26.0) * s;
    }

    fn paint_hero(&mut self, says: &str, a: Area, moment: f32) {
        let (s, [x, y, w, _]) = (self.s, a);
        crate::overlay::slab(&mut self.pix, a, 24.0 * s, [12, 12, 15], true, s);
        crate::glow::draw(&mut self.pix, a, 24.0 * s, s, 1.7 + moment, 0.45, false);
        self.text(says, x, y + 18.0 * s, w, 17.0, WHITE, true, Some(Align::Center));
        // one path for each colour: hundreds of separate discs cost more than the rest of the page
        let mut unlit = tiny_skia::PathBuilder::new();
        for i in 0..54 {
            let mut column = tiny_skia::PathBuilder::new();
            let n = i as f32 / 53.0;
            let heard = (i as f32 * 0.55 + moment * 4.0).sin().abs() * (n * std::f32::consts::PI).sin();
            let mix = |a: f32, b: f32| (a + (b - a) * n) as u8;
            for j in -4i32..=4 {
                let lit = j == 0 || j.abs() as f32 <= heard * 4.4;
                let into = if lit { &mut column } else { &mut unlit };
                into.push_circle(x + w / 2.0 + (i as f32 - 26.5) * 5.0 * s, y + (72.0 + 4.2 * j as f32) * s, 1.4 * s);
            }
            crate::canvas::fill_path(&mut self.pix, column.finish(), [mix(84.0, 162.0), mix(214.0, 124.0), mix(236.0, 255.0), 235]);
        }
        crate::canvas::fill_path(&mut self.pix, unlit.finish(), [255, 255, 255, 14]);
    }

    fn heading(&mut self) {
        let Some(t) = self.pending.take() else { return };
        let s = self.s;
        let a = [self.x, self.y + 4.0 * s, (t.chars().count() as f32 * 7.0 + 22.0) * s, 22.0 * s];
        crate::overlay::slab(&mut self.pix, a, 11.0 * s, [12, 12, 15], false, s);
        self.text(&t, a[0], a[1] + 2.0 * s, a[2], 12.0, LINK, true, Some(Align::Center));
        self.y += 34.0 * s;
    }

    fn group(&mut self, rows: Vec<Row>) {
        let s = self.s;
        let terse = self.terse;
        let height = |r: &Row| if r.note.is_empty() || terse { 52.0 * s } else { 58.0 * s };
        // cards rise into place one after another
        let rise = (1.0 - ease((self.entered * 1.8 - self.card_no as f32 * 0.2).clamp(0.0, 1.0))) * 24.0 * s;
        self.card_no += 1;
        self.y += rise;
        self.heading();
        let screen = self.pix.height() as f32;
        for (_i, r) in rows.iter().enumerate() {
            let (y, h) = (self.y, height(r));
            self.y += h;
            let h = h - 8.0 * s;
            let (x, w) = if r.badge == Some("sub") { (self.x + 30.0 * s, self.w - 30.0 * s) } else { (self.x, self.w) };
            // only what is on screen is laid out: the language list is long
            if y + h < 0.0 || y > screen {
                continue;
            }
            crate::overlay::slab(&mut self.pix, [x, y, w, h], h / 2.0, [12, 12, 15], true, s);
            let over = (r.item.is_some() && self.hover == r.item) || r.extra.is_some_and(|e| self.hover == Some(e.1));
            if over {
                fill(&mut self.pix, [x + 4.0 * s, y + 3.0 * s, w - 8.0 * s, h - 6.0 * s], (h - 6.0 * s) / 2.0, [255, 255, 255, (16.0 * self.glow) as u8]);
            }
            let icon = r.item.and_then(icon_of);
            let lead = if icon.is_some() || r.badge.filter(|b| *b != "sub").is_some() { 44.0 * s } else { 0.0 };
                        let peek = if !self.terse { 1.0 } else if over { self.glow } else { 0.0 };
            let top = if r.note.is_empty() { 10.0 } else { 10.0 - 4.0 * peek };
            if let Some(code) = r.badge.filter(|b| *b != "sub") {
                const HUES: [Rgba; 6] = [[52,52,52,255]; 6];
                let n = code.bytes().map(|b| b as usize).sum::<usize>() % 6;
                disc(&mut self.pix, x + 31.0 * s, y + h / 2.0, 17.0 * s, HUES[n]);
                self.text(&code.to_uppercase(), x + 11.0 * s, y + h / 2.0 - 9.0 * s, 40.0 * s, 11.5, [255, 255, 255, 255], true, Some(Align::Center));
            } else if let Some(i) = icon {
                self.tile(i, x + 16.0 * s, y + h / 2.0 - 15.0 * s);
            }
            // one line each: what does not fit ends in an ellipsis
            let free = w - match (&r.right, r.extra) {
                (Right::Nothing, None) => 32.0,
                (Right::Nothing, Some((_, Item::Forget(_)))) => 112.0,
                _ => 214.0,
            } * s - lead;
            let free = if let Right::Value(t) = &r.right { w - lead - (t.chars().count() as f32 * 6.5 + 92.0) * s } else { free };
            let label = self.fit(&r.label, free, 14.5);
            let ink = if matches!(r.right, Right::Parked(_)) { GREY } else { WHITE };
            self.text(&label, x + 16.0 * s + lead, y + top * s, free, 14.5, ink, false, None);
            if !r.note.is_empty() && peek > 0.05 {
                let note = self.fit(&format!("\u{200e}{}", r.note), free, 12.0);
                self.text(&note, x + 16.0 * s + lead, y + (if self.terse { 22.0 } else { 27.0 }) * s, free, 11.5, [138, 138, 138, (255.0 * peek) as u8], false, None);
            }
            match &r.right {
                Right::Switch(on) => self.switch(x + w - 58.0 * s, y + h / 2.0 - 12.0 * s, *on, r.item),
                Right::Value(t) => {
                    let wide = (t.chars().count() as f32 * 6.5 + 46.0).min(290.0) * s;
                    let a = [x + w - 9.0 * s - wide, y + h / 2.0 - 14.0 * s, wide, 28.0 * s];
                    fill(&mut self.pix, a, 14.0 * s, [255, 255, 255, 20]);
                    self.text(t, a[0], a[1] + 5.0 * s, a[2] - 16.0 * s, 13.0, WHITE, true, Some(Align::Center));
                    // down for a list that drops, right for what opens elsewhere
                    let drops = matches!(r.item, Some(Item::Language | Item::Mic | Item::Silence | Item::FileLangs));
                    self.p.glyph(&mut self.pix, if drops { '\u{E70D}' } else { '\u{E76C}' }, a[0] + wide - 15.0 * s, y + h / 2.0, 9.0 * s, GREY);
                }
                Right::Pill(t) => {
                    let a = [x + w - 108.0 * s, y + h / 2.0 - 15.0 * s, 92.0 * s, 30.0 * s];
                    crate::canvas::face(&mut self.pix, a, 15.0 * s, s, 1.0);
                    if over {
                        fill(&mut self.pix, a, 15.0 * s, [255, 255, 255, 40]);
                    }
                    self.text(t, a[0], a[1] + 5.0 * s, a[2], 13.0, [255,255,255,255], true, Some(Align::Center));
                }
                Right::Parked(false) => {
                    let a = [x + w - 108.0 * s, y + h / 2.0 - 15.0 * s, 92.0 * s, 30.0 * s];
                    fill(&mut self.pix, a, 15.0 * s, [255, 255, 255, if over { 50 } else { 24 }]);
                    self.text("Select", a[0], a[1] + 5.0 * s, a[2], 13.0, WHITE, true, Some(Align::Center));
                }
                Right::Chosen | Right::Parked(true) => {
                    let (cx, cy) = (x + w - 32.0 * s, y + h / 2.0);
                    let badge = [cx - 12.0 * s, cy - 12.0 * s, 24.0 * s, 24.0 * s];
                    crate::canvas::face(&mut self.pix, badge, 12.0 * s, s, 1.0);
                    line(&mut self.pix, (cx - 5.5 * s, cy + 0.2 * s), (cx - 1.6 * s, cy + 4.0 * s), WHITE, 2.2 * s);
                    line(&mut self.pix, (cx - 1.6 * s, cy + 4.0 * s), (cx + 5.5 * s, cy - 3.6 * s), WHITE, 2.2 * s);
                }
                Right::Progress(pc) => {
                    let a = [x + w - 108.0 * s, y + h / 2.0 - 15.0 * s, 92.0 * s, 30.0 * s];
                    fill(&mut self.pix, a, 15.0 * s, [255, 255, 255, 36]);
                    fill(&mut self.pix, [a[0], a[1], (a[2] * *pc as f32 / 100.0).max(30.0 * s), a[3]], 15.0 * s, [255, 255, 255, 100]);
                    self.text(&format!("{pc}%"), a[0], a[1] + 5.0 * s, a[2], 13.0, [255, 255, 255, 255], true, Some(Align::Center));
                }
                Right::Nothing => if r.item == Some(Item::Words) { self.p.glyph(&mut self.pix, '\u{E76C}', x + w - 24.0 * s, y + h / 2.0, 10.0 * s, GREY); }
            }
            let waits = match r.item { Some(Item::Reset) => Some(ARM_RESET), Some(Item::ClearHistory) => Some(ARM_CLEAR), _ => None };
            if let Some(code) = waits.filter(|_| !over) {
                // the pointer left: the second click is no longer expected
                let _ = ARMED.compare_exchange(code, usize::MAX, std::sync::atomic::Ordering::Relaxed, std::sync::atomic::Ordering::Relaxed);
            }
            if let Some(item) = r.item {
                self.hits.push(([x, y, w, h], item));
            }
            let language = match (r.item, r.badge) {
                (Some(Item::Select(code)), Some(badge)) if badge != "sub" => Some(code),
                (None, Some(badge)) if badge != "sub" => Some(badge),
                _ => None,
            };
            if let Some(code) = language {
                let item = Item::Archive(code);
                let parked = matches!(r.right, Right::Parked(_));
                let hot = self.hover == Some(item);
                let wide = if hot { 80.0 } else { 32.0 } * s;
                // stays clear of the bin beside it, which widens when it asks to be sure
                let bin = match r.extra {
                    Some((_, Item::Remove(m))) if ARMED.load(std::sync::atomic::Ordering::Relaxed) == m => 86.0,
                    Some((_, Item::Remove(_))) => 38.0,
                    _ => 0.0,
                };
                let edge = if matches!(r.right, Right::Nothing) { 16.0 } else { 118.0 };
                let a = [x + w - (edge + bin) * s - wide, y + h / 2.0 - 16.0 * s, wide, 32.0 * s];
                fill(&mut self.pix, a, 16.0 * s, [255, 255, 255, if hot { 44 } else { 18 }]);
                if hot {
                    self.text(if parked { "Restore" } else { "Archive" }, a[0], a[1] + 6.0 * s, a[2], 13.0, WHITE, true, Some(Align::Center));
                } else {
                    self.p.glyph(&mut self.pix, if parked { '\u{E7A7}' } else { '\u{E7B8}' }, a[0] + wide / 2.0, a[1] + 16.0 * s, 13.0 * s, GREY);
                }
                self.hits.push((a, item));
            }
            if let Some((_, item @ Item::Remove(model))) = r.extra {
                use std::sync::atomic::Ordering::Relaxed;
                let hot = self.hover == Some(item);
                if !hot {
                    let _ = ARMED.compare_exchange(model, usize::MAX, Relaxed, Relaxed);
                }
                let armed = ARMED.load(Relaxed) == model;
                let wide = if armed { 80.0 } else { 32.0 } * s;
                let a = [x + w - 118.0 * s - wide, y + h / 2.0 - 16.0 * s, wide, 32.0 * s];
                fill(&mut self.pix, a, 16.0 * s, if armed { [229, 78, 70, 255] } else if hot { [229, 78, 70, 90] } else { [255, 255, 255, 18] });
                if armed {
                    self.text("Delete?", a[0], a[1] + 6.0 * s, a[2], 13.0, WHITE, true, Some(Align::Center));
                } else {
                    self.p.glyph(&mut self.pix, '\u{E74D}', a[0] + wide / 2.0, a[1] + 16.0 * s, 13.0 * s, if hot { WHITE } else { GREY });
                }
                self.hits.push((a, item));
            } else if let Some((label, item)) = r.extra.filter(|_| over) {
                let from_right = if matches!(r.right, Right::Nothing) { 96.0 } else { 196.0 };
                let a = [x + w - from_right * s, y + h / 2.0 - 15.0 * s, 80.0 * s, 30.0 * s];
                let hot = if label == "Copy link" { WHITE } else { RED };
                self.text(label, a[0], a[1] + 5.0 * s, a[2], 13.0, if self.hover == Some(item) { hot } else { GREY }, true, Some(Align::Center));
                self.hits.push((a, item));
            }
        }
        self.y += 14.0 * s - rise;
    }

    fn search(&mut self, query: &str, hint: &'static str) {
        let (s, x, w, y) = (self.s, self.x, self.w, self.y);
        let a = [x, y, w, 38.0 * s];
        fill(&mut self.pix, a, 19.0 * s, CARD);
        outline(&mut self.pix, a, 19.0 * s, if query.is_empty() { EDGE } else { [255, 255, 255, 190] }, 1.2 * s);
        ring(&mut self.pix, x + 21.0 * s, y + 18.0 * s, 6.0 * s, GREY, 1.6 * s);
        line(&mut self.pix, (x + 25.5 * s, y + 22.5 * s), (x + 30.0 * s, y + 27.0 * s), GREY, 1.6 * s);
        let (shown, colour) = if query.is_empty() { (hint, GREY) } else { (query, WHITE) };
        self.text(shown, x + 40.0 * s, y + 9.0 * s, w - 56.0 * s, 13.5, colour, false, None);
        self.y += 50.0 * s;
    }

    fn languages(&mut self, m: &Model) {
        self.search(&m.query, "Type to search languages");
        let row_of = |l: &Lang| {
            let mut note = if l.native == l.name { String::new() } else { format!("{}\u{200e}  \u{b7}  ", l.native) };
            note += &match &l.state {
                State::Installed => if l.archived { "Archived" } else { "Downloaded" }.to_string(),
                State::Failed(e) => e.clone(),
                State::Partial(done) => format!("Paused, {} of {} MB kept", mb(*done), l.mb),
                state @ State::Loading { .. } => progress_note(state),
                State::Missing => format!("{} MB", l.mb),
            };
            if !l.with.is_empty() && matches!(l.state, State::Missing | State::Installed) {
                note += &format!("  \u{b7}  with {}", l.with);
            }
            let (right, item, extra) = match l.state {
                State::Installed if l.archived => (Right::Parked(l.selected), Some(Item::Select(l.code)), None),
                State::Installed if l.selected => (Right::Chosen, Some(Item::Select(l.code)), None),
                State::Installed => (Right::Pill("Select"), Some(Item::Select(l.code)), None),
                _ => actions(&l.state, l.pack),
            };
            Row { label: l.name.to_string(), note, right, item, extra, badge: Some(l.code) }
        };
        let query = m.query.to_lowercase();
        if query.is_empty() && !m.languages.iter().any(|l| matches!(l.state, State::Installed)) {
            self.welcome(m);
        }
        if !query.is_empty() {
            let found: Vec<Row> = m.languages.iter().filter(|l| l.name.to_lowercase().contains(&query) || l.native.to_lowercase().contains(&query) || l.code == query).map(row_of).collect();
            if found.is_empty() {
                self.title("No language by that name");
            } else {
                self.title("Results");
                self.group(with_models(m, found));
            }
            return;
        }
        let installed: Vec<Row> = m.languages.iter().filter(|l| matches!(l.state, State::Installed) && !l.archived).map(row_of).collect();
        if !installed.is_empty() {
            self.title("Downloaded");
            let auto = if m.languages.iter().any(|l| l.selected) { Right::Pill("Select") } else { Right::Chosen };
            let mut rows = vec![row("Auto-Detect", "Picks among your active languages", auto, Item::Auto)];
            rows.extend(installed);
            self.group(with_models(m, rows));
        }
        let parked: Vec<Row> = m.languages.iter().filter(|l| matches!(l.state, State::Installed) && l.archived).map(row_of).collect();
        if !parked.is_empty() {
            self.title("Archived, used only when you select it");
            self.group(with_models(m, parked));
        }
        let mine: Vec<Row> = m.languages.iter().filter(|l| l.suggested && !matches!(l.state, State::Installed)).map(row_of).collect();
        if !mine.is_empty() {
            self.title("For your keyboards");
            self.group(with_models(m, mine));
        }
        let mut others: Vec<&Lang> = m.languages.iter().filter(|l| !l.suggested && !matches!(l.state, State::Installed)).collect();
        others.sort_by_key(|l| l.name);
        if !others.is_empty() {
            self.title("All languages");
            self.group(with_models(m, others.into_iter().map(row_of).collect()));
        }
    }

    /// The first run: one button that fetches what this PC's keyboards call for.
    fn welcome(&mut self, m: &Model) {
        let mine: Vec<&Lang> = m.languages.iter().filter(|l| l.suggested).collect();
        let files: Vec<&'static str> = m.packs.iter().map(|p| p.file).collect();
        let wanted = starter(&mine.iter().map(|l| l.code).collect::<Vec<_>>(), &files);
        let packs: Vec<&Pack> = m.packs.iter().filter(|p| wanted.contains(&p.file)).collect();
        let names = mine.iter().map(|l| l.name).collect::<Vec<_>>().join(" + ");
        let size = mb(packs.iter().map(|p| p.bytes as u64).sum());
        self.title("Welcome. One step and you can speak");
        let busy = packs.iter().any(|p| matches!(p.state, State::Loading { .. }));
        let first = if busy {
            row("Getting your languages ready", "You will be told here when you can start", Right::Nothing, Item::Tab(Tab::Languages))
        } else {
            let note = format!("{size}, matched to your keyboards. Works offline");
            row(&format!("Download {names}"), &note, Right::Pill("Download"), Item::Setup)
        };
        self.group(vec![first]);
    }

    fn storage(&mut self, m: &Model) {
        self.title("Where models live");
        self.group(vec![
            row("Models folder", &m.folder, Right::Value("Open".into()), Item::ModelsOpen),
            row("Move to another folder", &m.space, Right::Value("Choose\u{2026}".into()), Item::ModelsMove),
            row("Import a file", "A .gz or .tzf you fetched with a browser or download manager", Right::Value("Browse\u{2026}".into()), Item::Import),
        ]);
    }

    fn history(&mut self, m: &Model) {
        let mut top = vec![row("Keep history", "The last 300 dictations, stored only on this PC", Right::Switch(m.keep_history), Item::KeepHistory)];
        if !m.history.is_empty() {
            let armed = ARMED.load(std::sync::atomic::Ordering::Relaxed) == ARM_CLEAR;
            top.push(row("Save as a text file", "", Right::Nothing, Item::Export));
            top.push(row(if armed { "Click again to delete all of it" } else { "Clear history" }, "", Right::Nothing, Item::ClearHistory));
        }
        self.group(top);
        if m.history.is_empty() {
            self.title("Nothing dictated yet");
            return;
        }
        self.search(&m.query, "Type to search your dictations");
        let wanted = m.query.to_lowercase();
        let rows: Vec<Row> = m.history.iter().enumerate()
            .filter(|(_, (when, text))| wanted.is_empty() || text.to_lowercase().contains(&wanted) || when.contains(&wanted))
            .map(|(i, (when, text))| {
                let short: String = text.replace('\n', " ").chars().take(160).collect();
                let mut r = row(&short, when, Right::Nothing, Item::Entry(i));
                r.extra = Some(("Delete", Item::Forget(i)));
                r
            })
            .collect();
        if rows.is_empty() {
            self.title("Nothing matches");
            return;
        }
        self.title("Click a line to copy it");
        self.group(rows);
    }

    fn button(&mut self, x: f32, y: f32, label: &str, c: Rgba, item: Item) {
        let s = self.s;
        let a = [x, y, 118.0 * s, 34.0 * s];
        let solid = if c == GREY { [44, 44, 46, 255] } else if c == LINK { BLUE } else { c };
        if c == LINK {
            crate::canvas::face(&mut self.pix, a, 17.0 * s, s, 1.0);
        } else {
            fill(&mut self.pix, a, 17.0 * s, solid);
        }
        if self.hover == Some(item) { fill(&mut self.pix, a, 17.0 * s, [255, 255, 255, 28]); }
        self.text(label, x, y + 7.0 * s, a[2], 14.0, if solid[1] > 180 { CARD } else { WHITE }, true, Some(Align::Center));
        self.hits.push((a, item));
    }

    fn about(&mut self, _: &Model) {
        self.hero("about", 196.0, Page::paint_about);
        self.support();
        let visit = |name: &str, note: &str, address: &'static str| row(name, note, Right::Value("Open".into()), Item::Web(address));
        self.title("Credits");
        self.group(vec![
            visit("TinyASR speech models", "All the speech recognition here is Telegram's work", "https://huggingface.co/TelegramMessenger/TinyASR"),
            visit("tinyasr recognizer", "The engine in Rust, by dkaraush, GPL-3.0", "https://github.com/dkaraush/tinyasr"),
            visit("Telegram for Android", "Icons and type, GPL-2.0 or later", "https://github.com/DrKLO/Telegram"),
            visit("Silero VAD", "Finds where speech starts and ends, MIT", "https://github.com/snakers4/silero-vad"),
        ]);
        self.title("The Evilenor");
        self.links(&[
            ("Website", "https://the-evilenor.vercel.app"),
            ("GitHub", "https://github.com/Evilenor"),
            ("X", "https://x.com/evilenor0"),
            ("Telegram", "https://t.me/TheEvilenor"),
        ]);
        self.group(vec![
            visit("Source code", "Linux port of github.com/Evilenor/Dictagram", "https://github.com/Evilenor/Dictagram"),
            row("Settings and history", "Kept in your user folder", Right::Value("Open".into()), Item::DataFolder),
        ]);
        let (s, x, w, y) = (self.s, self.x, self.w, self.y);
        self.text("An independent project, not made by or affiliated with Telegram.", x, y, w, 11.5, GREY, false, Some(Align::Center));
        self.y += 24.0 * s;
    }

    /// The top of the About page: the app's own mark, its name and what it promises.
    fn paint_about(&mut self, _: &str, a: Area, moment: f32) {
        let (s, [x, y, w, _]) = (self.s, a);
        crate::overlay::slab(&mut self.pix, a, 24.0 * s, [12, 12, 15], true, s);
        crate::glow::draw(&mut self.pix, a, 24.0 * s, s, 1.7 + moment, 0.45, false);
        let logo = crate::mark::draw((64.0 * s).round() as u32);
        let left = (x + w / 2.0 - logo.width() as f32 / 2.0).round() as i32;
        self.pix.draw_pixmap(left, (y + 16.0 * s).round() as i32, logo.as_ref(), &Default::default(), tiny_skia::Transform::identity(), None);
        self.text("Dictagram", x, y + 84.0 * s, w, 22.0, WHITE, true, Some(Align::Center));
        self.text(concat!("Version ", env!("CARGO_PKG_VERSION")), x, y + 116.0 * s, w, 12.0, LINK, true, Some(Align::Center));
        self.text("Made for Telegram users who care about privacy", x, y + 141.0 * s, w, 13.5, WHITE, true, Some(Align::Center));
        self.text("Speak and it types. Your voice never leaves this PC.", x, y + 164.0 * s, w, 12.5, GREY, false, Some(Align::Center));
    }

    /// The way to help the project along.
    fn support(&mut self) {
        let (s, x, w, y) = (self.s, self.x, self.w, self.y);
        self.card([x, y, w, 84.0 * s], 24.0);
        disc(&mut self.pix, x + 38.0 * s, y + 42.0 * s, 20.0 * s, [232, 115, 122, 46]);
        self.p.glyph(&mut self.pix, '\u{EB52}', x + 38.0 * s, y + 42.0 * s, 18.0 * s, RED);
        let room = w - 216.0 * s;
        self.text("Support Dictagram", x + 70.0 * s, y + 20.0 * s, room, 15.0, WHITE, true, None);
        let note = self.fit("Free and open source. A donation keeps it growing.", room, 12.0);
        self.text(&note, x + 70.0 * s, y + 44.0 * s, room, 12.0, GREY, false, None);
        self.button(x + w - 134.0 * s, y + 25.0 * s, "Donate", LINK, Item::Web("https://the-evilenor.vercel.app/support"));
        self.y += 98.0 * s;
    }

    /// A row of round-ended buttons that open in the browser.
    fn links(&mut self, links: &[(&str, &'static str)]) {
        self.heading();
        let (s, x, w, y) = (self.s, self.x, self.w, self.y);
        self.card([x, y, w, 58.0 * s], 23.0);
        let n = links.len() as f32;
        let each = (w - 22.0 * s - (n - 1.0) * 8.0 * s) / n;
        for (i, &(name, address)) in links.iter().enumerate() {
            let a = [x + 11.0 * s + i as f32 * (each + 8.0 * s), y + 11.0 * s, each, 36.0 * s];
            let item = Item::Web(address);
            fill(&mut self.pix, a, 18.0 * s, [255, 255, 255, if self.hover == Some(item) { 52 } else { 22 }]);
            self.text(name, a[0], a[1] + 8.0 * s, each, 13.0, WHITE, true, Some(Align::Center));
            self.hits.push((a, item));
        }
        self.y += 72.0 * s;
    }

    /// The pages as icons in one floating dock; a name shows only while the pointer is on its icon.
    fn sidebar(&mut self, tab: Tab, pill: f32, open: [f32; 5]) {
        use crate::overlay::slab;
        let s = self.s;
        thread_local!(static LOGO: std::cell::RefCell<Option<Pixmap>> = const { std::cell::RefCell::new(None) });
        let side = (48.0 * s).round() as u32;
        let (x, y) = ((16.0 * s).round() as i32, (7.0 * s).round() as i32);
        LOGO.with_borrow_mut(|logo| {
            if logo.as_ref().is_none_or(|l| l.width() != side) { *logo = Some(crate::mark::draw(side)); }
            if let Some(l) = logo { self.pix.draw_pixmap(x, y, l.as_ref(), &Default::default(), tiny_skia::Transform::identity(), None); }
        });
        let entries = [(Tab::Dictation, "Dictation", Icon::Mic), (Tab::Files, "Transcribe", Icon::Transcribe), (Tab::Languages, "Languages", Icon::Globe), (Tab::History, "History", Icon::Clock), (Tab::About, "About", Icon::Info)];
        let (cx, top, step) = (40.0 * s, 78.0 * s, 54.0 * s);
        let dock = [cx - 28.0 * s, top, 56.0 * s, 5.0 * step + 8.0 * s];
        slab(&mut self.pix, dock, 28.0 * s, [13, 14, 19], true, s);
        crate::canvas::toplight(&mut self.pix, dock, 28.0 * s, 20);
        let first = top + 4.0 * s + step / 2.0;
        for (i, o) in open.iter().enumerate() {
            let (o, cy) = (o.clamp(0.0, 1.0), first + step * i as f32);
            let a = [cx - 20.0 * s, cy - 20.0 * s, 40.0 * s, 40.0 * s];
            slab(&mut self.pix, a, 20.0 * s, [27, 29, 38], true, s);
            crate::canvas::toplight(&mut self.pix, a, 20.0 * s, 18);
            if o > 0.01 {
                disc(&mut self.pix, cx, cy, 20.0 * s, [255, 255, 255, (28.0 * o) as u8]);
            }
        }
        // the raised blue disc slides from one page to the next, over the circles so no icon is ever left bare
        let (py, r) = (first + pill * step, 21.0 * s);
        for (grow, alpha) in [(6.0, 12u8), (4.0, 18), (2.0, 28)] {
            disc(&mut self.pix, cx, py + 2.0 * s, r + grow * s, [65, 156, 255, alpha]);
        }
        crate::canvas::face(&mut self.pix, [cx - r, py - r, 2.0 * r, 2.0 * r], r, s, 1.0);
        for (i, (t, name, icon)) in entries.into_iter().enumerate() {
            let o = open[i].clamp(0.0, 1.0);
            let cy = first + step * i as f32;
            let on = t == tab || (t == Tab::Languages && tab == Tab::Models);
            self.icon(icon, cx - 14.0 * s, cy - 14.0 * s, if on || o > 0.5 { WHITE } else { [176, 181, 196, 255] });
            self.hits.push(([dock[0], cy - step / 2.0, dock[2], step], Item::Tab(t)));
            if o > 0.35 {
                let wide = (name.len() as f32 * 7.8 + 26.0) * s;
                let tip = [dock[0] + dock[2] + (2.0 + 8.0 * o) * s, cy - 15.0 * s, wide, 30.0 * s];
                slab(&mut self.pix, tip, 15.0 * s, [30, 32, 42], true, s);
                self.text(name, tip[0], tip[1] + 5.0 * s, tip[2], 12.5, WHITE, true, Some(Align::Center));
            }
        }
    }

    /// How the subtitles are cut: three choices, and what the chosen one is for.
    fn styles(&mut self, style: Style) {
        let (s, x, w, y) = (self.s, self.x, self.w, self.y);
        self.card([x, y, w, 100.0 * s], 16.0);
        self.text("Subtitle style", x + 16.0 * s, y + 12.0 * s, w - 32.0 * s, 14.5, WHITE, true, None);
        let note = match style {
            Style::Standard => "One line at a time, for films and YouTube",
            Style::Short => "One short line, for Reels and Shorts",
            Style::Words => "One word at a time, for captions that follow the voice",
        };
        self.text(note, x + 16.0 * s, y + 35.0 * s, w - 32.0 * s, 12.0, GREY, false, None);
        let each = (w - 32.0 * s - 16.0 * s) / 3.0;
        for (i, choice) in STYLES.into_iter().enumerate() {
            let a = [x + 16.0 * s + i as f32 * (each + 8.0 * s), y + 58.0 * s, each, 32.0 * s];
            if choice == style {
                crate::canvas::face(&mut self.pix, a, 16.0 * s, s, 1.0);
            } else {
                fill(&mut self.pix, a, 16.0 * s, [44, 44, 46, 255]);
            }
            if self.hover == Some(Item::Subs(choice)) {
                fill(&mut self.pix, a, 16.0 * s, [255, 255, 255, 28]);
            }
            let name = match choice { Style::Standard => "Standard", Style::Short => "Short", Style::Words => "Word by word" };
            self.text(name, a[0], a[1] + 6.0 * s, a[2], 13.0, WHITE, choice == style, Some(Align::Center));
            self.hits.push((a, Item::Subs(choice)));
        }
        self.y += 110.0 * s;
    }

    /// Switches in rows that wrap; the ones that are on are blue.
    fn chips(&mut self, title: &str, note: &str, items: &[(&str, bool, Item)]) {
        self.heading();
        let (s, x, w, y) = (self.s, self.x, self.w, self.y);
        let icon = match title { "Talk key" => Some(Icon::Mic), "Panel size" => Some(Icon::Size), "Free memory when unused" => Some(Icon::Chip), _ => None };
        let lead = if icon.is_some() { 60.0 } else { 16.0 } * s;
        let room = w - lead - 16.0 * s;
        let note = self.fit(note, room, 12.0);
        let (mut cx, mut cy) = (0.0, 0.0);
        let places: Vec<[f32; 3]> = items.iter().map(|i| {
            let cw = (i.0.chars().count() as f32 * 7.5 + 30.0) * s;
            if cx > 0.0 && cx + cw > room {
                (cx, cy) = (0.0, cy + 38.0 * s);
            }
            cx += cw + 8.0 * s;
            [cx - cw - 8.0 * s, cy, cw]
        }).collect();
        let h = cy + 102.0 * s;
        self.card([x, y, w, h], 16.0);
        if let Some(i) = icon {
            self.tile(i, x + 16.0 * s, y + 16.0 * s);
        }
        self.text(title, x + lead, y + 12.0 * s, room, 14.5, WHITE, true, None);
        self.text(&note, x + lead, y + 35.0 * s, room, 12.0, GREY, false, None);
        for (&(label, on, item), [left, top, cw]) in items.iter().zip(places) {
            let a = [x + lead + left, y + 58.0 * s + top, cw, 30.0 * s];
            if on {
                crate::canvas::face(&mut self.pix, a, 15.0 * s, s, 1.0);
            } else {
                fill(&mut self.pix, a, 15.0 * s, [44, 44, 46, 255]);
            }
            if self.hover == Some(item) {
                fill(&mut self.pix, a, 15.0 * s, [255, 255, 255, 28]);
            }
            self.text(label, a[0], a[1] + 5.0 * s, cw, 13.0, WHITE, on, Some(Align::Center));
            self.hits.push((a, item));
        }
        self.y += h + 10.0 * s;
    }

    fn waiting(&mut self, queue: &[String]) {
        let (s, x, w, y) = (self.s, self.x, self.w, self.y);
        let shown = queue.len().min(4);
        let h = (40.0 + 24.0 * shown as f32) * s;
        self.card([x, y, w, h], 16.0);
        let title = if queue.len() > shown { format!("Up next: {} files", queue.len()) } else { "Up next".into() };
        self.text(&title, x + 16.0 * s, y + 10.0 * s, w - 32.0 * s, 13.0, LINK, true, None);
        for (i, name) in queue.iter().take(shown).enumerate() {
            let at = y + (32.0 + 24.0 * i as f32) * s;
            let name = self.fit(&format!("\u{200e}{name}"), w - 64.0 * s, 12.5);
            self.text(&name, x + 16.0 * s, at, w - 64.0 * s, 12.5, WHITE, false, None);
            let a = [x + w - 40.0 * s, at - 2.0 * s, 22.0 * s, 22.0 * s];
            let hot = self.hover == Some(Item::Unqueue(i));
            if hot {
                disc(&mut self.pix, a[0] + 11.0 * s, a[1] + 11.0 * s, 11.0 * s, [229, 78, 70, 200]);
            }
            self.p.glyph(&mut self.pix, '\u{E8BB}', a[0] + 11.0 * s, a[1] + 11.0 * s, 8.0 * s, if hot { WHITE } else { GREY });
            self.hits.push((a, Item::Unqueue(i)));
        }
        self.y += h + 10.0 * s;
    }

    /// The files that wait for Start: each can be taken off, and one button sends them all.
    fn ready(&mut self, files: &[String], busy: bool) {
        let (s, x, w, y) = (self.s, self.x, self.w, self.y);
        let row = 34.0 * s;
        let h = 64.0 * s + row * files.len() as f32 + 8.0 * s;
        let bottom = self.pix.height() as f32;
        // a very long list is only as tall as the window where it is painted
        let (top, end) = (y.max(-40.0 * s), (y + h).min(bottom + 40.0 * s));
        if end > top {
            self.card([x, top, w, end - top], 16.0);
        }
        let title = if files.len() == 1 { "1 file ready".to_string() } else { format!("{} files ready", files.len()) };
        self.text(&title, x + 18.0 * s, y + 13.0 * s, 200.0 * s, 15.0, WHITE, true, None);
        self.text("Not started yet", x + 18.0 * s, y + 35.0 * s, 200.0 * s, 12.0, GREY, false, None);
        let bw = if busy { 128.0 } else { 104.0 } * s;
        let go = [x + w - 16.0 * s - bw, y + 14.0 * s, bw, 36.0 * s];
        for (grow, alpha) in [(5.0, 12u8), (3.0, 18), (1.5, 26)] {
            let g = grow * s;
            fill(&mut self.pix, [go[0] - g, go[1] - g + 2.0 * s, go[2] + 2.0 * g, go[3] + 2.0 * g], 18.0 * s + g, [65, 156, 255, alpha]);
        }
        crate::canvas::face(&mut self.pix, go, 18.0 * s, s, 1.0);
        if self.hover == Some(Item::Start) {
            fill(&mut self.pix, go, 18.0 * s, [255, 255, 255, 34]);
        }
        self.text(if busy { "Add to queue" } else { "Start" }, go[0], go[1] + 7.0 * s, go[2], 14.0, WHITE, true, Some(Align::Center));
        self.hits.push((go, Item::Start));
        let clear = [go[0] - 80.0 * s, go[1], 72.0 * s, 36.0 * s];
        let hot = self.hover == Some(Item::ClearStaged);
        if hot {
            fill(&mut self.pix, clear, 18.0 * s, [255, 255, 255, 26]);
        }
        self.text("Clear", clear[0], clear[1] + 8.0 * s, clear[2], 13.0, if hot { WHITE } else { GREY }, true, Some(Align::Center));
        self.hits.push((clear, Item::ClearStaged));
        for (i, name) in files.iter().enumerate() {
            let at = y + 64.0 * s + row * i as f32;
            if at + row < 0.0 || at > bottom {
                continue;
            }
            fill(&mut self.pix, [x + 18.0 * s, at, w - 36.0 * s, s], 0.0, EDGE);
            let name = self.fit(&format!("\u{200e}{name}"), w - 76.0 * s, 13.0);
            self.text(&name, x + 18.0 * s, at + 8.0 * s, w - 76.0 * s, 13.0, WHITE, false, None);
            let a = [x + w - 42.0 * s, at + 5.0 * s, 24.0 * s, 24.0 * s];
            let hot = self.hover == Some(Item::Unstage(i));
            if hot {
                disc(&mut self.pix, a[0] + 12.0 * s, a[1] + 12.0 * s, 12.0 * s, [229, 78, 70, 200]);
            }
            self.p.glyph(&mut self.pix, '\u{E8BB}', a[0] + 12.0 * s, a[1] + 12.0 * s, 8.0 * s, if hot { WHITE } else { GREY });
            self.hits.push((a, Item::Unstage(i)));
        }
        self.y += h + 12.0 * s;
    }

    /// The subtitles with their times. Only the rows in view are laid out, so a film stays smooth.
    fn preview(&mut self, cues: &[(f32, String)]) {
        self.heading();
        let (s, x, w, y) = (self.s, self.x, self.w, self.y);
        let (row, bottom) = (30.0 * s, self.pix.height() as f32);
        let h = cues.len() as f32 * row + 16.0 * s;
        let (top, end) = (y.max(-40.0 * s), (y + h).min(bottom + 40.0 * s));
        if end > top {
            fill(&mut self.pix, [x, top, w, end - top], 16.0 * s, [12, 12, 15, 255]);
        }
        for (i, (start, line)) in cues.iter().enumerate() {
            let at = y + 8.0 * s + i as f32 * row;
            if at + row < 0.0 || at > bottom {
                continue;
            }
            let t = *start as u32;
            let time = if t >= 3600 { format!("{}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60) } else { format!("{}:{:02}", t / 60, t % 60) };
            self.text(&time, x + 16.0 * s, at + 6.0 * s, 70.0 * s, 12.0, LINK, false, None);
            let line = self.fit(line, w - 110.0 * s, 13.0);
            self.text(&line, x + 90.0 * s, at + 5.0 * s, w - 106.0 * s, 13.0, WHITE, false, None);
        }
        self.y += h + 8.0 * s;
    }

    fn files(&mut self, job: &Option<Job>, style: Style, staged: &[String], queue: &[String], langs: &[(&'static str, bool)], formats: &str, out_dir: &str, folder: &str) {
        let (s, x, w) = (self.s, self.x, self.w);
        let y = self.y;
        self.card([x, y, w, 96.0 * s], 18.0);
        let over = self.hover == Some(Item::File);
        if over {
            fill(&mut self.pix, [x + 8.0 * s, y + 8.0 * s, w - 16.0 * s, 80.0 * s], 13.0 * s, [255, 255, 255, 22]);
        }
        outline(&mut self.pix, [x + 8.0 * s, y + 8.0 * s, w - 16.0 * s, 80.0 * s], 13.0 * s, [255, 255, 255, if over { 200 } else { 80 }], 1.3 * s);
        self.text(if staged.is_empty() { "Drop videos or audio here, or click to choose" } else { "Drop or click to add more files" }, x, y + 25.0 * s, w, 15.0, WHITE, true, Some(Align::Center));
        self.text("Add files from any folder, then press Start", x, y + 52.0 * s, w, 12.0, GREY, false, Some(Align::Center));
        self.hits.push(([x, y, w, 96.0 * s], Item::File));
        self.y += 108.0 * s;
        if !staged.is_empty() {
            self.ready(staged, !queue.is_empty() || job.as_ref().is_some_and(|j| matches!(j.state, JobState::Running | JobState::Waiting)));
        }
        if let Some(j) = job {
            self.job_card(j);
        }
        if !queue.is_empty() {
            self.waiting(queue);
        }
        if !staged.is_empty() || job.is_some() || !queue.is_empty() {
            self.title(if staged.is_empty() { "Options for the next files" } else { "Options, used when you press Start" });
        }
        let name = dictagram::asr::language_name;
        let picked: Vec<&str> = langs.iter().filter(|l| l.1).map(|l| l.0).collect();
        let (value, note) = match picked.as_slice() {
            [] => ("Auto-Detect".to_string(), "Every active language, switching as the speaker does".to_string()),
            [one] => {
                let model = dictagram::asr::pack_for(std::path::Path::new(folder), one).and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()));
                (name(one).to_string(), format!("Only this is written  \u{b7}  model {}", model.unwrap_or_default()))
            }
            [a, b] => (format!("{} + {}", name(a), name(b)), "Switches between these two only".to_string()),
            more => (format!("{} languages", more.len()), "Switches between the chosen ones only".to_string()),
        };
        self.group(vec![row("Spoken language", &note, Right::Value(value), Item::FileLangs)]);
        let kinds = [("SRT", "srt"), ("VTT", "vtt"), ("Text", "txt"), ("Lyrics LRC", "lrc"), ("JSON", "json")].map(|(n, k)| (n, formats.split(',').any(|x| x == k), Item::Format(k)));
        self.chips("Save as", "One or several", &kinds);
        let folder = std::path::Path::new(out_dir).file_name().map_or_else(|| out_dir.to_string(), |n| n.to_string_lossy().into_owned());
        let folder: String = folder.chars().take(24).collect();
        let chosen = if out_dir.is_empty() { "Choose a folder\u{2026}".to_string() } else { format!("In {folder}") };
        let place = if out_dir.is_empty() { "Next to each video or audio file" } else { out_dir };
        self.chips("Save to", place, &[("Next to the file", out_dir.is_empty(), Item::OutHere), (chosen.as_str(), !out_dir.is_empty(), Item::OutPick)]);
        self.styles(style);
        if let Some(j) = job.as_ref().filter(|j| j.state == JobState::Done) {
            self.title("Subtitles");
            self.preview(&j.cues);
        }
    }

    /// The file being worked on: how far it is, what can be done, and the newest words.
    fn job_card(&mut self, j: &Job) {
        let (s, x, w, y) = (self.s, self.x, self.w, self.y);
        let active = matches!(j.state, JobState::Running | JobState::Waiting);
        let (status, c) = match j.state {
            JobState::Running if j.progress == 0.0 && j.text.is_empty() => ("Reading the sound\u{2026}".into(), LINK),
            JobState::Running => (format!("Transcribing  {}%", (j.progress * 100.0) as u32), LINK),
            JobState::Waiting => ("Paused while you dictate".into(), PURPLE),
            JobState::Done => {
                let place = match j.folder.file_name() {
                    Some(name) if j.path.parent() != Some(j.folder.as_path()) => format!("in {}", name.to_string_lossy()),
                    _ => "next to the file".to_string(),
                };
                (format!("Done. Saved {} {place}", j.saved), GREEN)
            }
            JobState::Stopped => ("Stopped. Nothing was saved".into(), GREY),
            JobState::Failed => (j.error.clone(), RED),
        };
        self.card([x, y, w, 118.0 * s], 16.0);
        let name = j.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let name = self.fit(&format!("\u{200e}{name}"), w - 32.0 * s, 14.5);
        self.text(&name, x + 16.0 * s, y + 12.0 * s, w - 32.0 * s, 14.5, WHITE, true, None);
        let status = self.fit(&status, w - 32.0 * s, 12.5);
        self.text(&status, x + 16.0 * s, y + 36.0 * s, w - 32.0 * s, 12.5, c, false, None);
        fill(&mut self.pix, [x + 16.0 * s, y + 60.0 * s, w - 32.0 * s, 4.0 * s], 2.0 * s, EDGE);
        fill(&mut self.pix, [x + 16.0 * s, y + 60.0 * s, ((w - 32.0 * s) * j.progress).max(4.0 * s), 4.0 * s], 2.0 * s, c);
        if active {
            self.button(x + 16.0 * s, y + 74.0 * s, "Stop", RED, Item::Stop);
        } else {
            self.button(x + 16.0 * s, y + 74.0 * s, "Close", GREY, Item::Close);
            if j.state == JobState::Done {
                self.button(x + 142.0 * s, y + 74.0 * s, "Copy text", LINK, Item::Copy);
                self.button(x + 268.0 * s, y + 74.0 * s, "Open folder", LINK, Item::Folder);
            }
        }
        self.y += 128.0 * s;
        if j.state == JobState::Done || j.text.is_empty() {
            return;
        }
        // while running only the newest part is laid out, so long files stay smooth
        let skip = if active { j.text.chars().count().saturating_sub(500) } else { 0 };
        let shown: String = j.text.chars().skip(skip).collect();
        let mut block = self.p.rich(&[(shown, WHITE)], 14.0 * s, w - 32.0 * s, false, None);
        let (y, h) = (self.y, block.height + 24.0 * s);
        self.card([x, y, w, h], 16.0);
        let bottom = self.pix.height() as f32;
        self.p.put(&mut self.pix, &mut block, x + 16.0 * s, y + 12.0 * s, 0.0, bottom);
        self.y += h + 8.0 * s;
    }
}

struct Motion { last: std::time::Instant, tab: Tab, pill: f32, scroll: f32, hover: Option<Item>, glow: f32, moving: bool, open: [f32; 5], speed: [f32; 5] }
static MOTION: std::sync::Mutex<Option<Motion>> = std::sync::Mutex::new(None);

/// Whether something on the page is still easing into place.
pub fn moving() -> bool {
    MOTION.lock().unwrap().as_ref().is_some_and(|m| m.moving)
}

/// One frame of the sliding selection, the smooth scroll and the hover fade.
fn step(m: &Model, scroll: f32) -> (f32, f32, f32, [f32; 5]) {
    let index = match m.tab { Tab::Dictation => 0.0, Tab::Files => 1.0, Tab::Languages | Tab::Models => 2.0, Tab::History => 3.0, Tab::About => 4.0 };
    let wanted = [Tab::Dictation, Tab::Files, Tab::Languages, Tab::History, Tab::About].map(|t| if m.hover == Some(Item::Tab(t)) { 1.0f32 } else { 0.0 });
    let now = std::time::Instant::now();
    let mut lock = MOTION.lock().unwrap();
    let o = lock.get_or_insert(Motion { last: now, tab: m.tab, pill: index, scroll, hover: m.hover, glow: 1.0, moving: false, open: wanted, speed: [0.0; 5] });
    let dt = (now - o.last).as_secs_f32().min(0.03);
    let k = 1.0 - (-18.0 * dt).exp();
    o.last = now;
    if o.tab != m.tab {
        (o.tab, o.scroll) = (m.tab, scroll);
    }
    if o.hover != m.hover { (o.hover, o.glow) = (m.hover, 0.0); }
    o.pill += (index - o.pill) * k;
    o.scroll += (scroll - o.scroll) * k;
    o.glow += (1.0 - o.glow) * k;
    // cards are still rising for the first moment on every tab; only Dictation's header keeps moving longer
    o.moving = (index - o.pill).abs() > 0.005 || (scroll - o.scroll).abs() > 0.5 || o.glow < 0.98 || m.entered < 1.6 || (matches!(m.tab, Tab::Dictation | Tab::About) && m.entered < 2.4);
    if !o.moving { (o.pill, o.scroll, o.glow) = (index, scroll, 1.0); }
    // a spring with a little overshoot
    for i in 0..5 {
        o.speed[i] = (o.speed[i] + (wanted[i] - o.open[i]) * 380.0 * dt) * (-24.0 * dt).exp();
        o.open[i] += o.speed[i] * dt;
        if (wanted[i] - o.open[i]).abs() < 0.004 && o.speed[i].abs() < 0.05 {
            (o.open[i], o.speed[i]) = (wanted[i], 0.0);
        } else {
            o.moving = true;
        }
    }
    (o.pill, o.scroll, o.glow, o.open)
}

/// The dim sheet under the window, painted once for each size and slipped under the pieces.
fn underlay(pix: &mut Pixmap, s: f32) {
    thread_local!(static SHEET: std::cell::RefCell<Option<((u32, u32, u32), Pixmap)>> = Default::default());
    SHEET.with_borrow_mut(|kept| {
        let (wide, high) = (pix.width(), pix.height());
        let key = (wide, high, s.to_bits());
        if kept.as_ref().is_none_or(|k| k.0 != key) {
            let mut sheet = Pixmap::new(wide, high).expect("page size");
            fill(&mut sheet, [0.0, 0.0, wide as f32, high as f32], 28.0 * s, [70, 72, 86, 238]);
            fill(&mut sheet, [s, s, wide as f32 - 2.0 * s, high as f32 - 2.0 * s], 27.0 * s, [22, 23, 30, 238]);
            *kept = Some((key, sheet));
        }
        let sheet = &kept.as_ref().expect("just made").1;
        for (top, under) in pix.data_mut().chunks_exact_mut(4).zip(sheet.data().chunks_exact(4)) {
            match top[3] {
                255 => {}
                0 => top.copy_from_slice(under),
                a => {
                    let keep = 255 - a as u32;
                    for (t, &u) in top.iter_mut().zip(under) {
                        let v = u as u32 * keep + 128;
                        *t = t.saturating_add(((v + (v >> 8)) >> 8) as u8);
                    }
                }
            }
        }
    });
}

/// Draws the window; returns it with the clickable places and the full height of the page.
pub fn draw(p: &mut Painter, m: &Model, w: u32, h: u32, s: f32, scroll: f32, glass: bool) -> (Pixmap, Vec<(Area, Item)>, f32) {
    let pix = Pixmap::new(w.max(1), h.max(1)).expect("page size");
    // on acrylic the page is a tint, so the desktop shows through, blurred
    let _ = glass;
    let s = s * 0.9;
    let (pill, scroll, glow, open) = step(m, scroll);
    let column = (w as f32 - 100.0 * s).min(620.0 * s);
    let slide = 0.0;
    let x = 86.0 * s + (w as f32 - 100.0 * s - column) / 2.0;
    let mut g = Page { p, pix, hits: Vec::new(), s, x, y: 78.0 * s + slide - scroll, w: column, glow, hover: m.hover, flip: m.flip, pending: None, terse: false, entered: m.entered, card_no: 0 };
    if let Some(o) = &m.onboard {
        return onboard::draw(g, m, o, scroll);
    }
    if !m.status.is_empty() {
        g.group(vec![Row { label: m.status.clone(), note: String::new(), right: Right::Nothing, item: None, extra: None, badge: None }]);
    }
    match m.tab {
        Tab::Dictation => {
            g.hero(&match crate::sys::talk_label(&m.talk) {
                Some(key) => format!("Hold {key} and speak"),
                None => format!("Press {} and speak", m.shortcut),
            }, 108.0, Page::paint_hero);
            let keys = [("Right Ctrl", "rctrl"), ("Right Alt", "ralt"), ("Off", "off")]
                .map(|(name, key)| (name, m.talk == key, Item::TalkKey(key)));
            let about = match m.talk.as_str() {
                "ralt" => "Tap twice for hands-free. On most keyboards this is AltGr: not for typing @ or #",
                "off" => "Only the keyboard shortcut below starts dictation",
                _ => "Hold to talk; tap twice to keep listening hands-free",
            };
            g.chips("Talk key", about, &keys);
            g.title("Speaking");
            g.group(vec![
                row("Keyboard shortcut", "Press once to start, again to finish", Right::Value(m.shortcut.clone()), Item::Shortcut),
                row("Spoken language", &m.language_note, Right::Value(m.language.clone()), Item::Language),
                row("Mixed speech", "Fill gaps with your other language", Right::Switch(m.mixed), Item::Mixed),
            ]);
            g.title("Text");
            g.group(vec![
                row("Divide into paragraphs", "Long text is easier to read", Right::Switch(m.paragraphs), Item::Paragraphs),
                row("Drop the last full stop", "For chat messages and search boxes", Right::Switch(m.no_period), Item::NoPeriod),
                row("Numbers as 0-9", "Instead of Persian or Arabic digits", Right::Switch(m.latin_digits), Item::Digits),
                row("My words", "Names to favour, and \u{201c}heard = written\u{201d} fixes", Right::Nothing, Item::Words),
            ]);
            g.title("Microphone");
            g.group(vec![
                row("Microphone", "", Right::Value(m.mic.clone()), Item::Mic),
                row("Stop after silence", "Ends hands-free dictation by itself", Right::Value(m.silence.clone()), Item::Silence),
                row("Sounds", "A soft tick when listening starts and ends", Right::Switch(m.sounds), Item::Sounds),
            ]);
            g.title("After you speak");
            g.group(vec![
                row("Paste into the active app", "Otherwise it is only copied", Right::Switch(m.paste), Item::Paste),
                row("Press Enter after pasting", "Sends chat messages by itself", Right::Switch(m.enter), Item::Enter),
                row("Show the Ctrl + V note", "When the words may not have landed", Right::Switch(m.paste_note), Item::PasteNote),
            ]);
            g.title("Panel and memory");
            let sizes = [("Small", "small"), ("Normal", "normal"), ("Large", "large")].map(|(name, size)| (name, m.panel == size, Item::PanelSize(size)));
            g.chips("Panel size", "How big the dictation panel appears", &sizes);
            let keep = [("After 30 seconds", 30), ("After 5 minutes", 300), ("Never", 0)].map(|(name, t)| (name, m.keep_ready == t, Item::KeepReady(t)));
            g.chips("Free memory when unused", "Models kept in memory start the next dictation a little sooner", &keep);
            g.title("General");
            let armed = ARMED.load(std::sync::atomic::Ordering::Relaxed) == ARM_RESET;
            g.group(vec![
                row("Start at login", "", Right::Switch(m.autostart), Item::Autostart),
                row(if armed { "Click again to reset everything" } else { "Reset all settings" }, "", Right::Nothing, Item::Reset),
            ]);
        }
        Tab::Files => g.files(&m.job, m.subtitles, &m.staged, &m.queue, &m.file_langs, &m.formats, &m.out_dir, &m.folder),
        Tab::Languages | Tab::Models => {
            g.languages(m);
            if m.query.is_empty() {
                g.storage(m);
            }
        }
        Tab::History => g.history(m),
        Tab::About => g.about(m),
    }
    if g.pending.is_some() {
        g.group(Vec::new());
    }
    let full = g.y + scroll - slide + 40.0 * s;
    let _height = h as f32;
    // pieces melt away at the window's edges instead of being cut
    let (wide, high) = (g.pix.width() as usize, g.pix.height() as usize);
    for (row, pixels) in g.pix.data_mut().chunks_mut(wide * 4).enumerate() {
        let edge = ((row as f32 - 54.0 * s) / (22.0 * s)).min((high - 1 - row) as f32 / (36.0 * s)).max(0.0);
        if edge < 1.0 {
            let k = (edge * 256.0) as u32;
            pixels.iter_mut().for_each(|v| *v = ((*v as u32 * k) >> 8) as u8);
        }
    }
    g.hits.retain(|(a, _)| a[1] + a[3] / 2.0 > 62.0 * s);
    let column_right = g.x + g.w;
    g.sidebar(m.tab, pill, open);
    let name = match m.tab { Tab::Dictation => "Dictation", Tab::Files => "Transcribe", Tab::History => "History", Tab::About => "About", _ => "Languages" };
    let a = [g.x, 16.0 * s, (name.len() as f32 * 8.4 + 34.0) * s, 30.0 * s];
    crate::overlay::slab(&mut g.pix, a, 15.0 * s, [12, 12, 15], true, s);
    g.text(name, a[0], a[1] + 5.0 * s, a[2], 14.0, WHITE, true, Some(Align::Center));
    // the window buttons float together, on the popup's own surface
    let left = column_right - 106.0 * s;
    for n in 0..3u8 {
        let a = [left + 38.0 * n as f32 * s, 16.0 * s, 30.0 * s, 30.0 * s];
        let (cx, cy) = (a[0] + 15.0 * s, a[1] + 15.0 * s);
        crate::overlay::slab(&mut g.pix, a, 15.0 * s, [12, 12, 15], true, s);
        if m.hover == Some(Item::Win(n)) {
            disc(&mut g.pix, cx, cy, 14.0 * s, if n == 2 { [229, 78, 70, 255] } else { [255, 255, 255, 28] });
        }
        g.p.glyph(&mut g.pix, ['\u{E921}', '\u{E922}', '\u{E8BB}'][n as usize], cx, cy, 10.0 * s, WHITE);
        g.hits.push((a, Item::Win(n)));
    }
    // a backdrop under the pieces, so clicks never fall through to the apps behind
    underlay(&mut g.pix, s);
    onboard::leave(&mut g.pix);
    (g.pix, g.hits, full)
}
