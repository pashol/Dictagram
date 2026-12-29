//! The settings window: what it shows and what a click, a key or a dropped file does in it.
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use x11rb::connection::Connection;
use x11rb::properties::WmSizeHints;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::*;
use x11rb::wrapper::ConnectionExt as _;

use dictagram::asr::{language_name, native_name};
use dictagram::models_dir;

use crate::canvas::inside;
use crate::settings::{self, Item, Lang, State, Tab};
use crate::sys;
use crate::x;
use crate::{App, Menu, Pick, download, downloads, history, jobs, keys};

/// The window, hidden until asked for, and its size. It draws its own title bar.
pub(crate) fn create(s: f32) -> Result<(u32, (i32, i32)), String> {
    let d = x::get();
    let pointer = d.pointer();
    let work = d.work_area(pointer.0, pointer.1);
    let (w, h) = ((590.0 * s) as i32, (work.h - (80.0 * s) as i32).min((560.0 * s) as i32));
    let (x, y) = (work.x + (work.w - w) / 2, work.y + (work.h - h) / 2);
    let e = |e: &dyn std::fmt::Display| format!("cannot create the settings window: {e}");
    let page = d.conn.generate_id().map_err(|x| e(&x))?;
    let values = CreateWindowAux::new().background_pixel(d.screen.black_pixel).event_mask(
        EventMask::EXPOSURE | EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE | EventMask::POINTER_MOTION | EventMask::LEAVE_WINDOW
            | EventMask::KEY_PRESS | EventMask::STRUCTURE_NOTIFY | EventMask::FOCUS_CHANGE,
    );
    d.conn.create_window(x11rb::COPY_DEPTH_FROM_PARENT, page, d.root, x as i16, y as i16, w as u16, h as u16, 0, WindowClass::INPUT_OUTPUT, x11rb::COPY_FROM_PARENT, &values).map_err(|x| e(&x))?;
    d.name(page, "Dictagram Settings");
    let _ = d.conn.change_property32(PropMode::REPLACE, page, d.atom("WM_PROTOCOLS"), AtomEnum::ATOM, &[d.atom("WM_DELETE_WINDOW")]);
    let _ = d.conn.change_property32(PropMode::REPLACE, page, d.atom("XdndAware"), AtomEnum::ATOM, &[5]);
    // no title bar from the window manager: (flags: decorations, functions, decorations, ...)
    let motif = d.atom("_MOTIF_WM_HINTS");
    let _ = d.conn.change_property32(PropMode::REPLACE, page, motif, motif, &[2, 0, 0, 0, 0]);
    let mut hints = WmSizeHints::new();
    hints.min_size = Some(((500.0 * s) as i32, (420.0 * s) as i32));
    hints.position = Some((x11rb::properties::WmSizeHintsSpecification::ProgramSpecified, x, y));
    let _ = hints.set_normal_hints(&d.conn, page);
    let icon = crate::mark::draw(64);
    let mut data = vec![64u32, 64];
    data.extend(icon.pixels().iter().map(|p| {
        let c = p.demultiply();
        u32::from_be_bytes([c.alpha(), c.red(), c.green(), c.blue()])
    }));
    let _ = d.conn.change_property32(PropMode::REPLACE, page, d.atom("_NET_WM_ICON"), AtomEnum::CARDINAL, &data);
    Ok((page, (w, h)))
}

pub(crate) type Listing = (Vec<Lang>, Vec<settings::Pack>, String);

