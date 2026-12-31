//! Settings, clipboard, auto-paste, start at login.
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use x11rb::protocol::xproto::ConnectionExt as _;

use crate::x;

#[derive(Clone)]
pub struct Config {
    /// Press to start, again to finish: such as "ctrl+shift+space".
    pub shortcut: String,
    /// Empty: detect automatically.
    pub lang: String,
    pub mixed: bool,
    pub paragraphs: bool,
    pub paste: bool,
    pub enter: bool,
    /// Say how to get the words back when they may not have landed.
    pub paste_note: bool,
    pub autostart: bool,
    /// Seconds of silence that end hands-free dictation; 0 keeps listening.
    pub auto_stop: u32,
    /// Microphone by name; empty: the system default.
    pub mic: String,
    /// Keep dictated text on this PC, so none is lost.
    pub history: bool,
    /// Subtitle style for files: standard, short or words.
    pub subtitles: String,
    pub file_langs: String,
    /// Languages put away: never picked unless chosen by hand.
    pub archived: String,
    pub formats: String,
    /// The key held to talk: rctrl, ralt or off.
    pub talk_key: String,
    /// Size of the dictation panel: small, normal or large.
    pub panel: String,
    /// A soft tick when listening starts and ends.
    pub sounds: bool,
    /// Leave out the full stop at the end of what is pasted.
    pub no_period: bool,
    /// Write numbers as 0-9 whatever the language.
    pub latin_digits: bool,
    /// Seconds the models stay in memory when unused; 0 keeps them.
    pub keep_ready: u32,
    /// Folder for subtitles; empty: next to each file.
    pub out_dir: String,
}

pub fn data_dir() -> PathBuf {
    let d = dictagram::config_dir();
    let _ = std::fs::create_dir_all(&d);
    d
}

impl Config {
    /// As installed: Right Ctrl and Ctrl+Shift+Space.
    pub fn new() -> Config {
        Config { shortcut: "ctrl+shift+space".into(), lang: String::new(), mixed: true, paragraphs: true, paste: true, enter: false, paste_note: true, autostart: false, auto_stop: 0, mic: String::new(), history: true, subtitles: String::new(), file_langs: String::new(), archived: String::new(), formats: "srt".into(), talk_key: "rctrl".into(), panel: "normal".into(), sounds: false, no_period: false, latin_digits: false, keep_ready: 30, out_dir: String::new() }
    }

    pub fn load() -> Config {
        Config::parse(&std::fs::read_to_string(data_dir().join("settings.txt")).unwrap_or_default())
    }

