#![allow(non_snake_case)]
//! Dictagram: hold the key, speak, and the text lands where you were typing.
mod audio;
mod away;
mod canvas;
mod download;
mod downloads;
mod folders;
mod glow;
mod history;
mod icons;
mod jobs;
mod keys;
mod mark;
mod overlay;
mod page;
mod popup;
mod render;
mod settings;
mod sys;
mod tray;
mod worker;
mod x;

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
static TAIL: std::sync::Mutex<()> = std::sync::Mutex::new(());
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use x11rb::connection::Connection;
use x11rb::protocol::Event;

use dictagram::asr::language_name;

use crate::canvas::{Area, Backdrop, Painter, inside};
use crate::overlay::Hit;
use crate::settings::{Item, Tab};
use crate::sys::Config;
use crate::worker::{Cmd, Shared};

/// Everything that happens to the app comes through one queue.
pub(crate) enum Ev {
    X(Event),
    /// The engine, a download or a file job has something new.
    News,
    /// An entry chosen in the tray menu (the same numbers as in the floating menu).
    Choose(u32),
    ShowPage,
    Toggle,
    /// The screen locks or the PC goes to sleep.
    Away,
    Quit,
    Picked(Pick, Vec<PathBuf>),
}

/// What a file dialog was opened for.
#[derive(Clone, Copy)]
pub(crate) enum Pick {
    Open,
    Import,
    Folder,
    Out,
    History,
}

static EVENTS: OnceLock<Sender<Ev>> = OnceLock::new();

pub(crate) fn post(event: Ev) {
    if let Some(tx) = EVENTS.get() {
        let _ = tx.send(event);
    }
}

/// Only one "there is news" message is ever waiting.
static NEWS: AtomicBool = AtomicBool::new(false);
/// A download, a file or a folder move changed what the settings window shows.
pub(crate) static PAGE_NEWS: AtomicBool = AtomicBool::new(false);
/// The settings window wants a repaint.
pub(crate) static PAGE_DUE: AtomicBool = AtomicBool::new(false);

pub(crate) fn news() {
    if !NEWS.swap(true, Ordering::SeqCst) {
        post(Ev::News);
    }
}

/// Closing a microphone can take a while on some devices, so the window never waits for it.
fn release(mic: Option<audio::Mic>) {
    if let Some(m) = mic {
        m.paused.store(true, Ordering::Relaxed); // nothing more of it is sent
        std::thread::spawn(move || drop(m));
    }
}

/// What repeats until stopped: (next time, every).
#[derive(Default)]
pub(crate) struct Timers(RefCell<HashMap<usize, (Instant, Duration)>>);

impl Timers {
    pub(crate) fn set(&self, id: usize, ms: u64) {
        let every = Duration::from_millis(ms);
        self.0.borrow_mut().insert(id, (Instant::now() + every, every));
    }
    pub(crate) fn kill(&self, id: usize) {
        self.0.borrow_mut().remove(&id);
    }
    fn next(&self) -> Option<Instant> {
        self.0.borrow().values().map(|t| t.0).min()
    }
    fn due(&self) -> Vec<usize> {
        let now = Instant::now();
        let mut out = Vec::new();
        for (id, t) in self.0.borrow_mut().iter_mut() {
            if t.0 <= now {
                t.0 = now + t.1;
                out.push(*id);
            }
        }
        out
    }
}

/// A target that is no window: the words are only copied.
const NOWHERE: u32 = u32::MAX;

/// Which list the floating menu shows.
#[derive(Clone, Copy)]
enum Menu { Tray, Language, Mic, Silence, Files }

/// Choices for "stop after silence", in seconds; 0 never stops.
const SILENCE: [u32; 5] = [0, 3, 5, 10, 20];

fn silence_name(seconds: u32) -> String {
    if seconds == 0 { "Off".into() } else { format!("After {seconds} seconds") }
}

struct App {
    main: u32,
    page: u32,
    popup: u32,
    /// The settings window is on screen, and how large it is.
    page_shown: bool,
    page_size: (i32, i32),
    timers: Timers,
    talk: keys::TalkKey,
    /// The shortcut that is grabbed now.
    grabbed: Option<(u16, u32)>,
    tray: Option<tray::Handle>,
    /// The note on screen, to draw again if something covered it.
    note: Option<(tiny_skia::Pixmap, i32, i32)>,
    quit: bool,
    painter: Painter,
    cfg: Config,
    shared: Arc<Mutex<Shared>>,
    tx: Sender<Cmd>,
    files: Sender<jobs::Request>,
    /// Files picked or dropped that wait for Start.
    staged: Vec<PathBuf>,
    status: String,

    // the panel
    mic: Option<audio::Mic>,
    visible: bool,
    finishing: bool,
    /// Counts dictations: a new one may start while the last is still being written.
    utterance: u64,
    /// Where each dictation that is being written has to go.
    pending: HashMap<u64, u32>,
    target: u32,
    since: Instant,
    spoken: Duration,
    message: String,
    centre: i32,
    bottom: i32,
    /// Scale of the monitor the panel is on.
    ps: f32,
    hits: Vec<(Area, Hit)>,
    born: Instant,
    /// The picture behind the panel.
    back: Option<Backdrop>,
    /// The language recognised last (automatic mode).
    heard: String,
    /// The language in the pill: (the one before, the one now).
    pill: (String, String),
    swapped: Instant,
    copied: Option<Instant>,

    // the talk key
    /// Right Ctrl held since (hold to talk).
    down: Option<Instant>,
    /// One short tap happened, waiting for the second.
    tap: bool,
    /// Hands-free: stays open until the next press.
    latched: bool,
    /// The mouse was used with the talk key down.
    spoiled: bool,

    // the menu
    menu: Vec<popup::Entry>,
    menu_kind: Menu,
    menu_hits: Vec<(Area, usize)>,
    menu_back: Option<Backdrop>,
    menu_at: (i32, i32),
    menu_born: Instant,
    menu_closed: Option<Instant>,
    menu_open: bool,
    menu_s: f32,
    /// The settings row that opened it.
    menu_from: Option<Item>,
    hover: usize,

