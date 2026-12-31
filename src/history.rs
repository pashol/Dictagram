//! What was dictated, newest last, kept in one small file on this PC so no text is ever lost.
use std::path::PathBuf;

use crate::sys::data_dir;

const KEEP: usize = 300;

#[derive(Clone)]
pub struct Entry {
    /// "12-27 14:05", local time.
    pub when: String,
    pub text: String,
}

fn file() -> PathBuf {
    data_dir().join("history.tsv")
}

pub fn load() -> Vec<Entry> {
    std::fs::read_to_string(file())
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split_once('\t'))
        .map(|(when, text)| Entry { when: when.into(), text: unescape(text) })
        .collect()
}

pub fn save(list: &[Entry]) {
    let text: String = list.iter().map(|e| format!("{}\t{}\n", e.when, escape(&e.text))).collect();
    let _ = replace(&file(), &text);
}

/// Written beside and then swapped in, so a power cut leaves the old list rather than half of one.
fn replace(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let new = path.with_extension("new");
    let mut out = std::fs::File::create(&new)?;
    out.write_all(text.as_bytes())?;
    out.sync_all()?;
    std::fs::rename(new, path)
}

pub fn add(list: &mut Vec<Entry>, text: &str) {
    list.push(Entry { when: now(), text: text.into() });
    let extra = list.len().saturating_sub(KEEP);
    list.drain(..extra);
    save(list);
}

/// "12-27 14:05", local time.
fn now() -> String {
    let seconds = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()) as libc::time_t;
    // SAFETY: both pointers are valid for the call; localtime_r keeps none of them.
    let mut t: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&seconds, &mut t) };
    format!("{:02}-{:02} {:02}:{:02}", t.tm_mon + 1, t.tm_mday, t.tm_hour, t.tm_min)
}

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\n', "\\n").replace('\r', "").replace('\t', " ")
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('n') => out.push('\n'),
                Some(other) => out.push(other),
                None => {}
            },
            c => out.push(c),
        }
    }
    out
}