impl App {
    /// Every language the recogniser has, as the Languages page lists them.
    fn languages(&self) -> Vec<Lang> {
        let dir = models_dir();
        let keys = sys::keyboard_languages();
        // one look at the disk for each pack, not one for each language against every pack
        let here: Vec<&str> = download::PACKS.iter().filter(|p| dir.join(p.0).exists()).map(|p| p.0.trim_end_matches(".tzf")).collect();
        let mut list = Vec::new();
        for (pack, &(file, size, _)) in download::PACKS.iter().enumerate() {
            let codes: Vec<&'static str> = file.trim_end_matches(".tzf").split('-').collect();
            for &code in &codes {
                // two languages come in two packs: list each once, from its own pack
                if (code == "en" && !file.starts_with("en-ru")) || (code == "bn" && file != "bn.tzf") || (code == "fa" && file != "fa.tzf") {
                    continue;
                }
                let others: Vec<&str> = codes.iter().filter(|c| **c != code).map(|c| language_name(c)).collect();
                list.push(Lang {
                    code,
                    pack,
                    name: language_name(code),
                    native: native_name(code),
                    mb: (size + 500_000) / 1_000_000,
                    with: match others.len() {
                        0 => String::new(),
                        1 | 2 => others.join(" and "),
                        n => format!("{n} others"),
                    },
                    state: if here.iter().any(|p| p.split('-').any(|c| c == code)) { State::Installed } else { self.state_of(&dir, file) },
                    suggested: code == "en" || keys.contains(&code),
                    selected: self.cfg.lang == code,
                    archived: self.cfg.parked(code),
                });
            }
        }
        let rank = |l: &Lang| if l.code == "en" { 50 } else { keys.iter().position(|k| *k == l.code).unwrap_or(99) };
        list.sort_by_key(|l| (rank(l), l.name));
        list
    }

    fn state_of(&self, dir: &std::path::Path, file: &str) -> State {
        if let Some(t) = self.board.lock().unwrap().get(file) {
            return match &t.phase {
                downloads::Phase::Failed(e) => State::Failed(e.clone()),
                phase => State::Loading {
                    done: t.done,
                    total: t.total,
                    speed: t.speed,
                    core: t.core,
                    waiting: match phase {
                        downloads::Phase::Waiting(s) => Some(*s),
                        _ => None,
                    },
                    queued: *phase == downloads::Phase::Queued,
                },
            };
        }
        if dir.join(file).exists() {
            return State::Installed;
        }
        match download::partial(dir, file) {
            0 => State::Missing,
            n => State::Partial(n),
        }
    }

    /// Every model file, for the Models page.
    fn packs(&self) -> Vec<settings::Pack> {
        let dir = models_dir();
        download::PACKS.iter().enumerate().map(|(pack, &(file, bytes, _))| {
            let names: Vec<&str> = file.trim_end_matches(".tzf").split('-').map(language_name).collect();
            let title = match names.len() {
                1..=4 => names.join(" + "),
                n => format!("{} + {} more", names[..3].join(", "), n - 3),
            };
            settings::Pack { pack, file, title, bytes, state: self.state_of(&dir, file) }
        }).collect()
    }

    fn space(&self) -> String {
        let dir = models_dir();
        let used: u64 = std::fs::read_dir(&dir).into_iter().flatten().flatten().filter_map(|e| e.metadata().ok()).map(|m| m.len()).sum();
        let free = download::free_space(&dir).unwrap_or(0);
        format!("Models use {} MB  \u{b7}  {:.1} GB free on this drive", used / 1_000_000, free as f64 / 1e9)
    }

    /// The Languages page's lists. Reading them takes the disk, so the frames of an animation
    /// share one reading; `refresh` throws it away whenever something has changed.
    fn listing(&self) -> Listing {
        let mut kept = self.listed.borrow_mut();
        match kept.as_ref() {
            Some((read, listing)) if read.elapsed() < Duration::from_millis(400) => listing.clone(),
            _ => {
                let listing = (self.languages(), self.packs(), self.space());
                *kept = Some((Instant::now(), listing.clone()));
                listing
            }
        }
    }