    // the settings window
    s: f32,
    glass: bool,
    tab: Tab,
    scroll: f32,
    full: f32,
    /// The Languages page's last reading of the disk.
    listed: std::cell::RefCell<Option<(Instant, page::Listing)>>,
    capturing: bool,
    page_hits: Vec<(Area, Item)>,
    page_hover: Option<Item>,
    /// A switch on its way to the other side.
    flip: Option<(Item, Instant)>,
    entered: Instant,
    onboard: Option<settings::onboard::Onboard>,
    query: String,
    board: downloads::Board,
    history: Vec<history::Entry>,
    /// When something was last heard, and how long the text was then (for stop after silence).
    heard_at: (Instant, usize),
}

fn paused(mic: &Option<audio::Mic>) -> bool {
    mic.as_ref().is_some_and(|m| m.paused.load(Ordering::Relaxed))
}

/// The short name of the model that writes a language, such as "en-fa".
fn model_name(code: &str) -> String {
    let pack = dictagram::asr::pack_for(&dictagram::models_dir(), code);
    pack.and_then(|p| p.file_stem().map(|n| n.to_string_lossy().into_owned())).unwrap_or_default()
}

/// Under a language that has several models: each one, to choose right there.
fn model_entries(list: &mut Vec<popup::Entry>, i: usize, code: &str, parked: bool) {
    let dir = dictagram::models_dir();
    let own: Vec<(usize, &str)> = download::PACKS.iter().enumerate()
        .filter(|(_, p)| dir.join(p.0).exists() && p.0.trim_end_matches(".tzf").split('-').any(|c| c == code))
        .map(|(n, p)| (n, p.0))
        .collect();
    if own.len() < 2 {
        return;
    }
    let used = model_name(code);
    for (n, file) in own {
        let stem = file.trim_end_matches(".tzf");
        let names: Vec<&str> = stem.split('-').map(language_name).collect();
        let label = if names.len() == 1 { format!("{} only", names[0]) } else { names.join(" + ") };
        let mut e = popup::entry(1000 + i as u32 * 100 + n as u32, &label, stem == used);
        (e.indent, e.dim, e.tag) = (true, parked, stem.into());
        list.push(e);
    }
}

impl App {
    fn forced(&self) -> Option<String> {
        (!self.cfg.lang.is_empty()).then(|| self.cfg.lang.clone())
    }

    fn register(&mut self) {
        worker::KEEP_READY.store(self.cfg.keep_ready, Ordering::SeqCst);
        self.talk.code = sys::talk_code(&self.cfg.talk_key);
        self.unregister();
        if let Some((mods, sym)) = keys::parse(&self.cfg.shortcut) {
            self.grabbed = Some((mods, sym));
            if !keys::grab(mods, sym) {
                self.status = format!("{} is used by another app. Pick another shortcut.", self.cfg.shortcut_name());
            }
        }
    }

    fn unregister(&mut self) {
        if let Some((mods, sym)) = self.grabbed.take() {
            keys::ungrab(mods, sym);
        }
    }

    /// One repaint of the settings window, after any mouse or key that is waiting.
    fn refresh(&self) {
        self.listed.borrow_mut().take();
        PAGE_DUE.store(true, Ordering::SeqCst);
    }

    /// Starts listening, also while the previous dictation is still being written.
    fn start(&mut self) {
        drop(TAIL.lock()); // the previous sentence is queued first
        if self.visible && !self.finishing {
            return;
        }
        let open = self.visible;
        self.close_menu();
        // a chosen language whose model has gone falls back to Auto-Detect, rather than failing every time
        if !self.cfg.lang.is_empty() && !sys::installed().contains(&self.cfg.lang) {
            self.cfg.lang.clear();
        }
        self.utterance += 1;
        {
            let mut s = self.shared.lock().unwrap();
            s.words.clear();
            s.lang.clear();
            (s.sure, s.polishing, s.words_of) = (false, false, self.utterance);
        }
        let _ = self.tx.send(Cmd::Start { id: self.utterance, forced: self.forced(), mixed: self.cfg.mixed, paragraphs: self.cfg.paragraphs, words: sys::phrases(), langs: self.cfg.usable() });
        self.message.clear();
        self.heard_at = (Instant::now(), 0);
        match audio::start(self.tx.clone(), &self.cfg.mic) {
            Ok(m) => {
                self.mic = Some(m);
                if self.cfg.sounds {
                    sys::tick(true);
                }
            }
            Err(e) => self.message = e,
        }
        (self.visible, self.finishing, self.since, self.spoken) = (true, false, Instant::now(), Duration::ZERO);
        (self.latched, self.tap, self.down, self.spoiled) = (true, false, None, false);
        (self.pill, self.copied) = (Default::default(), None);
        self.heard.clear();
        jobs::DICTATING.store(true, Ordering::SeqCst);
        let d = x::get();
        self.target = d.active();
        for timer in [2, 3, 4] {
            self.timers.kill(timer);
        }
        self.note = None;
        if !open {
            // the monitor of the window you are typing in, else of the pointer
            let (px, py) = d.place_of(self.target).map_or_else(|| (d.pointer().0, d.pointer().1), |r| (r.x + r.w / 2, r.y + r.h / 2));
            let work = d.work_area(px, py);
            self.ps = d.scale() * self.cfg.panel_scale();
            self.centre = work.x + work.w / 2;
            self.bottom = work.y + work.h - (24.0 * self.ps) as i32;
            // take the picture of what is behind before the panel covers it
            d.hide(self.main);
            self.grab();
            self.born = Instant::now();
        }
        keys::grab(0, keys::ESCAPE);
        self.timers.set(1, 33);
        self.paint();
        d.show(self.main);
    }

    /// The picture behind the panel, for the glass.
    fn grab(&mut self) {
        let k = |v: f32| (v * self.ps).ceil() as i32;
        let (w, h) = (k(overlay::WIDTH), k(overlay::TALLEST));
        self.back = Backdrop::grab(self.centre - w / 2, self.bottom - h, w, h + k(24.0));
    }