    fn parse(text: &str) -> Config {
        let mut c = Config::new();
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            match k {
                // one that would swallow typing (Shift + a letter, once accepted) is not taken over
                "shortcut" if crate::keys::parse(v).is_some_and(|(mods, sym)| crate::keys::describe(mods, sym).is_some()) => c.shortcut = v.to_string(),
                "lang" => c.lang = v.to_string(),
                "mixed" => c.mixed = v == "true",
                "paragraphs" => c.paragraphs = v == "true",
                "paste" => c.paste = v == "true",
                "enter" => c.enter = v == "true",
                "paste_note" => c.paste_note = v == "true",
                "autostart" => c.autostart = v == "true",
                "auto_stop" => c.auto_stop = v.parse().unwrap_or(0),
                "mic" => c.mic = v.to_string(),
                "history" => c.history = v == "true",
                "subtitles" => c.subtitles = v.to_string(),
                "file_langs" => c.file_langs = v.to_string(),
                "archived" => c.archived = v.to_string(),
                "formats" => c.formats = v.to_string(),
                "talk_key" => c.talk_key = v.to_string(),
                "panel" => c.panel = v.to_string(),
                "sounds" => c.sounds = v == "true",
                "no_period" => c.no_period = v == "true",
                "latin_digits" => c.latin_digits = v == "true",
                "keep_ready" => c.keep_ready = v.parse().unwrap_or(c.keep_ready),
                "out_dir" => c.out_dir = v.to_string(),
                _ => {}
            }
        }
        c
    }

    fn text(&self) -> String {
        let c = self;
        format!(
            "shortcut={}\nlang={}\nmixed={}\nparagraphs={}\npaste={}\nenter={}\nautostart={}\nauto_stop={}\nmic={}\nhistory={}\nsubtitles={}\narchived={}\nfile_langs={}\nformats={}\ntalk_key={}\npanel={}\nsounds={}\nno_period={}\nlatin_digits={}\nkeep_ready={}\npaste_note={}\nout_dir={}\n",
            c.shortcut, c.lang, c.mixed, c.paragraphs, c.paste, c.enter, c.autostart, c.auto_stop, c.mic, c.history, c.subtitles, c.archived, c.file_langs, c.formats, c.talk_key, c.panel, c.sounds, c.no_period, c.latin_digits, c.keep_ready, c.paste_note, c.out_dir
        )
    }

    pub fn save(&self) {
        let _ = std::fs::write(data_dir().join("settings.txt"), self.text());
    }

    pub fn panel_scale(&self) -> f32 {
        match self.panel.as_str() {
            "small" => 0.85,
            "large" => 1.2,
            _ => 1.0,
        }
    }

    pub fn shortcut_name(&self) -> String {
        let capital = |p: &str| {
            let mut c = p.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        };
        self.shortcut.split('+').map(capital).collect::<Vec<_>>().join(" + ")
    }
}

const WORDS_HELP: &str = "# Dictagram: my words
# One name or term per line: recognition leans toward it (Evilenor, Dictagram, ...).
# Or  heard = written  : whenever the left side comes out, the right side is written instead.
# Lines starting with # are ignored. Saved changes apply to the next dictation.
#
# Examples (remove the # to use them):
# پرزنتیشن = presentation
# آپدیت = update
# گیت هاب = GitHub
";

pub fn words_file() -> PathBuf {
    let f = data_dir().join("words.txt");
    if !f.exists() {
        let _ = std::fs::write(&f, WORDS_HELP);
    }
    f
}

/// Custom names and jargon, and "heard = written" pairs, from words.txt.
pub fn phrases() -> (Vec<String>, dictagram::asr::Rules) {
    let text = std::fs::read_to_string(data_dir().join("words.txt")).unwrap_or_default();
    let (mut words, mut rules) = (Vec::new(), Vec::new());
    for line in text.trim_start_matches('\u{feff}').lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        match line.split_once('=') {
            Some((heard, written)) => rules.extend(dictagram::asr::rule(heard, written)),
            None => words.push(line.to_string()),
        }
    }
    (words, rules)
}

/// X11 clipboards live in the program that filled them, so this one is kept for good.
fn set_clipboard(text: &str) -> bool {
    static CLIPBOARD: Mutex<Option<arboard::Clipboard>> = Mutex::new(None);
    let mut held = CLIPBOARD.lock().unwrap();
    if held.is_none() {
        *held = arboard::Clipboard::new().ok();
    }
    held.as_mut().is_some_and(|c| c.set_text(text).is_ok())
}

/// Terminals take Ctrl+V for something else: they paste with Shift as well.
fn is_terminal(class: &str) -> bool {
    class.split_whitespace().any(|n| n.ends_with("terminal") || ["kitty", "alacritty", "xterm", "konsole", "tilix", "terminator", "urxvt", "st-256color", "wezterm", "ghostty", "foot"].contains(&n) || n == "org.wezfurlong.wezterm" || n == "com.mitchellh.ghostty")
}

/// True when `window` is not where the words were meant to go: `target` is another program's,
/// or gone. 0: no window was meant in particular.
pub fn strayed(target: u32, window: u32, pid: impl Fn(u32) -> Option<u32>) -> bool {
    target != 0 && target != window && pid(target).is_none_or(|p| pid(window) != Some(p))
}