    fn model(&self) -> settings::Model {
        let (languages, packs, space) = if matches!(self.tab, Tab::Languages | Tab::Models) || self.onboard.is_some() { self.listing() } else { Listing::default() };
        // one lock, released here: a second `lock()` inside the struct below would wait on the first forever
        let (job, queue) = {
            let s = self.shared.lock().unwrap();
            (s.job.clone(), s.queue.iter().map(|p| p.file_name().unwrap_or_default().to_string_lossy().into_owned()).collect())
        };
        settings::Model {
            onboard: self.onboard.clone(),
            tab: self.tab,
            job,
            queue,
            staged: self.staged.iter().map(|p| p.file_name().unwrap_or_default().to_string_lossy().into_owned()).collect(),
            subtitles: dictagram::subs::Style::from_name(&self.cfg.subtitles),
            file_langs: if self.tab != Tab::Files { Vec::new() } else {
                let have = sys::languages();
                let mut codes: Vec<&'static str> = download::PACKS.iter().flat_map(|p| p.0.trim_end_matches(".tzf").split('-')).filter(|c| have.iter().any(|h| h == c)).collect();
                codes.sort_unstable();
                codes.dedup();
                codes.into_iter().map(|c| (c, self.cfg.file_langs.split(',').any(|o| o == c))).collect()
            },
            formats: self.cfg.formats.clone(),
            shortcut: if self.capturing { "Press keys\u{2026}".into() } else { self.cfg.shortcut_name() },
            talk: self.cfg.talk_key.clone(),
            panel: self.cfg.panel.clone(),
            sounds: self.cfg.sounds,
            no_period: self.cfg.no_period,
            latin_digits: self.cfg.latin_digits,
            keep_ready: self.cfg.keep_ready,
            out_dir: self.cfg.out_dir.clone(),
            language: if self.cfg.lang.is_empty() { "Auto-Detect".into() } else { language_name(&self.cfg.lang).to_string() },
            language_note: if self.tab != Tab::Dictation || self.cfg.lang.is_empty() { "Auto-Detect picks it sentence by sentence".into() } else { format!("Only this is written  \u{b7}  model {}", crate::model_name(&self.cfg.lang)) },
            mixed: self.cfg.mixed,
            paragraphs: self.cfg.paragraphs,
            paste: self.cfg.paste,
            enter: self.cfg.enter,
            paste_note: self.cfg.paste_note,
            autostart: self.cfg.autostart,
            languages,
            mic: if self.cfg.mic.is_empty() { "System default".into() } else { self.cfg.mic.clone() },
            silence: crate::silence_name(self.cfg.auto_stop),
            packs,
            folder: models_dir().display().to_string(),
            space,
            keep_history: self.cfg.history,
            history: if self.tab == Tab::History { self.history.iter().rev().map(|e| (e.when.clone(), e.text.clone())).collect() } else { Vec::new() },
            query: self.query.clone(),
            status: self.status.clone(),
            hover: self.page_hover,
            flip: self.flip.map(|(i, t)| (i, (t.elapsed().as_secs_f32() / 0.18).min(1.0))),
            // seconds since the tab opened: the cards rise and the header dots move by it, then rest
            entered: self.entered.elapsed().as_secs_f32().min(2.4),
        }
    }

    /// Draws the settings window, but only while someone can see it.
    pub(crate) fn paint_page(&mut self) {
        if self.page_shown {
            self.render_page();
        }
    }

    pub(crate) fn render_page(&mut self) {
        let (w, h) = self.page_size;
        if w <= 0 || h <= 0 { return; }
        let model = self.model();
        let (pix, hits, full) = settings::draw(&mut self.painter, &model, w as u32, h as u32, self.s, self.scroll, self.glass);
        (self.page_hits, self.full) = (hits, full);
        x::get().paint(self.page, &pix);
    }

    fn animate(&self) {
        self.timers.set(6, 33);
    }

    fn wheel(&mut self, delta: i16) {
        let limit = (self.full - self.page_size.1 as f32).max(0.0);
        self.scroll = (self.scroll - delta as f32 / 120.0 * 70.0 * self.s).clamp(0.0, limit);
        self.animate();
        self.refresh();
    }

    fn hover_at(&mut self, at: Option<(f32, f32)>) {
        let item = at.and_then(|(x, y)| self.page_hits.iter().rev().find(|h| inside(h.0, x, y)).map(|h| h.1));
        if item != self.page_hover {
            self.page_hover = item;
            let d = x::get();
            let _ = d.conn.change_window_attributes(self.page, &ChangeWindowAttributesAux::new().cursor(cursor(item.is_some())));
            self.animate();
            self.refresh();
        }
    }

    /// Typing on the Languages page searches the list.
    fn type_char(&mut self, code: u32) {
        if code == 27 {
            return; // Escape is handled as a key press
        }
        if !matches!(self.tab, Tab::Languages | Tab::History) || self.capturing || self.onboard.is_some() {
            return;
        }
        match code {
            8 => {
                self.query.pop();
            }
            _ => match char::from_u32(code) {
                Some(c) if !c.is_control() && self.query.chars().count() < 24 => self.query.push(c),
                _ => return,
            },
        }
        self.scroll = 0.0;
        self.refresh();
    }