    /// Hold Right Ctrl to talk; tap twice (or with Shift) for hands-free.
    fn ctrl(&mut self, what: keys::Talk) {
        use keys::Talk;
        match what {
            Talk::Release => {
                if let Some(t) = self.down.take() {
                    // Right Ctrl + click or wheel with nothing said: nothing was meant
                    if std::mem::take(&mut self.spoiled) && self.shared.lock().unwrap().words.is_empty() {
                        self.cancel();
                    } else if t.elapsed() >= Duration::from_millis(350) {
                        self.finish();
                    } else {
                        self.tap = true;
                        self.timers.set(3, 400);
                    }
                }
            }
            Talk::Used => {
                if self.down.take().is_some() {
                    self.cancel();
                }
            }
            // while holding: Shift or Print Screen; repeats find nothing left to do
            Talk::Keep => {
                if self.down.take().is_some() {
                    self.latched = true;
                }
            }
            _ if !self.visible || self.finishing => {
                self.start();
                if what == Talk::Press {
                    (self.latched, self.down) = (false, Some(Instant::now()));
                }
            }
            _ if self.tap => {
                (self.tap, self.latched) = (false, true);
                self.timers.kill(3);
            }
            _ if self.latched => self.finish(),
            _ => {}
        }
    }

    fn finish(&mut self) {
        if !self.visible || self.finishing {
            return;
        }
        if !paused(&self.mic) {
            self.spoken += self.since.elapsed();
        }
        self.since = Instant::now();
                self.finishing = true;
        self.pending.insert(self.utterance, self.target);
        let sounds = self.cfg.sounds && self.mic.is_some();
        let (mic, tx, id) = (self.mic.take(), self.tx.clone(), self.utterance);
        // off the UI thread: the microphone hears the last syllable before it closes
        std::thread::spawn(move || { let _tail = TAIL.lock(); drop(mic); if sounds { sys::tick(false); } let _ = tx.send(Cmd::Stop(id)); });
        self.paint();
    }

    /// Hands-free ends by itself once nothing new has been heard for the chosen time.
    fn auto_stop(&mut self) {
        if self.cfg.auto_stop == 0 || !self.latched || self.finishing || self.mic.is_none() || paused(&self.mic) {
            self.heard_at.0 = Instant::now();
            return;
        }
        let length: usize = self.shared.lock().unwrap().words.iter().map(|w| w.0.len()).sum();
        if length != self.heard_at.1 || f32::from_bits(audio::LEVEL.load(Ordering::Relaxed)) > 0.25 {
            self.heard_at = (Instant::now(), length);
        } else if self.heard_at.0.elapsed() >= Duration::from_secs(self.cfg.auto_stop as u64) {
            self.finish();
        }
    }

    /// Says so in the panel when nothing can be coming from the microphone.
    fn check_mic(&mut self) {
        let Some(mic) = self.mic.as_ref().filter(|_| !self.finishing) else { return };
        match mic.trouble() {
            Some(trouble) => self.message = trouble.into(),
            None if self.message.starts_with("The microphone") => self.message.clear(),
            None => {}
        }
    }

    fn cancel(&mut self) {
        worker::CANCELLED.store(self.utterance, Ordering::SeqCst); // the engine drops what is left of it
        release(self.mic.take());
        self.pending.remove(&self.utterance);
        let _ = self.tx.send(Cmd::Cancel);
        self.hide();
    }

    /// The screen locks or the PC goes to sleep: nobody should stay recorded behind a locked
    /// screen, and nothing may be typed at it.
    fn away(&mut self) {
        self.down = None;
        self.finish();
        self.pending.values_mut().for_each(|target| *target = NOWHERE);
    }

    fn hide(&mut self) {
        release(self.mic.take());
        (self.visible, self.finishing) = (false, false);
        (self.down, self.tap, self.back) = (None, false, None);
        self.close_menu();
        jobs::DICTATING.store(false, Ordering::SeqCst);
        for timer in [1, 2, 3] {
            self.timers.kill(timer);
        }
        keys::ungrab(0, keys::ESCAPE);
        x::get().hide(self.main);
    }

    fn paint(&mut self) {
        let (words, lang, sure, polishing) = {
            let s = self.shared.lock().unwrap();
            if s.words_of == self.utterance { (s.words.clone(), s.lang.clone(), s.sure, s.polishing) } else { Default::default() }
        };
        if !lang.is_empty() && (sure || !words.is_empty()) {
            self.heard = lang;
        }
        let name = match (self.cfg.lang.as_str(), self.heard.as_str()) {
            ("", "") => "Detecting\u{2026}",
            ("", heard) => language_name(heard),
            (chosen, _) => language_name(chosen),
        };
        if name != self.pill.1 {
            let name = name.to_string();
            self.pill = (std::mem::take(&mut self.pill.1), name);
            self.swapped = Instant::now();
        }
        let is_paused = paused(&self.mic);
        let view = overlay::View {
            language: self.pill.1.clone(),
            was: self.pill.0.clone(),
            swap: (self.swapped.elapsed().as_secs_f32() / 0.35).min(1.0),
            age: self.born.elapsed().as_secs_f32(),
            copied: self.copied.is_some_and(|t| t.elapsed() < Duration::from_millis(1400)),
            words,
            ms: if self.finishing || is_paused { self.spoken.as_millis() } else { (self.spoken + self.since.elapsed()).as_millis() },
            level: f32::from_bits(audio::LEVEL.load(Ordering::Relaxed)),
            paused: is_paused,
            finishing: self.finishing,
            polishing,
            clock: self.since.elapsed().as_secs_f32(),
            message: self.message.clone(),
        };
        // slides up into place when it opens
        let left = 1.0 - (self.born.elapsed().as_secs_f32() / 0.22).min(1.0);
        let drop = (left * left * left * 28.0 * self.ps) as i32;
        let behind = self.back.as_ref().map(|b| (b, self.centre, self.bottom + drop));
        let (pix, hits) = overlay::draw(&mut self.painter, &view, self.ps, behind);
        self.hits = hits;
        canvas::present(self.main, &pix, self.centre - pix.width() as i32 / 2, self.bottom - pix.height() as i32 + drop, (255.0 * (1.0 - left * left)) as u8);
    }