/// While keys of our own making are on their way, they must not count as typed by the user.
static OURS_UNTIL: Mutex<Option<Instant>> = Mutex::new(None);

pub fn own_keys() -> bool {
    OURS_UNTIL.lock().unwrap().is_some_and(|t| Instant::now() < t)
}

/// Puts the text on the clipboard and, if asked, types Ctrl+V into the window that has the focus.
pub fn deliver(text: &str, paste: bool, enter: bool) -> bool {
    if !set_clipboard(text) {
        return false;
    }
    if paste {
        let d = x::get();
        let keys = d.keymap();
        let shift = is_terminal(&d.class_of(d.active()));
        let (Some(control), Some(v)) = (keys.code(0xffe3), keys.code('v' as u32)) else { return false };
        *OURS_UNTIL.lock().unwrap() = Some(Instant::now() + Duration::from_millis(400));
        // keys of the shortcut that are still held would turn Ctrl+V into something else
        for code in [37, 105, 50, 62, 64, 108, 133, 134] {
            if d.is_down(code) {
                d.fake_key(code, false);
            }
        }
        std::thread::sleep(Duration::from_millis(30));
        d.fake_key(control, true);
        if shift {
            d.fake_key(50, true);
        }
        d.fake_key(v, true);
        d.fake_key(v, false);
        if shift {
            d.fake_key(50, false);
        }
        d.fake_key(control, false);
        if enter {
            std::thread::sleep(Duration::from_millis(120));
            if let Some(ret) = keys.code(0xff0d) {
                d.fake_key(ret, true);
                d.fake_key(ret, false);
            }
        }
    }
    true
}

static BUSY: AtomicUsize = AtomicUsize::new(0);

/// While one of these is alive the screen stays on and no screen saver starts.
pub struct Awake;

impl Default for Awake {
    fn default() -> Awake {
        BUSY.fetch_add(1, SeqCst);
        keeper().unpark();
        Awake
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        BUSY.fetch_sub(1, SeqCst);
        keeper().unpark();
    }
}

fn keeper() -> &'static std::thread::Thread {
    static KEEPER: OnceLock<std::thread::JoinHandle<()>> = OnceLock::new();
    KEEPER.get_or_init(|| std::thread::spawn(|| {
        loop {
            if BUSY.load(SeqCst) == 0 {
                std::thread::park();
            } else if let Ok(d) = x::open() {
                // the screen saver's and the display's idle clocks start over
                let _ = d.conn.force_screen_saver(x11rb::protocol::xproto::ScreenSaver::RESET);
                d.flush();
                std::thread::park_timeout(Duration::from_secs(30));
            } else {
                std::thread::park();
            }
        }
    })).thread()
}

fn autostart_file() -> PathBuf {
    let config = dictagram::config_dir();
    config.parent().unwrap_or(&config).join("autostart").join("dictagram.desktop")
}

pub fn set_autostart(on: bool) {
    let file = autostart_file();
    if !on {
        let _ = std::fs::remove_file(file);
        return;
    }
    let exe = std::env::current_exe().unwrap_or_default();
    let entry = format!("[Desktop Entry]\nType=Application\nName=Dictagram\nComment=Offline voice typing\nExec=\"{}\"\nIcon=dictagram\nX-GNOME-Autostart-enabled=true\n", exe.display());
    let _ = std::fs::create_dir_all(file.parent().unwrap_or(&file));
    let _ = std::fs::write(file, entry);
}

/// Writes the startup entry again when the switch is on: the program may have moved, or the entry been cleared.
pub fn heal_autostart(wanted: bool) {
    if wanted {
        set_autostart(true);
    }
}

static PASTED: Mutex<Option<u32>> = Mutex::new(None);

/// True when the last paste went into `window` and nothing was typed or clicked since.
pub fn follows_on(window: u32) -> bool {
    *PASTED.lock().unwrap() == Some(window)
}

pub fn pasted(window: u32) {
    *PASTED.lock().unwrap() = Some(window);
}