    fn toggle(&mut self, item: Item) {
        match item {
            Item::Mixed => self.cfg.mixed = !self.cfg.mixed,
            Item::Paragraphs => self.cfg.paragraphs = !self.cfg.paragraphs,
            Item::Paste => self.cfg.paste = !self.cfg.paste,
            Item::Enter => self.cfg.enter = !self.cfg.enter,
            Item::PasteNote => self.cfg.paste_note = !self.cfg.paste_note,
            Item::KeepHistory => self.cfg.history = !self.cfg.history,
            Item::Sounds => {
                self.cfg.sounds = !self.cfg.sounds;
                if self.cfg.sounds {
                    sys::tick(true); // let it be heard
                }
            }
            Item::NoPeriod => self.cfg.no_period = !self.cfg.no_period,
            Item::Digits => self.cfg.latin_digits = !self.cfg.latin_digits,
            Item::Autostart => {
                self.cfg.autostart = !self.cfg.autostart;
                sys::set_autostart(self.cfg.autostart);
            }
            _ => return,
        }
        self.flip = Some((item, Instant::now()));
        self.animate();
    }

    pub(crate) fn click_page(&mut self, x: f32, y: f32) {
        // later entries lie on top of earlier ones
        let Some(item) = self.page_hits.iter().rev().find(|h| inside(h.0, x, y)).map(|h| h.1) else { return };
        self.status.clear();
        // a click anywhere else gives up waiting for a new shortcut, and brings the old one back
        if self.capturing && item != Item::Shortcut {
            self.capturing = false;
            self.register();
        }
        match item {
            Item::Win(n) => {
                let d = x::get();
                match n {
                    0 => d.tell_wm(self.page, d.atom("WM_CHANGE_STATE"), [3, 0, 0, 0, 0]), // iconic
                    1 => d.tell_wm(self.page, d.atom("_NET_WM_STATE"), [2, d.atom("_NET_WM_STATE_MAXIMIZED_VERT"), d.atom("_NET_WM_STATE_MAXIMIZED_HORZ"), 1, 0]),
                    _ => self.close_page(),
                }
            }
            Item::Shortcut => {
                self.capturing = true;
                self.unregister();
            }
            Item::Language | Item::Mic | Item::Silence | Item::FileLangs => {
                // a second click on the row that opened the list closes it
                let toggled = self.menu_from == Some(item) && self.menu_closed.is_some_and(|t| t.elapsed() < Duration::from_millis(250));
                if !toggled {
                    let at = x::get().pointer();
                    let menu = match item {
                        Item::Mic => Menu::Mic,
                        Item::Silence => Menu::Silence,
                        Item::FileLangs => Menu::Files,
                        _ => Menu::Language,
                    };
                    self.open_menu(menu, at.0, at.1);
                    self.menu_from = Some(item);
                }
            }
            Item::Mixed | Item::Paragraphs | Item::Paste | Item::Enter | Item::Autostart | Item::KeepHistory | Item::Sounds | Item::NoPeriod | Item::Digits | Item::PasteNote => self.toggle(item),
            Item::TalkKey(name) => {
                self.cfg.talk_key = name.into();
                self.talk.code = sys::talk_code(name);
            }
            Item::PanelSize(name) => self.cfg.panel = name.into(),
            Item::KeepReady(seconds) => {
                self.cfg.keep_ready = seconds;
                crate::worker::KEEP_READY.store(seconds, Ordering::SeqCst);
                let _ = self.tx.send(crate::worker::Cmd::Wake);
            }
            Item::Reset => {
                if confirmed(settings::ARM_RESET) {
                    if self.cfg.autostart {
                        sys::set_autostart(false);
                    }
                    self.cfg = sys::Config::new();
                    self.register();
                    let _ = self.tx.send(crate::worker::Cmd::Wake);
                    self.status = "All settings are back to how they were installed.".into();
                }
            }
            Item::Web(address) => open(std::path::Path::new(address)),
            Item::DataFolder => open(&sys::data_dir()),
            Item::Forget(i) => {
                if i < self.history.len() {
                    self.history.remove(self.history.len() - 1 - i);
                    history::save(&self.history);
                }
            }
            Item::Export => self.dialog(Pick::History),
            Item::Unqueue(i) => {
                let mut s = self.shared.lock().unwrap();
                if i < s.queue.len() {
                    s.queue.remove(i);
                }
            }
            Item::Start => self.start_files(),
            Item::Unstage(i) => {
                if i < self.staged.len() {
                    self.staged.remove(i);
                }
            }
            Item::ClearStaged => self.staged.clear(),
            Item::OutHere => self.cfg.out_dir.clear(),
            Item::OutPick => self.dialog(Pick::Out),
            Item::Tab(t) => {
                (self.tab, self.scroll, self.entered) = (t, 0.0, Instant::now());
                self.query.clear();
                self.animate();
            }
            Item::Onboard(n) => self.first_run(n),
            Item::Pick(i) => {
                if let Some(o) = &mut self.onboard {
                    match o.picked.iter().position(|p| *p == i) {
                        Some(at) => _ = o.picked.remove(at),
                        None => o.picked.push(i),
                    }
                    // fetched in the order they are listed, the recommended first
                    let offered = &o.offered;
                    o.picked.sort_by_key(|p| offered.iter().position(|x| x == p).unwrap_or(usize::MAX));
                }
                self.refresh();
            }
            Item::Setup => {
                let keys = sys::keyboard_languages();
                let mut codes = keys.clone();
                if !codes.contains(&"en") {
                    codes.push("en");
                }
                codes.sort_by_key(|c| *c == "en");
                let files: Vec<&'static str> = download::PACKS.iter().map(|p| p.0).collect();
                self.status.clear();
                for f in settings::starter(&codes, &files) {
                    if let Some(i) = download::PACKS.iter().position(|p| p.0 == f) {
                        self.download(i);
                    }
                }
                self.refresh();
            }
            Item::Auto => self.set_language(String::new()),
            Item::Archive(code) => self.archive(code),
            Item::Select(code) => self.set_language(code.to_string()),
            Item::Stop => jobs::STOP.store(true, Ordering::SeqCst),
            Item::Subs(style) => {
                self.cfg.subtitles = style.name().into();
                self.cfg.save();
                self.refresh();
            }
            Item::Format(kind) => {
                let mut on: Vec<&str> = self.cfg.formats.split(',').filter(|c| !c.is_empty()).collect();
                match on.iter().position(|c| *c == kind) {
                    Some(i) if on.len() > 1 => drop(on.remove(i)),
                    Some(_) => {}
                    None => on.push(kind),
                }
                self.cfg.formats = on.join(",");
                self.cfg.save();
                self.refresh();
            }
            Item::Close => self.shared.lock().unwrap().job = None,
            Item::Copy => {
                let text = self.shared.lock().unwrap().job.as_ref().map(|j| j.text.clone()).unwrap_or_default();
                if sys::deliver(&text, false, false) {
                    self.status = "Copied to the clipboard.".into();
                }
            }
            Item::Folder => {
                let dir = self.shared.lock().unwrap().job.as_ref().map(|j| j.folder.clone());
                if let Some(d) = dir {
                    open(&d);
                }
            }
            Item::File => self.dialog(Pick::Open),
            Item::Words => open(&sys::words_file()),
            Item::Download(i) => self.download(i),
            Item::Pause(i) => downloads::pause(&self.board, download::PACKS[i].0),
            Item::Discard(i) => downloads::cancel(&self.board, download::PACKS[i].0),
            Item::CopyLink(i) => {
                let dir = models_dir();
                let mut links: Vec<String> = download::BASE.iter().filter(|f| !dir.join(f.0).exists()).map(|f| download::link(f.0)).collect();
                links.push(download::link(download::PACKS[i].0));
                if sys::deliver(&links.join("\n"), false, false) {
                    self.status = format!("Copied {} link(s). Download, then use Import a file.", links.len());
                }
            }
            Item::ModelsOpen => {
                let dir = models_dir();
                let _ = std::fs::create_dir_all(&dir);
                open(&dir);
            }
            Item::ModelsMove => self.dialog(Pick::Folder),
            Item::Import => self.dialog(Pick::Import),
            Item::Row(_) => {}
            Item::Expand(code) => {
                let mut open = settings::OPEN.lock().unwrap();
                *open = if *open == code { "" } else { code };
            }
            Item::Use(code, i) => {
                let _ = std::fs::write(models_dir().join(format!("{code}.use")), download::PACKS[i].0.trim_end_matches(".tzf"));
            }
            Item::Entry(i) => {
                if let Some(e) = self.history.iter().rev().nth(i)
                    && sys::deliver(&e.text, false, false)
                {
                    self.status = "Copied to the clipboard.".into();
                }
            }
            Item::ClearHistory => {
                if confirmed(settings::ARM_CLEAR) {
                    self.history.clear();
                    history::save(&self.history);
                }
            }
            Item::Remove(i) if settings::ARMED.compare_exchange(i, usize::MAX, std::sync::atomic::Ordering::Relaxed, std::sync::atomic::Ordering::Relaxed).is_err() => settings::ARMED.store(i, std::sync::atomic::Ordering::Relaxed),
            Item::Remove(i) => {
                let file = download::PACKS[i].0;
                if let Err(e) = std::fs::remove_file(models_dir().join(file)) {
                    self.status = format!("Could not remove {file}: {e}");
                }
                // a removed language cannot stay chosen
                if file.trim_end_matches(".tzf").split('-').any(|c| c == self.cfg.lang) && !sys::installed().contains(&self.cfg.lang) {
                    self.set_language(String::new());
                }
            }
        }
        self.cfg.save();
        self.refresh();
    }