    /// Puts a language away, or brings it back.
    pub(crate) fn archive(&mut self, code: &'static str) {
        let mut list: Vec<String> = self.cfg.archived.split(',').filter(|c| !c.is_empty()).map(String::from).collect();
        if let Some(i) = list.iter().position(|c| c == code) {
            list.remove(i);
        } else if self.cfg.active().len() <= 1 {
            self.status = "Keep at least one language active".into();
            return;
        } else {
            list.push(code.into());
            self.cfg.file_langs = self.cfg.file_langs.split(',').filter(|c| *c != code).collect::<Vec<_>>().join(",");
            if self.cfg.lang == code {
                self.cfg.lang.clear();
            }
        }
        self.cfg.archived = list.join(",");
        self.set_language(self.cfg.lang.clone());
    }

    fn set_language(&mut self, code: String) {
        self.cfg.lang = code;
        self.cfg.save();
        if self.visible {
            let _ = self.tx.send(Cmd::Language(self.forced()));
            self.paint();
        }
        self.refresh();
    }

    /// The small note that says where the text went; gone after a moment.
    fn toast(&mut self, message: &str) {
        self.hits.clear();
        let d = x::get();
        d.hide(self.main);
        let size = overlay::toast(&mut self.painter, message, self.ps, None);
        let (w, h) = (size.width() as i32, size.height() as i32);
        let back = Backdrop::grab(self.centre - w / 2, self.bottom - h, w, h);
        let behind = back.as_ref().map(|b| (b, self.centre, self.bottom));
        let pix = overlay::toast(&mut self.painter, message, self.ps, behind);
        canvas::present(self.main, &pix, self.centre - w / 2, self.bottom - h, 255);
        d.show(self.main);
        self.note = Some((pix, self.centre - w / 2, self.bottom - h));
        self.timers.set(4, 2600);
    }

    /// Puts a finished dictation where it belongs: typed if something takes text, else copied.
    fn deliver(&mut self, id: u64, target: u32, text: &str) -> bool {
        let tidied = dictagram::asr::tidy(text, self.cfg.no_period, self.cfg.latin_digits);
        let text = tidied.as_str();
        if text.is_empty() {
            return false;
        }
        if self.cfg.history {
            history::add(&mut self.history, text);
        }
        let d = x::get();
        if target != 0 && target != NOWHERE && d.place_of(target).is_some() && d.active() != target {
            d.activate(target);
            std::thread::sleep(Duration::from_millis(120));
        }
        let window = d.active();
        // never into another program: the one it started in may not have come back to the front
        let strayed = sys::strayed(target, window, |w| d.pid_of(w));
        let paste = self.cfg.paste && !strayed && window != self.page && !d.takes_no_text(window);
        self.put_away(id);
        self.type_out(window, text, paste);
        true
    }

    /// Closes the popup if it is still the one that was waiting for these words.
    fn put_away(&mut self, id: u64) {
        if id == self.utterance && self.finishing {
            self.hide();
        }
    }

    fn type_out(&mut self, window: u32, text: &str, paste: bool) {
        // Return is pressed only when the words are known to go somewhere
        let enter = self.cfg.enter && paste;
        // a sentence that follows the last one gets a space, so the two don't stick together
        let spaced;
        let text = if paste && sys::follows_on(window) && text.starts_with(char::is_alphanumeric) {
            spaced = format!(" {text}");
            spaced.as_str()
        } else {
            text
        };
        if !sys::deliver(text, paste, enter) {
            self.balloon("The clipboard is busy, the text was not copied.");
            return;
        }
        if paste && !enter {
            sys::pasted(window);
        }
        if paste || !self.cfg.paste_note {
            return;
        }
        let note = "Copied. Press Ctrl + V to paste it.";
        if self.visible { self.balloon(note) } else { self.toast(note) }
    }

    fn balloon(&self, text: &str) {
        let child = std::process::Command::new("notify-send").args(["--app-name=Dictagram", "--icon=dictagram", "Dictagram", text]).spawn();
        if let Ok(mut child) = child {
            std::thread::spawn(move || child.wait());
        }
    }

    /// The engine or a download has news.
    fn update(&mut self) {
        let (results, error, notice) = {
            let mut s = self.shared.lock().unwrap();
            (std::mem::take(&mut s.results), std::mem::take(&mut s.error), s.notice.take())
        };
        let page_news = PAGE_NEWS.swap(false, Ordering::SeqCst) || !results.is_empty() || !error.is_empty() || notice.is_some();
        if !error.is_empty() {
                        if self.visible {
                self.message = error.clone();
                release(self.mic.take());
                self.finishing = true;
                self.timers.set(2, 4000);
            } else {
                self.balloon(&error);
            }
            self.status = error;
        }
        if let Some(n) = notice {
            self.balloon(&n);
            self.status = n;
        }
        for (id, text) in results {
            let Some(target) = self.pending.remove(&id) else { continue };
            // the popup stays until the words are placed, so a slow program never looks like a hang
            if !self.deliver(id, target, &text) {
                self.put_away(id);
            }
        }
        // the popup repaints from its own timer; painting here as well only held back clicks
        if page_news {
            self.refresh();
        }
    }

    fn entries(&self, kind: Menu) -> Vec<popup::Entry> {
        let mut list = Vec::new();
        match kind {
            Menu::Mic => {
                list.push(popup::entry(200, "Windows default", self.cfg.mic.is_empty()));
                for (i, name) in audio::devices().iter().enumerate() {
                    list.push(popup::entry(201 + i as u32, name, *name == self.cfg.mic));
                }
                return list;
            }
            Menu::Silence => return SILENCE.iter().enumerate().map(|(i, &s)| popup::entry(300 + i as u32, &silence_name(s), s == self.cfg.auto_stop)).collect(),
            Menu::Files => return self.file_entries(),
            _ => {}
        }
        let tray = matches!(kind, Menu::Tray);
        if tray {
            list.extend([popup::entry(1, "Start dictation", false), popup::entry(2, "Transcribe audio file\u{2026}", false)]);
            if !self.history.is_empty() {
                list.push(popup::entry(6, "Copy last dictation", false));
            }
            list.push(popup::separator());
        }
        list.push(popup::entry(100, "Auto-Detect", self.cfg.lang.is_empty()));
        let all = sys::languages();
        for parked in [false, true] {
            if parked && all.iter().any(|c| self.cfg.parked(c)) {
                list.push(popup::header("Archived"));
            }
            for (i, code) in all.iter().enumerate().filter(|(_, c)| self.cfg.parked(c) == parked) {
                let mut e = popup::entry(101 + i as u32, language_name(code), *code == self.cfg.lang);
                e.dim = parked;
                e.tag = model_name(code);
                list.push(e);
                if !tray {
                    model_entries(&mut list, i, code, parked);
                }
            }
        }
        list.push(popup::separator());
        if tray {
            list.extend([popup::entry(3, "Settings", false), popup::entry(4, "Quit Dictagram", false)]);
        } else {
            list.push(popup::entry(5, "Add languages\u{2026}", false));
        }
        list
    }