/// A real key or click: the caret may have moved.
pub fn touched() {
    *PASTED.lock().unwrap() = None;
}

/// What the chosen talk key is called; None when holding a key is switched off.
pub fn talk_label(name: &str) -> Option<&'static str> {
    match name {
        "ralt" => Some("Right Alt"),
        "off" => None,
        _ => Some("Right Ctrl"),
    }
}

pub fn talk_code(name: &str) -> u8 {
    match name {
        "ralt" => 108,
        "off" => 0,
        _ => 105,
    }
}

/// A soft two-note tick: rising when listening starts, falling when it ends.
pub fn tick(start: bool) {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(data_dir);
    let file = dir.join(if start { "dictagram-start.wav" } else { "dictagram-end.wav" });
    let (first, second) = if start { (587.0, 880.0) } else { (880.0, 587.0) };
    if file.exists() || std::fs::write(&file, chime(first, second)).is_ok() {
        std::thread::spawn(move || std::process::Command::new("paplay").arg(file).status());
    }
}

fn chime(first: f32, second: f32) -> Vec<u8> {
    const RATE: u32 = 22_050;
    let half = RATE as usize * 45 / 1000;
    let data: Vec<u8> = (0..half * 2)
        .flat_map(|i| {
            let note = if i < half { first } else { second };
            let soft = ((i % half) as f32 / half as f32 * std::f32::consts::PI).sin().powi(2);
            let x = (i as f32 / RATE as f32 * note * std::f32::consts::TAU).sin() * soft * 0.16;
            ((x * i16::MAX as f32) as i16).to_le_bytes()
        })
        .collect();
    let mut wav = Vec::with_capacity(44 + data.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    // 16 bytes: PCM mono, the rate, bytes a second, 2-byte blocks of 16 bits
    for v in [16u32, 0x0001_0001, RATE, RATE * 2, 0x0010_0002] {
        wav.extend_from_slice(&v.to_le_bytes());
    }
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(data.len() as u32).to_le_bytes());
    wav.extend_from_slice(&data);
    wav
}

/// Private memory of this process, in MB.
pub fn private_mb() -> usize {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    status.lines().find_map(|l| l.strip_prefix("RssAnon:")).and_then(|v| v.split_whitespace().next()?.parse::<usize>().ok()).unwrap_or(0) / 1024
}

/// Hands memory that is no longer in use back to the system.
pub fn trim_memory() {
    // SAFETY: malloc_trim has no preconditions.
    unsafe { libc::malloc_trim(0) };
}

/// The languages a keyboard layout or locale stands for.
fn languages_of(code: &str) -> &'static [&'static str] {
    match code {
        "us" | "gb" | "en" => &["en"],
        "ch" => &["de", "fr"],
        "de" | "at" => &["de"],
        "fr" | "be" => &["fr"],
        "es" | "latam" => &["es"],
        "it" => &["it"],
        "pt" | "br" => &["pt"],
        "ir" | "fa" => &["fa"],
        "tr" => &["tr"],
        "az" => &["az"],
        "ru" => &["ru"],
        "ua" | "uk" => &["uk"],
        "ara" | "ar" => &["ar"],
        "nl" => &["nl"],
        "pl" => &["pl"],
        "se" | "sv" => &["sv"],
        "no" | "nb" => &["no"],
        "dk" | "da" => &["da"],
        "fi" => &["fi"],
        "cz" | "cs" => &["cs"],
        "sk" => &["sk"],
        "hu" => &["hu"],
        "gr" | "el" => &["el"],
        "il" | "he" => &["he"],
        "cn" | "zh" => &["zh"],
        "jp" | "ja" => &["ja"],
        "kr" | "ko" => &["ko"],
        "in" | "hi" => &["hi"],
        "ro" => &["ro"],
        "bg" => &["bg"],
        "rs" | "sr" => &["sr"],
        "hr" => &["hr"],
        _ => &[],
    }
}