    /// The buttons of the first run.
    fn first_run(&mut self, n: u8) {
        let Some(o) = &mut self.onboard else { return };
        let mut fetch = Vec::new();
        match n {
            0 => o.go(1),
            2 => {
                let dir = models_dir();
                fetch = o.picked.iter().copied().filter(|&i| !dir.join(download::PACKS[i].0).exists()).collect();
                o.go(if fetch.is_empty() { 3 } else { 2 });
            }
            4 => o.more = !o.more,
            6 => o.go(3),
            // done, or put off: the window becomes Settings
            _ => {
                self.onboard = None;
                (self.tab, self.entered) = (Tab::Languages, Instant::now());
                self.listed.replace(None);
            }
        }
        self.scroll = 0.0;
        for i in fetch {
            self.download(i);
        }
        self.animate();
        self.refresh();
    }

    /// Once everything chosen has arrived, the lesson starts by itself.
    fn first_run_advance(&mut self) {
        if let Some(o) = self.onboard.as_mut().filter(|o| o.step == 2) {
            let dir = models_dir();
            if o.picked.iter().all(|&i| dir.join(download::PACKS[i].0).exists()) {
                o.go(3);
                self.scroll = 0.0;
            }
        }
    }

    fn download(&mut self, i: usize) {
        let shared = self.shared.clone();
        let post = move || {
            crate::PAGE_NEWS.store(true, std::sync::atomic::Ordering::SeqCst);
            crate::news();
        };
        let pack = download::PACKS[i];
        let how = match sys::talk_label(&self.cfg.talk_key) {
            Some(key) => format!("Hold {key} and speak."),
            None => format!("Press {} and speak.", self.cfg.shortcut_name()),
        };
        downloads::start(&self.board, pack, post, move |result| {
            let what = pack.0.trim_end_matches(".tzf").split('-').map(language_name).collect::<Vec<_>>().join(" + ");
            match result {
                Ok(()) => shared.lock().unwrap().notice = Some(format!("{what} is ready. {how}")),
                Err(e) if e != download::STOPPED => shared.lock().unwrap().notice = Some(format!("Download stopped: {e}")),
                Err(_) => {}
            }
        });
    }