    fn draw_menu(&mut self) -> popup::Drawn {
        let (at, work) = (self.menu_at, x::get().work_area(self.menu_at.0, self.menu_at.1));
        let (left, top, right, under) = (work.x, work.y, work.x + work.w, work.y + work.h);
        // towards whichever side has more room
        let down = under - at.1 > at.1 - top;
        let tallest = if down { under - at.1 } else { at.1 - top };
        popup::draw(&mut self.painter, &self.menu, self.hover, self.menu_s, tallest as f32, self.menu_back.as_ref(), |w, h| {
            let y = if down { at.1.min(under - h) } else { at.1 - h };
            (at.0.min(right - w).max(left), y.max(top))
        })
    }

    /// Opens the menu at (x, bottom) in screen pixels: above that point, or below it if there is more room.
    fn open_menu(&mut self, kind: Menu, x: i32, bottom: i32) {
        self.close_menu();
        self.menu_from = None;
        (self.menu, self.menu_kind) = (self.entries(kind), kind);
        (self.menu_at, self.hover) = ((x, bottom), usize::MAX);
        self.menu_s = x::get().scale();
        // a first pass finds where it will be, so the picture behind it can be taken
        let first = self.draw_menu();
        self.menu_back = Backdrop::grab(first.at.0, first.at.1, first.pix.width() as i32, first.pix.height() as i32);
        (self.menu_born, self.menu_open) = (Instant::now(), true);
        self.paint_menu();
        keys::grab(0, keys::ESCAPE);
        x::get().show(self.popup);
        self.timers.set(5, 30);
    }

    fn paint_menu(&mut self) {
        let drawn = self.draw_menu();
        self.menu_hits = drawn.hits;
        let t = 1.0 - (self.menu_born.elapsed().as_secs_f32() / 0.18).min(1.0);
        let ease = 1.0 - t * t * t;
        let slide = ((1.0 - ease) * 12.0 * self.menu_s) as i32;
        let slide = if drawn.at.1 >= self.menu_at.1 { -slide } else { slide };
        canvas::present(self.popup, &drawn.pix, drawn.at.0, drawn.at.1 + slide, (255.0 * ease) as u8);
    }

    fn close_menu(&mut self) {
        if !std::mem::take(&mut self.menu_open) {
            return;
        }
        (self.menu_closed, self.menu_back) = (Some(Instant::now()), None);
        self.timers.kill(5);
        x::get().hide(self.popup);
        if !self.visible {
            keys::ungrab(0, keys::ESCAPE);
        }
    }

    /// While the menu is up: hover light, the opening motion, and a click outside closes it.
    fn watch_menu(&mut self) {
        let d = x::get();
        let (px, py, pressed) = d.pointer();
        let Some(r) = d.place_of(self.popup) else { return };
        let (x, y) = ((px - r.x) as f32, (py - r.y) as f32);
        let over = self.menu_hits.iter().find(|h| inside(h.0, x, y)).map_or(usize::MAX, |h| h.1);
        let opening = self.menu_born.elapsed() < Duration::from_millis(220);
        if pressed && !r.holds(px, py) && !opening {
            self.close_menu();
        } else if opening || over != self.hover {
            self.hover = over;
            self.paint_menu();
        }
    }

    fn click_menu(&mut self, x: f32, y: f32) {
        let Some(id) = self.menu_hits.iter().find(|h| inside(h.0, x, y)).and_then(|h| self.menu.get(h.1)).map(|e| e.id) else { return };
        self.choose(id);
    }

    fn choose(&mut self, id: u32) {
        // the list stays open while you tick languages for a file, or choose a model
        if id >= 500 {
            self.pick_for_files(id);
            return;
        }
        self.close_menu();
        match id {
            1 => {
                if !self.visible || self.finishing {
                    self.start();
                    self.target = 0; // wherever the focus is when you finish
                }
            }
            2 => {
                (self.tab, self.scroll) = (Tab::Files, 0.0);
                self.show_page();
                self.dialog(Pick::Open);
            }
            3 => self.show_page(),
            4 => self.quit = true,
            5 => {
                (self.tab, self.scroll) = (Tab::Languages, 0.0);
                self.leave();
                self.show_page();
            }
            6 => {
                if let Some(e) = self.history.last() {
                    sys::deliver(&e.text, false, false);
                }
            }
            100 => self.set_language(String::new()),
            200..300 => {
                self.cfg.mic = if id == 200 { String::new() } else { audio::devices().get(id as usize - 201).cloned().unwrap_or_default() };
                self.cfg.save();
                self.refresh();
            }
            300..400 => {
                self.cfg.auto_stop = SILENCE.get(id as usize - 300).copied().unwrap_or(0);
                self.cfg.save();
                self.refresh();
            }
            n => {
                if let Some(code) = sys::languages().get((n - 101) as usize) {
                    self.set_language(code.clone());
                }
            }
        }
    }

    /// Leaves the panel for the settings window without throwing away what was said.
    fn leave(&mut self) {
        if !self.visible || self.finishing {
            return;
        }
        if self.shared.lock().unwrap().words.is_empty() {
            self.cancel();
        } else {
            self.target = self.page; // never typed into our own window: copied, and kept in history
            self.finish();
        }
    }

