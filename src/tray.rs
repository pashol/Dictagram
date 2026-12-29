//! The tray icon (StatusNotifierItem) and its menu.
use dictagram::asr::language_name;
use ksni::blocking::TrayMethods;
use ksni::menu::{CheckmarkItem, StandardItem, SubMenu};
use ksni::{Icon, MenuItem};

use crate::{App, Ev, post, sys};

#[derive(Clone, PartialEq, Default)]
pub struct State {
    /// Empty: detect automatically.
    pub lang: String,
    pub languages: Vec<String>,
    pub history: bool,
}

pub struct Tray {
    state: State,
}

pub type Handle = (ksni::blocking::Handle<Tray>, State);

fn item(label: &str, id: u32) -> MenuItem<Tray> {
    StandardItem { label: label.into(), activate: Box::new(move |_| post(Ev::Choose(id))), ..Default::default() }.into()
}

fn check(label: &str, checked: bool, id: u32) -> MenuItem<Tray> {
    CheckmarkItem { label: label.into(), checked, activate: Box::new(move |_| post(Ev::Choose(id))), ..Default::default() }.into()
}

impl ksni::Tray for Tray {
    fn id(&self) -> String {
        "dictagram".into()
    }

    fn title(&self) -> String {
        "Dictagram".into()
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        [22, 32, 48].into_iter().map(|side| {
            let pix = crate::mark::draw(side);
            let data = pix.pixels().iter().flat_map(|p| {
                let c = p.demultiply();
                [c.alpha(), c.red(), c.green(), c.blue()]
            }).collect();
            Icon { width: side as i32, height: side as i32, data }
        }).collect()
    }

    fn activate(&mut self, _: i32, _: i32) {
        post(Ev::ShowPage);
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let mut list = vec![item("Start dictation", 1), item("Transcribe audio file\u{2026}", 2)];
        if self.state.history {
            list.push(item("Copy last dictation", 6));
        }
        list.push(MenuItem::Separator);
        let mut languages = vec![check("Auto-Detect", self.state.lang.is_empty(), 100)];
        // the numbers are positions in sys::languages(), as in the floating menu
        languages.extend(self.state.languages.iter().enumerate().map(|(i, code)| check(language_name(code), *code == self.state.lang, 101 + i as u32)));
        list.push(SubMenu { label: "Language".into(), submenu: languages, ..Default::default() }.into());
        list.extend([item("Settings", 3), item("Quit Dictagram", 4)]);
        list
    }
}

/// None when the desktop has no tray to take the icon.
pub fn spawn(state: State) -> Option<Handle> {
    Tray { state: state.clone() }.spawn().ok().map(|h| (h, state))
}

impl App {
    pub(crate) fn tray_state(&self) -> State {
        State { lang: self.cfg.lang.clone(), languages: sys::languages(), history: !self.history.is_empty() }
    }

    /// Redraws the tray menu when what it lists has changed.
    pub(crate) fn sync_tray(&mut self) {
        let now = self.tray_state();
        if let Some((handle, shown)) = &mut self.tray && *shown != now {
            *shown = now.clone();
            handle.update(|t| t.state = now);
        }
    }
}