    /// A key pressed while the window has the keyboard.
    pub(crate) fn page_key(&mut self, code: u8, state: u16) {
        let map = x::get().keymap();
        let plain = map.sym(code, 0);
        if self.capturing {
            // Shift, Control, Alt, Super and friends on their own are not a shortcut yet
            if (0xffe1..=0xffee).contains(&plain) || plain == 0xfe03 {
                return;
            }
            if plain != keys::ESCAPE {
                let mods = state & (1 | 4 | 8 | 64);
                let Some(name) = keys::describe(mods, plain) else { return };
                self.cfg.shortcut = name;
                self.cfg.save();
            }
            self.capturing = false;
            self.register();
            self.refresh();
            return;
        }
        // Escape: clear the search, else close the window
        if plain == keys::ESCAPE {
            if self.menu_open {
                self.close_menu();
            } else if self.query.is_empty() {
                self.close_page();
            } else {
                self.query.clear();
                self.refresh();
            }
        } else if plain == 0xff08 {
            self.type_char(8);
        } else if state & (4 | 8 | 64) == 0 && let Some(c) = x::character(map.sym(code, usize::from(state & 1))) {
            self.type_char(c as u32);
        }
    }

    pub(crate) fn close_page(&mut self) {
        x::get().hide(self.page);
        self.page_shown = false;
        if self.capturing {
            self.capturing = false;
            self.register();
        }
        self.query.clear();
    }