    /// The Transcribe page's list: which languages a file is written in, and by which model.
    fn file_entries(&self) -> Vec<popup::Entry> {
        let all = sys::languages();
        let chosen: Vec<&str> = self.cfg.file_langs.split(',').filter(|c| all.iter().any(|h| h == c)).collect();
        let mut list = vec![popup::entry(500, "Auto-Detect", chosen.is_empty())];
        for parked in [false, true] {
            if parked && all.iter().any(|c| self.cfg.parked(c)) {
                list.push(popup::header("Archived"));
            }
            for (i, code) in all.iter().enumerate().filter(|(_, c)| self.cfg.parked(c) == parked) {
                let used = model_name(code);
                let mut e = popup::entry(501 + i as u32, language_name(code), chosen.contains(&code.as_str()));
                (e.dim, e.tag) = (parked, used.clone());
                list.push(e);
                model_entries(&mut list, i, code, parked);
            }
        }
        list.push(popup::separator());
        list.push(popup::entry(5, "Manage languages and models\u{2026}", false));
        list
    }

    fn pick_for_files(&mut self, id: u32) {
        let all = sys::languages();
        match id {
            500 => self.cfg.file_langs.clear(),
            501..1000 => {
                if let Some(code) = all.get(id as usize - 501) {
                    let mut on: Vec<&str> = self.cfg.file_langs.split(',').filter(|c| all.iter().any(|h| h == c)).collect();
                    match on.iter().position(|c| c == code) {
                        Some(i) => drop(on.remove(i)),
                        None => on.push(code),
                    }
                    self.cfg.file_langs = on.join(",");
                }
            }
            _ => {
                let (lang, pack) = ((id - 1000) / 100, (id - 1000) % 100);
                if let (Some(code), Some(p)) = (all.get(lang as usize), download::PACKS.get(pack as usize)) {
                    let _ = std::fs::write(dictagram::models_dir().join(format!("{code}.use")), p.0.trim_end_matches(".tzf"));
                }
            }
        }
        self.cfg.save();
        if id == 500 {
            self.close_menu();
        } else {
            self.menu = self.entries(self.menu_kind);
            self.paint_menu();
        }
        self.refresh();
    }

    fn click(&mut self, x: f32, y: f32) {
        let Some(hit) = self.hits.iter().find(|h| inside(h.0, x, y)).map(|h| h.1) else { return };
        match hit {
            Hit::Cancel => self.cancel(),
            Hit::Send => self.finish(),
            Hit::Gear => {
                self.leave();
                self.show_page();
            }
            Hit::Language => {
                // a click on the pill while the menu is up has just closed it
                if self.menu_closed.is_none_or(|t| t.elapsed() > Duration::from_millis(250)) {
                    let Some(pill) = self.hits.iter().find(|h| h.1 == Hit::Language).map(|h| h.0) else { return };
                    let Some(r) = x::get().place_of(self.main) else { return };
                    let edge = |v: f32| (v * self.ps) as i32;
                    self.open_menu(Menu::Language, r.x + pill[0] as i32 - edge(16.0), r.y + pill[1] as i32 + edge(10.0));
                }
            }
            Hit::Copy => {
                let heard = jobs::plain(&self.shared.lock().unwrap().words);
                let text = dictagram::asr::tidy(&heard, self.cfg.no_period, self.cfg.latin_digits);
                if sys::deliver(&text, false, false) {
                    self.copied = Some(Instant::now());
                }
                self.paint();
            }
            Hit::Pause => {
                if let Some(m) = &self.mic {
                    let was = m.paused.fetch_xor(true, Ordering::Relaxed);
                    if !was {
                        self.spoken += self.since.elapsed();
                        // paused: give everything heard so far the accurate pass
                        self.shared.lock().unwrap().polishing = true;
                        let _ = self.tx.send(Cmd::Flush);
                    }
                    self.since = Instant::now();
                }
                self.paint();
            }
        }
    }

    fn show_page(&mut self) {
        self.entered = Instant::now();
        let d = x::get();
        self.page_shown = true;
        self.render_page(); // the first frame is ready before the window appears
        d.show(self.page);
        d.activate(self.page);
        self.timers.set(6, 33);
        self.refresh();
    }

    /// Opens a system file dialog; its answer comes back as an event.
    fn dialog(&self, what: Pick) {
        let mut args = vec!["--file-selection".to_string(), "--separator=\n".into()];
        let title = match what {
            Pick::Open => {
                args.extend(["--multiple".into(), "--file-filter=Video and audio | *.mp4 *.mkv *.mov *.webm *.avi *.m4v *.wmv *.flv *.ts *.mpg *.mpeg *.3gp *.wav *.mp3 *.m4a *.aac *.flac *.ogg *.oga *.opus".into(), "--file-filter=All files | *".into()]);
                "Transcribe audio or video"
            }
            Pick::Import => {
                args.extend(["--file-filter=Model files | *.gz *.tzf".into(), "--file-filter=All files | *".into()]);
                "Import a model file"
            }
            Pick::Folder => {
                args.push("--directory".into());
                "Where should Dictagram keep its models?"
            }
            Pick::Out => {
                args.push("--directory".into());
                "Where should subtitles be saved?"
            }
            Pick::History => {
                args.extend(["--save".into(), "--confirm-overwrite".into(), "--filename=Dictagram history.txt".into()]);
                "Save the history"
            }
        };
        args.push(format!("--title={title}"));
        std::thread::spawn(move || {
            let Ok(out) = std::process::Command::new("zenity").args(args).output() else { return };
            let paths: Vec<PathBuf> = String::from_utf8_lossy(&out.stdout).lines().filter(|l| !l.is_empty()).map(PathBuf::from).collect();
            if !paths.is_empty() {
                post(Ev::Picked(what, paths));
            }
        });
    }