/// The locale's language first, then those of the keyboard layouts.
pub fn keyboard_languages() -> Vec<&'static str> {
    static FOUND: OnceLock<Vec<&'static str>> = OnceLock::new();
    FOUND.get_or_init(|| {
        let locale = std::env::var("LC_ALL").or_else(|_| std::env::var("LANG")).unwrap_or_default();
        let layouts = std::process::Command::new("setxkbmap").arg("-query").output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
        let layouts = layouts.lines().find_map(|l| l.strip_prefix("layout:")).unwrap_or_default().trim();
        let mut out = Vec::new();
        for code in [locale.split(['_', '.']).next().unwrap_or_default()].into_iter().chain(layouts.split(',')) {
            for lang in languages_of(code) {
                if !out.contains(lang) {
                    out.push(lang);
                }
            }
        }
        out
    }).clone()
}

/// Every language of the installed packs: the ones you have a keyboard for first.
pub fn installed() -> Vec<String> {
    let mut all: Vec<String> = std::fs::read_dir(dictagram::models_dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| Some(e.file_name().to_str()?.strip_suffix(".tzf")?.to_string()))
        .flat_map(|n| n.split('-').map(String::from).collect::<Vec<_>>())
        .collect();
    all.sort();
    all.dedup();
    let keys = keyboard_languages();
    // the English layout is usually only the default one, so your other keyboards lead
    all.sort_by_key(|c| if c == "en" { 50 } else { keys.iter().position(|k| *k == c.as_str()).unwrap_or(99) });
    all
}

/// Installed languages, without the Russian and Ukrainian that ride along in the English pack
/// unless this PC has a keyboard for them.
impl Config {
    pub fn parked(&self, code: &str) -> bool {
        self.archived.split(',').any(|c| c == code)
    }

    /// Installed languages that may be picked without being asked for.
    pub fn active(&self) -> Vec<String> {
        let all = languages();
        let on: Vec<String> = all.iter().filter(|c| !self.parked(c)).cloned().collect();
        if on.is_empty() { all } else { on }
    }

    /// The active ones, and the one chosen by hand even if it is archived.
    pub fn usable(&self) -> Vec<String> {
        let mut list = self.active();
        if !self.lang.is_empty() && !list.contains(&self.lang) {
            list.push(self.lang.clone());
        }
        list
    }
}

pub fn languages() -> Vec<String> {
    let keys = keyboard_languages();
    installed().into_iter().filter(|c| !matches!(c.as_str(), "ru" | "uk") || keys.contains(&c.as_str())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_survive_a_round_trip() {
        let mut c = Config::new();
        (c.shortcut, c.lang, c.enter) = ("alt+f9".into(), "de".into(), true);
        let back = Config::parse(&c.text());
        assert_eq!(back.text(), c.text());
        assert_eq!(back.shortcut_name(), "Alt + F9");
    }

    #[test]
    fn a_saved_shift_shortcut_is_dropped() {
        assert_eq!(Config::parse("shortcut=shift+a").shortcut, "ctrl+shift+space");
        assert_eq!(Config::parse("shortcut=alt+f9").shortcut, "alt+f9");
    }

    #[test]
    fn words_never_go_to_another_program() {
        // windows 1 and 2 are one program's, 3 another's, 9 is gone
        let pid = |w: u32| match w { 1 | 2 => Some(10), 3 => Some(30), _ => None };
        assert!(!strayed(0, 3, pid), "no particular window was meant");
        assert!(!strayed(1, 1, pid) && !strayed(1, 2, pid) && !strayed(8, 8, pid));
        assert!(strayed(1, 3, pid) && strayed(9, 3, pid) && strayed(1, 8, pid));
    }

    #[test]
    fn terminals_are_recognised() {
        assert!(is_terminal("xfce4-terminal xfce4-terminal"));
        assert!(is_terminal("kitty kitty"));
        assert!(!is_terminal("navigator firefox"));
        assert!(!is_terminal("mousepad mousepad"));
    }
}