    /// The wheel scrolls; a press where there is nothing to click moves or resizes the window.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn page_press(&mut self, button: u8, x: i32, y: i32, root_x: i32, root_y: i32, time: u32) {
        match button {
            4 => self.wheel(120),
            5 => self.wheel(-120),
            1 => {
                let (w, h) = self.page_size;
                let (l, r, t, b) = (x < 6, x >= w - 6, y < 6, y >= h - 6);
                // the directions of _NET_WM_MOVERESIZE
                let edge = match (t, b, l, r) {
                    (true, _, true, _) => Some(0), (true, _, _, true) => Some(2), (_, true, _, true) => Some(4), (_, true, true, _) => Some(6),
                    (true, ..) => Some(1), (_, _, _, true) => Some(3), (_, true, ..) => Some(5), (_, _, true, _) => Some(7),
                    _ => None,
                };
                let free = !self.page_hits.iter().any(|h| inside(h.0, x as f32, y as f32));
                if let Some(direction) = edge.or(free.then_some(8)) {
                    let d = x::get();
                    let _ = d.conn.ungrab_pointer(time);
                    d.tell_wm(self.page, d.atom("_NET_WM_MOVERESIZE"), [root_x as u32, root_y as u32, direction, 1, 1]);
                }
            }
            _ => {}
        }
    }

    pub(crate) fn animate_page(&mut self) {
        self.first_run_advance();
        self.paint_page();
        // long enough for the first run to melt away
        let done = Duration::from_millis(700);
        if !self.page_shown || (self.onboard.is_none() && !settings::moving() && self.entered.elapsed() > done && self.flip.is_none_or(|(_, t)| t.elapsed() > done)) {
            self.timers.kill(6);
        }
    }

    /// The window's own events, and files dragged onto it (XDND).
    pub(crate) fn page_event(&mut self, event: Event) {
        let d = x::get();
        match event {
            Event::MotionNotify(m) if m.event == self.page => self.hover_at(Some((m.event_x as f32, m.event_y as f32))),
            Event::LeaveNotify(m) if m.event == self.page => self.hover_at(None),
            Event::ConfigureNotify(c) if c.window == self.page => {
                let size = (c.width as i32, c.height as i32);
                if size != self.page_size {
                    self.page_size = size;
                    self.refresh();
                }
            }
            Event::MapNotify(m) if m.window == self.page => {
                self.page_shown = true;
                self.animate();
                self.refresh();
            }
            Event::UnmapNotify(m) if m.window == self.page => self.page_shown = false,
            // left for another app while waiting for a shortcut: keep the old one working
            Event::FocusOut(f) if f.event == self.page && self.capturing && f.mode == NotifyMode::NORMAL => {
                self.capturing = false;
                self.register();
                self.refresh();
            }
            Event::ClientMessage(m) if m.window == self.page => {
                let data = m.data.as_data32();
                if m.type_ == d.atom("WM_PROTOCOLS") && data[0] == d.atom("WM_DELETE_WINDOW") {
                    self.close_page();
                } else if m.type_ == d.atom("XdndPosition") {
                    let reply = ClientMessageEvent::new(32, data[0], d.atom("XdndStatus"), [self.page, 1, 0, 0, d.atom("XdndActionCopy")]);
                    let _ = d.conn.send_event(false, data[0], EventMask::NO_EVENT, reply);
                } else if m.type_ == d.atom("XdndDrop") {
                    let selection = d.atom("XdndSelection");
                    let _ = d.conn.change_property32(PropMode::REPLACE, self.page, d.atom("DICTAGRAM_DRAG"), AtomEnum::WINDOW, &[data[0]]);
                    let _ = d.conn.convert_selection(self.page, selection, d.atom("text/uri-list"), d.atom("DICTAGRAM_DROP"), data[2]);
                }
                d.flush();
            }
            Event::SelectionNotify(n) if n.requestor == self.page && n.property != 0 => {
                let read = |property, delete| d.conn.get_property(delete, self.page, property, AtomEnum::ANY, 0, 1 << 16).ok().and_then(|c| c.reply().ok());
                let list = read(n.property, true).map(|r| r.value).unwrap_or_default();
                if let Some(source) = read(d.atom("DICTAGRAM_DRAG"), true).and_then(|r| r.value32().and_then(|mut v| v.next())) {
                    let done = ClientMessageEvent::new(32, source, d.atom("XdndFinished"), [self.page, 1, d.atom("XdndActionCopy"), 0, 0]);
                    let _ = d.conn.send_event(false, source, EventMask::NO_EVENT, done);
                }
                self.stage(dropped(&list));
            }
            _ => {}
        }
    }
}