    fn picked(&mut self, what: Pick, paths: Vec<PathBuf>) {
        let Some(first) = paths.first().cloned() else { return };
        match what {
            Pick::Open => self.stage(paths),
            Pick::Out => {
                self.cfg.out_dir = first.display().to_string();
                self.cfg.save();
            }
            Pick::History => {
                let text: String = self.history.iter().map(|e| format!("[{}] {}\n\n", e.when, e.text)).collect();
                self.status = match std::fs::write(&first, text) {
                    Ok(()) => format!("Saved to {}", first.display()),
                    Err(e) => format!("Could not save: {e}"),
                };
            }
            Pick::Import => {
                self.status = match download::import(&dictagram::models_dir(), &first) {
                    Ok(name) => format!("{name} imported."),
                    Err(e) => e,
                };
            }
            Pick::Folder => {
                if self.board.lock().unwrap().values().any(|t| !matches!(t.phase, downloads::Phase::Failed(_))) {
                    self.status = "Pause or finish the downloads first.".into();
                } else {
                    self.status = "Moving the models\u{2026}".into();
                    let shared = self.shared.clone();
                    std::thread::spawn(move || {
                        let message = match folders::relocate(&first) {
                            Ok(dir) => format!("Models are now in {}", dir.display()),
                            Err(e) => format!("Could not move the models: {e}"),
                        };
                        shared.lock().unwrap().notice = Some(message);
                        news();
                    });
                }
            }
        }
        self.refresh();
    }

    /// Puts files on the Transcribe page's list; nothing runs until Start.
    fn stage(&mut self, paths: Vec<PathBuf>) {
        for path in paths {
            if path.is_file() && !self.staged.contains(&path) {
                self.staged.push(path);
            }
        }
        (self.tab, self.scroll) = (Tab::Files, 0.0);
        self.show_page();
    }

    /// Queues the whole list, with the options as they are now.
    fn start_files(&mut self) {
        for path in std::mem::take(&mut self.staged) {
            self.shared.lock().unwrap().queue.push(path.clone());
            let style = dictagram::subs::Style::from_name(&self.cfg.subtitles);
            let have = crate::sys::languages();
            let only: Vec<String> = self.cfg.file_langs.split(',').filter(|c| have.iter().any(|h| h == c)).map(String::from).collect();
            // one chosen language is a lock: nothing else is written
            let forced = (only.len() == 1).then(|| only[0].clone());
            let only = if only.is_empty() { self.cfg.active() } else { only };
            let _ = self.files.send(jobs::Request { path, mixed: self.cfg.mixed && forced.is_none(), forced, style, only, formats: self.cfg.formats.clone(), out: (!self.cfg.out_dir.is_empty()).then(|| PathBuf::from(&self.cfg.out_dir)) });
        }
        self.scroll = 0.0;
    }
}

impl App {
    fn timer(&mut self, id: usize) {
        match id {
            1 if self.visible => {
                self.auto_stop();
                self.check_mic();
                self.paint();
            }
            2 => self.hide(),
            3 => {
                self.timers.kill(3);
                if self.tap {
                    self.cancel(); // a single short tap: nothing was meant
                }
            }
            4 => {
                self.timers.kill(4);
                self.note = None;
                if !self.visible {
                    x::get().hide(self.main);
                }
            }
            5 => self.watch_menu(),
            6 => self.animate_page(),
            _ => {}
        }
    }

    fn event(&mut self, event: Ev) {
        match event {
            Ev::X(e) => self.x_event(e),
            Ev::News => {
                NEWS.store(false, Ordering::SeqCst);
                self.update();
            }
            Ev::Choose(id) => self.choose(id),
            Ev::ShowPage => self.show_page(),
            Ev::Toggle => self.toggle_dictation(),
            Ev::Away => self.away(),
            Ev::Quit => self.quit = true,
            Ev::Picked(what, paths) => self.picked(what, paths),
        }
    }

    fn toggle_dictation(&mut self) {
        if self.visible && !self.finishing {
            self.finish();
        } else {
            self.start();
        }
    }

    fn x_event(&mut self, event: Event) {
        let d = x::get();
        match event {
            Event::KeyPress(k) if k.event == d.root => {
                if d.keymap().sym(k.detail, 0) == keys::ESCAPE {
                    if self.menu_open { self.close_menu() } else if self.visible { self.cancel() }
                } else {
                    self.toggle_dictation();
                }
            }
            Event::KeyPress(k) if k.event == self.page => self.page_key(k.detail, k.state.into()),
            Event::XinputRawKeyPress(k) | Event::XinputRawKeyRelease(k) if sys::own_keys() => {
                // the keys of our own paste
                let _ = k;
            }
            Event::XinputRawKeyPress(k) => self.raw_key(k.detail as u8, true),
            Event::XinputRawKeyRelease(k) => self.raw_key(k.detail as u8, false),
            // 4 to 7 are the wheel, which moves no caret
            Event::XinputRawButtonPress(k) if k.detail <= 7 => {
                self.spoiled |= self.down.is_some();
                if k.detail > 3 {
                    return;
                }
                let (px, py, _) = d.pointer();
                let ours = [self.page, self.main, self.popup].iter().any(|&w| d.place_of(w).is_some_and(|r| r.holds(px, py)));
                if !ours {
                    sys::touched();
                }
            }
            Event::ButtonPress(b) if b.event == self.page => self.page_press(b.detail, b.event_x.into(), b.event_y.into(), b.root_x.into(), b.root_y.into(), b.time),
            Event::ButtonRelease(b) if b.detail == 1 => {
                let (x, y) = (b.event_x as f32, b.event_y as f32);
                if b.event == self.main {
                    self.click(x, y);
                } else if b.event == self.popup {
                    self.click_menu(x, y);
                } else if b.event == self.page {
                    self.click_page(x, y);
                }
            }
            Event::Expose(e) if e.count == 0 => {
                if e.window == self.page {
                    PAGE_DUE.store(true, Ordering::SeqCst);
                } else if e.window == self.main && !self.visible && let Some((pix, x, y)) = &self.note {
                    canvas::present(self.main, pix, *x, *y, 255);
                }
            }
            other => self.page_event(other),
        }
    }

    /// The shortcut that starts and ends dictation is not typing.
    fn is_shortcut(&self, code: u8) -> bool {
        let d = x::get();
        self.grabbed.is_some_and(|(mods, sym)| d.keymap().code(sym) == Some(code) && d.modifiers() & mods == mods)
    }

    fn raw_key(&mut self, code: u8, down: bool) {
        let what = self.talk.key(code, down);
        // a real key (not a modifier) ends the run of pastes
        if down && code != self.talk.code && !matches!(code, 37 | 50 | 62 | 64 | 105 | 108 | 133 | 134) && !self.is_shortcut(code) {
            sys::touched();
        }
        if let Some(what) = what && !self.capturing {
            self.ctrl(what);
        }
    }
}

/// `--download fa` fetches a language without opening a window.
fn fetch_pack(name: &str) -> Result<(), String> {
    let file = format!("{name}.tzf");
    let pack = *download::PACKS.iter().find(|p| p.0 == file).ok_or("unknown language pack")?;
    let dir = dictagram::models_dir();
    let stop = std::sync::atomic::AtomicBool::new(false);
    download::BASE.iter().chain([&pack]).try_for_each(|&f| download::fetch(&dir, f, &stop, &|_| {}))
}

fn socket_path() -> PathBuf {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(sys::data_dir);
    let display = std::env::var("DISPLAY").unwrap_or_default().replace(['/', ':'], "");
    dir.join(format!("dictagram-{display}.sock"))
}

/// Tells the running copy what to do; false if there is none.
fn tell_running(word: &str) -> bool {
    UnixStream::connect(socket_path()).and_then(|mut s| s.write_all(word.as_bytes())).is_ok()
}

fn listen() {
    let path = socket_path();
    let _ = std::fs::remove_file(&path);
    let Ok(listener) = UnixListener::bind(path) else { return };
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut word = String::new();
            let _ = stream.read_to_string(&mut word);
            post(match word.as_str() {
                "toggle" => Ev::Toggle,
                "quit" => Ev::Quit,
                _ => Ev::ShowPage,
            });
        }
    });
}

fn main() {
    let mut args = std::env::args_os().skip(1);
    let mut word = "show";
    let mut hidden = false;
    match args.next().as_ref().and_then(|a| a.to_str()) {
        Some("--render") => return render::render(args.next().unwrap_or_else(|| ".".into()).as_ref()),
        Some("--selftest") => return jobs::selftest(args.next().unwrap_or_default().into(), args.next().unwrap_or_default().into()),
        Some("--download") => {
            let name = args.next().and_then(|a| a.into_string().ok()).unwrap_or_default();
            if let Err(e) = fetch_pack(&name) {
                eprintln!("{e}");
                std::process::exit(1);
            }
            return;
        }
        Some("--toggle") => word = "toggle",
        Some("--quit") => word = "quit",
        Some("--hidden") => hidden = true,
        Some(other) => {
            eprintln!("usage: dictagram [--hidden | --toggle | --quit | --download PACK], not {other}");
            std::process::exit(2);
        }
        None => {}
    }
    if tell_running(word) || word == "quit" {
        return;
    }
    if let Err(e) = run(word == "toggle", hidden) {
        eprintln!("Dictagram: {e}");
        std::process::exit(1);
    }
}

fn run(dictate: bool, hidden: bool) -> Result<(), String> {
    let d = x::open()?;
    let (tx_events, events) = channel();
    let _ = EVENTS.set(tx_events);
    let cfg = Config::load();
    sys::heal_autostart(cfg.autostart);
    let main = d.floating("Dictagram")?;
    let popup = d.floating("Dictagram menu")?;
    let s = d.scale();
    let (page, page_size) = page::create(s)?;
    keys::watch()?;
    listen();
    away::watch();
    std::thread::spawn(move || {
        while let Ok(event) = d.conn.wait_for_event() {
            post(Ev::X(event));
        }
        post(Ev::Quit); // the X server is gone
    });

    let shared = Arc::new(Mutex::new(Shared::default()));
    let tx = worker::spawn(shared.clone(), news);
    let files = jobs::spawn(shared.clone(), || {
        PAGE_NEWS.store(true, Ordering::SeqCst);
        news();
    });
    let now = Instant::now();
    let mut app = App {
        main, page, popup, page_shown: false, page_size, timers: Timers::default(), talk: Default::default(), grabbed: None, tray: None, note: None, quit: false,
        painter: Painter::new(), cfg, shared, tx, files, staged: Vec::new(), status: String::new(),
        mic: None, visible: false, finishing: false, utterance: 0, pending: HashMap::new(), target: 0, since: now, spoken: Duration::ZERO,
        message: String::new(), centre: 0, bottom: 0, ps: s, hits: Vec::new(), born: now, back: None,
        heard: String::new(), pill: Default::default(), swapped: now, copied: None, down: None, tap: false, latched: false, spoiled: false,
        menu: Vec::new(), menu_kind: Menu::Tray, menu_hits: Vec::new(), menu_back: None, menu_at: (0, 0), menu_born: now, menu_closed: None, menu_open: false, menu_s: s, menu_from: None, hover: 0,
        s, glass: false, tab: Tab::Dictation, scroll: 0.0, full: 0.0, capturing: false, page_hits: Vec::new(), page_hover: None, flip: None, entered: now,
        onboard: None, listed: Default::default(), query: String::new(), board: Default::default(), history: history::load(), heard_at: (now, 0),
    };
    app.register();
    app.tray = tray::spawn(app.tray_state());
    // a first run gets its own window: welcome, languages, how to speak
    if sys::installed().is_empty() {
        app.tab = Tab::Languages;
        let packs: Vec<&'static str> = download::PACKS.iter().map(|p| p.0).collect();
        app.onboard = Some(settings::onboard::Onboard::new(&sys::keyboard_languages(), &packs));
        app.show_page();
    } else if app.tray.is_none() && !hidden {
        app.show_page();
    }
    if dictate {
        app.start();
    }

    while !app.quit {
        let first = match app.timers.next() {
            Some(at) => match events.recv_timeout(at.saturating_duration_since(Instant::now())) {
                Ok(e) => Some(e),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => break,
            },
            None => events.recv().ok(),
        };
        // everything that waits is handled before the one repaint
        for event in first.into_iter().chain(events.try_iter().take(256)) {
            app.event(event);
        }
        for id in app.timers.due() {
            app.timer(id);
        }
        if PAGE_DUE.swap(false, Ordering::SeqCst) {
            app.paint_page();
            app.sync_tray();
        }
        d.flush();
    }
    release(app.mic.take());
    let _ = std::fs::remove_file(socket_path());
    Ok(())
}