/// The local files in a text/uri-list.
fn dropped(list: &[u8]) -> Vec<std::path::PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    list.split(|&b| b == b'\r' || b == b'\n')
        .filter_map(|line| line.strip_prefix(b"file://"))
        .map(|rest| {
            // skip a host name, then undo the %xx escapes
            let path = &rest[rest.iter().position(|&b| b == b'/').unwrap_or(0)..];
            let mut out = Vec::with_capacity(path.len());
            let mut i = 0;
            while i < path.len() {
                let hex = (path[i] == b'%').then(|| path.get(i + 1..i + 3)).flatten()
                    .and_then(|h| u8::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok());
                out.push(hex.unwrap_or(path[i]));
                i += if hex.is_some() { 3 } else { 1 };
            }
            std::ffi::OsString::from_vec(out).into()
        })
        .collect()
}

/// The arrow, or the hand over things that can be clicked.
fn cursor(hand: bool) -> u32 {
    static CURSORS: std::sync::OnceLock<[u32; 2]> = std::sync::OnceLock::new();
    CURSORS.get_or_init(|| {
        let d = x::get();
        let make = |glyph: u16| {
            let (Ok(font), Ok(cursor)) = (d.conn.generate_id(), d.conn.generate_id()) else { return 0 };
            let _ = d.conn.open_font(font, b"cursor");
            let _ = d.conn.create_glyph_cursor(cursor, font, font, glyph, glyph + 1, 0, 0, 0, 0xffff, 0xffff, 0xffff);
            let _ = d.conn.close_font(font);
            cursor
        };
        [make(68), make(60)] // left_ptr, hand2
    })[usize::from(hand)]
}

fn open(path: &std::path::Path) {
    if let Ok(mut child) = std::process::Command::new("xdg-open").arg(path).spawn() {
        std::thread::spawn(move || child.wait());
    }
}

/// The first click on something that cannot be undone arms it; the second does it.
fn confirmed(code: usize) -> bool {
    use std::sync::atomic::Ordering::Relaxed;
    if settings::ARMED.compare_exchange(code, usize::MAX, Relaxed, Relaxed).is_ok() {
        return true;
    }
    settings::ARMED.store(code, Relaxed);
    false
}

#[cfg(test)]
mod tests {
    #[test]
    fn dropped_files_are_unescaped() {
        let list = b"file:///tmp/a%20b.mp3\r\nfile://host/tmp/%C3%A4.wav\r\nhttp://x/y\r\n";
        let want: Vec<std::path::PathBuf> = vec!["/tmp/a b.mp3".into(), "/tmp/\u{e4}.wav".into()];
        assert_eq!(super::dropped(list), want);
    }
}
