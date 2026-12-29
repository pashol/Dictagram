//! Timed words to subtitle cues (SRT, WebVTT) and synced lyrics (LRC).
use tinyasr::Word;

#[derive(Clone, Copy, PartialEq, Default, Debug)]
pub enum Style {
    /// Films and YouTube: one line of about 42 characters at a time.
    #[default]
    Standard,
    /// One short line, for vertical video.
    Short,
    /// One word at a time.
    Words,
}

pub const STYLES: [Style; 3] = [Style::Standard, Style::Short, Style::Words];

impl Style {
    pub fn name(self) -> &'static str {
        match self { Style::Standard => "standard", Style::Short => "short", Style::Words => "words" }
    }
    pub fn from_name(name: &str) -> Style {
        STYLES.into_iter().find(|s| s.name() == name).unwrap_or_default()
    }
    /// (longest cue in seconds, shortest, the pause that always ends one)
    fn times(self) -> (f32, f32, f32) {
        match self { Style::Standard => (7.0, 1.0, 0.8), Style::Short => (3.0, 0.6, 0.5), Style::Words => (1.0, 0.2, 0.5) }
    }
    /// Columns in a cue, which is always one line. Chinese, Japanese and Korean read slower per column.
    fn columns(self, wide: bool) -> usize {
        match (self, wide) { (Style::Standard, false) => 42, (Style::Standard, true) => 32, (Style::Short, false) => 18, (Style::Short, true) => 20, (Style::Words, _) => 0 }
    }
}

pub struct Cue {
    pub start: f32,
    pub end: f32,
    pub lines: Vec<String>,
}

impl Cue {
    pub fn text(&self) -> String {
        self.lines.concat()
    }
}

/// Written without spaces between words: Thai, Lao, Burmese, Khmer, kana and Chinese characters.
fn spaceless(c: char) -> bool {
    matches!(c, '\u{0E00}'..='\u{0EFF}' | '\u{1000}'..='\u{109F}' | '\u{1780}'..='\u{17FF}' | '\u{3040}'..='\u{30FF}' | '\u{3400}'..='\u{4DBF}' | '\u{4E00}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}' | '\u{20000}'..='\u{3FFFF}')
}

/// Columns on screen: two for East Asian letters, none for the marks that sit on a letter.
fn width(text: &str) -> usize {
    text.chars()
        .map(|c| match c {
            '\u{0300}'..='\u{036F}' | '\u{0591}'..='\u{05C7}' | '\u{064B}'..='\u{065F}' | '\u{0670}' | '\u{06D6}'..='\u{06ED}' | '\u{0E31}' | '\u{0E34}'..='\u{0E3A}' | '\u{0E47}'..='\u{0E4E}' | '\u{0EB1}' | '\u{0EB4}'..='\u{0EBC}' | '\u{0EC8}'..='\u{0ECE}' | '\u{17B7}'..='\u{17BD}' | '\u{17C9}'..='\u{17D3}' | '\u{200B}'..='\u{200F}' => 0,
            '\u{1100}'..='\u{115F}' | '\u{2E80}'..='\u{A4CF}' | '\u{AC00}'..='\u{D7A3}' | '\u{F900}'..='\u{FAFF}' | '\u{FE30}'..='\u{FE4F}' | '\u{FF00}'..='\u{FF60}' | '\u{20000}'..='\u{3FFFF}' => 2,
            _ => 1,
        })
        .sum()
}

/// Where words end, from the system's ICU dictionaries. Byte offsets, without the 0.
fn boundaries(text: &str) -> Option<Vec<usize>> {
    use std::ffi::c_void;
    type Open = unsafe extern "C" fn(i32, *const u8, *const u16, i32, *mut i32) -> *mut c_void;
    type Next = unsafe extern "C" fn(*mut c_void) -> i32;
    type Close = unsafe extern "C" fn(*mut c_void);
    static ICU: std::sync::OnceLock<Option<(Open, Next, Close)>> = std::sync::OnceLock::new();
    let (open, next, close) = (*ICU.get_or_init(|| {
        // the library and its functions carry the ICU version in their names
        (60..120).rev().find_map(|v| unsafe {
            let library = std::ffi::CString::new(format!("libicuuc.so.{v}")).ok()?;
            let handle = libc::dlopen(library.as_ptr(), libc::RTLD_NOW);
            if handle.is_null() {
                return None;
            }
            let find = |name: &str| {
                let name = std::ffi::CString::new(format!("{name}_{v}")).ok()?;
                let f = libc::dlsym(handle, name.as_ptr());
                (!f.is_null()).then_some(f)
            };
            // SAFETY: these are ICU's C functions with exactly these signatures.
            Some((
                std::mem::transmute::<*mut c_void, Open>(find("ubrk_open")?),
                std::mem::transmute::<*mut c_void, Next>(find("ubrk_next")?),
                std::mem::transmute::<*mut c_void, Close>(find("ubrk_close")?),
            ))
        })
    }))?;
    let (mut wide, mut byte_of) = (Vec::new(), Vec::new());
    for (b, c) in text.char_indices() {
        let mut pair = [0u16; 2];
        for &u in c.encode_utf16(&mut pair).iter() {
            wide.push(u);
            byte_of.push(b);
        }
    }
    byte_of.push(text.len());
    let mut status = 0;
    // 1: word boundaries
    let it = unsafe { open(1, c"".as_ptr().cast(), wide.as_ptr(), wide.len() as i32, &mut status) };
    if it.is_null() || status > 0 {
        return None;
    }
    let mut out = Vec::new();
    loop {
        let at = unsafe { next(it) };
        if at < 0 {
            break;
        }
        out.push(byte_of[at as usize]);
    }
    unsafe { close(it) };
    Some(out)
}

/// Cuts text written without spaces into words, punctuation and Japanese particles staying on
/// the word they belong to.
fn pieces(text: &str) -> Vec<(usize, usize)> {
    let ends = boundaries(text).unwrap_or_else(|| text.char_indices().skip(1).filter(|(_, c)| width(c.encode_utf8(&mut [0; 4])) > 0).map(|x| x.0).chain([text.len()]).collect());
    let (mut out, mut opened, mut from): (Vec<(usize, usize)>, Option<usize>, usize) = (Vec::new(), None, 0);
    for to in ends {
        let piece = &text[from..to];
        let particle = piece.chars().count() <= 2 && piece.chars().all(|c| matches!(c, '\u{3041}'..='\u{309F}'));
        let punctuation = !piece.chars().any(|c| c.is_alphanumeric() || spaceless(c));
        if piece.chars().all(|c| "([{«“‘「『《（【¿¡".contains(c)) {
            opened.get_or_insert(from);
        } else if (particle || punctuation) && opened.is_none() && !out.is_empty() {
            out.last_mut().unwrap().1 = to;
        } else {
            out.push((opened.take().unwrap_or(from), to));
        }
        from = to;
    }
    if let Some(a) = opened {
        out.push((a, text.len()));
    }
    out
}

/// A word with its punctuation, which a cut never separates.
struct Unit {
    text: String,
    start: f32,
    end: f32,
    /// No space before it.
    join: bool,
    /// A real pause came before it.
    pause: bool,
}

/// What the recogniser wrote without a space between, with a time for every letter.
struct Run {
    text: String,
    at: Vec<(usize, f32, f32)>,
    join: bool,
    pause: bool,
}

fn units(words: &[Word]) -> Vec<Unit> {
    let mut runs: Vec<Run> = Vec::new();
    let mut broke = false;
    for w in words {
        let (pause, text) = (w.text.starts_with('\n'), w.text.trim());
        if text.is_empty() {
            broke |= pause;
            continue;
        }
        let pause = pause || std::mem::take(&mut broke);
        if !w.join || pause || runs.is_empty() {
            runs.push(Run { text: String::new(), at: Vec::new(), join: w.join && !pause, pause });
        }
        let run = runs.last_mut().unwrap();
        let (n, lasts) = (text.chars().count() as f32, w.end - w.start);
        for (i, c) in text.chars().enumerate() {
            run.at.push((run.text.len(), w.start + lasts * i as f32 / n, w.start + lasts * (i + 1) as f32 / n));
            run.text.push(c);
        }
    }
    let east = |c: Option<char>| c.is_some_and(|c| spaceless(c) && c >= '\u{3040}' || "。、！？".contains(c));
    let mut out: Vec<Unit> = Vec::new();
    for r in runs {
        let cuts = if r.text.chars().any(spaceless) { pieces(&r.text) } else { vec![(0, r.text.len())] };
        for (i, (a, b)) in cuts.into_iter().enumerate() {
            let first = r.at.partition_point(|x| x.0 < a);
            let last = r.at.partition_point(|x| x.0 < b) - 1;
            let text = r.text[a..b].to_string();
            // two stretches of Chinese or Japanese need no space between them either
            let join = i > 0 || r.join || (east(out.last().and_then(|u| u.text.chars().last())) && east(text.chars().next()));
            out.push(Unit { start: r.at[first].1, end: r.at[last].2, join, pause: r.pause && i == 0, text });
        }
    }
    out
}

fn text(units: &[Unit]) -> String {
    let mut s = String::new();
    for u in units {
        if !s.is_empty() && !u.join {
            s.push(' ');
        }
        s.push_str(&u.text);
    }
    s
}

fn length(units: &[Unit]) -> usize {
    units.iter().enumerate().map(|(i, u)| width(&u.text) + usize::from(i > 0 && !u.join)).sum()
}

/// Mostly East Asian letters.
fn wide(units: &[Unit]) -> bool {
    let (mut wide, mut all) = (0, 0);
    for c in units.iter().flat_map(|u| u.text.chars()).filter(|c| c.is_alphabetic()) {
        all += 1;
        wide += usize::from(width(c.encode_utf8(&mut [0; 4])) == 2);
    }
    wide * 2 > all
}

/// Words that lean on the next one, so a cue or line should not end with them.
const LEANS: &[&str] = &[
    "و", "که", "به", "از", "در", "با", "تا", "یک", "في", "من", "على", "إلى", "أن", "the", "a", "an", "of", "to", "and", "in", "for", "with", "or",
    "der", "die", "das", "und", "zu", "von", "mit", "le", "la", "les", "de", "des", "du", "et", "à", "el", "los", "las", "y", "un", "una", "il", "di", "e", "o", "em", "um", "uma",
    "и", "в", "на", "с", "к", "по", "не", "ve", "bir", "het", "een", "en", "van",
];

fn comma(word: &str) -> bool {
    word.ends_with([',', '،', '؛', ';', ':', '，', '、', '：', '；', '՝', '፣', '၊'])
}

/// A sentence too long for one cue becomes as few as fit, as even as they can be, so no word is
/// left alone: gladly after a comma, not after a word that leans on the next one.
fn split<'a>(units: &'a [Unit], style: Style, out: &mut Vec<&'a [Unit]>) {
    let most = style.columns(wide(units));
    let longest = style.times().0;
    let m = most as i64;
    // for the first i words: the cheapest way to cue them, and where its last cue starts
    let mut best = vec![(0i64, 0usize); units.len() + 1];
    for i in 1..=units.len() {
        let before = &units[i - 1].text;
        let mut end = 0;
        if i < units.len() {
            if comma(before) {
                end -= m * m / 4;
            }
            if LEANS.contains(&before.to_lowercase().as_str()) {
                end += m * m / 4;
            }
        }
        best[i].0 = i64::MAX;
        for j in (0..i).rev() {
            let len = length(&units[j..i]);
            if j + 1 < i && (len > most || units[i - 1].end - units[j].start > longest) {
                break;
            }
            let brief = (j > 0 || i < units.len()) && units[i - 1].end - units[j].start < 0.7;
            let slack = m - len as i64;
            // one cue more costs more than any unevenness
            let cost = best[j].0 + 1000 * (m * m + 1) + slack * slack + end + if brief { m * m } else { 0 };
            if cost < best[i].0 {
                best[i] = (cost, j);
            }
        }
    }
    let mut cuts = Vec::new();
    let mut i = units.len();
    while i > 0 {
        cuts.push(best[i].1..i);
        i = best[i].1;
    }
    out.extend(cuts.into_iter().rev().map(|r| &units[r]));
}

fn ends(word: &str) -> bool {
    let word = word.trim_end_matches(['"', '\'', '”', '’', '»', ')', ']', '」', '』', '）']);
    let greek = word.chars().any(|c| matches!(c, '\u{0370}'..='\u{03FF}'));
    word.ends_with(['.', '?', '!', '…', '؟', '۔', '。', '？', '！', '।', '॥', '։', '።', '፧', '။', '។']) || greek && word.ends_with([';', '\u{037E}'])
}

/// Sentences and pauses end a cue; a long sentence is shared evenly, so no word is left alone.
pub fn cues(words: &[Word], style: Style) -> Vec<Cue> {
    let units = units(words);
    let (_, shortest, gap) = style.times();
    let (mut parts, mut from) = (Vec::new(), 0);
    for i in 1..=units.len() {
        if i == units.len() || units[i].pause || units[i].start - units[i - 1].end >= gap || ends(&units[i - 1].text) {
            split(&units[from..i], style, &mut parts);
            from = i;
        }
    }
    let mut out: Vec<Cue> = parts
        .into_iter()
        .map(|p| {
            let (start, said, line) = (p[0].start, p[p.len() - 1].end, text(p));
            // about 17 letters a second to read it, staying at most 1.5 s after the voice
            let read = if style == Style::Words { 0.0 } else { (start + width(&line) as f32 / 17.0).min(said + 1.5) };
            Cue { start, end: (said + 0.3).max(start + shortest).max(read), lines: vec![line] }
        })
        .collect();
    for i in 1..out.len() {
        let next = out[i].start;
        let c = &mut out[i - 1];
        // never overlap, and do not blink over a tiny gap
        if c.end > next || next - c.end < 0.2 {
            c.end = next.max(c.start + 0.05);
        }
    }
    out
}

/// Players lay a line out left to right unless told otherwise, which throws the full stop of a
/// Persian, Arabic, Urdu or Hebrew line to the wrong end.
fn directed(line: &str) -> String {
    let right = |c: char| matches!(c, '\u{0590}'..='\u{08FF}' | '\u{FB1D}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFC}');
    let letters: Vec<char> = line.chars().filter(|c| c.is_alphabetic()).collect();
    let count = letters.iter().filter(|&&c| right(c)).count();
    // it starts that way, or enough of it is (a sentence that opens with an English name)
    if letters.first().is_some_and(|&c| right(c)) || count > 0 && count * 5 >= letters.len() * 2 {
        format!("\u{202B}{line}\u{202C}")
    } else {
        line.into()
    }
}
fn stamp(t: f32, comma: char) -> String {
    let ms = (t.max(0.0) as f64 * 1000.0).round() as u64;
    format!("{:02}:{:02}:{:02}{comma}{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
}

fn block(c: &Cue, comma: char) -> String {
    let lines: Vec<String> = c.lines.iter().map(|l| directed(l)).collect();
    format!("{} --> {}\n{}\n\n", stamp(c.start, comma), stamp(c.end, comma), lines.join("\n"))
}

pub fn srt(cues: &[Cue]) -> String {
    cues.iter().enumerate().map(|(i, c)| format!("{}\n{}", i + 1, block(c, ','))).collect()
}

pub fn vtt(cues: &[Cue]) -> String {
    format!("WEBVTT\n\n{}", cues.iter().map(|c| block(c, '.')).collect::<String>())
}

pub fn lrc(cues: &[Cue]) -> String {
    cues.iter()
        .map(|c| {
            let cs = (c.start.max(0.0) * 100.0) as u64;
            format!("[{:02}:{:02}.{:02}]{}\n", cs / 6000, cs / 100 % 60, cs % 100, c.text())
        })
        .collect()
}

pub fn json(cues: &[Cue]) -> String {
    let quoted = |t: &str| {
        let body: String = t.chars().map(|c| match c {
            '"' | '\\' => format!("\\{c}"),
            c if c < ' ' => format!("\\u{:04x}", c as u32),
            c => c.to_string(),
        }).collect();
        format!("\"{body}\"")
    };
    let rows: Vec<String> = cues.iter().map(|c| format!("  {{\"start\": {:.3}, \"end\": {:.3}, \"text\": {}}}", c.start, c.end, quoted(&c.text()))).collect();
    format!("[\n{}\n]\n", rows.join(",\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(sentence: &str) -> Vec<Word> {
        sentence.split(' ').enumerate().map(|(i, t)| Word { text: t.into(), start: i as f32 * 0.4, end: i as f32 * 0.4 + 0.3, join: false }).collect()
    }

    #[test]
    fn long_sentences_are_shared_evenly_and_never_overlap() {
        let words = said("This report is based on the leaked documents and concerns the border dispute in which one side demands the lines that held before the war of 1967.");
        for style in STYLES {
            let cues = cues(&words, style);
            assert!(cues.windows(2).all(|p| p[0].end <= p[1].start + 1e-3 && p[0].start < p[0].end));
            let all: Vec<String> = cues.iter().flat_map(|c| c.lines.clone()).collect();
            assert_eq!(all.join(" "), crate::asr::join(&words), "no word lost or moved");
            match style {
                Style::Standard => assert!(cues.iter().all(|c| c.lines.len() == 1 && (12..=42).contains(&c.lines[0].chars().count()))),
                Style::Short => assert!(cues.iter().all(|c| c.lines.len() == 1 && c.lines[0].chars().count() <= 18)),
                Style::Words => assert_eq!(cues.len(), words.len()),
            }
        }
    }

    #[test]
    fn persian_lines_read_right_to_left_and_punctuation_stays_on_its_word() {
        let mut words = said("این یک آزمایش است");
        words.push(Word { text: ".".into(), start: 1.6, end: 1.6, join: true });
        let cues = cues(&words, Style::Words);
        assert_eq!(cues.len(), 4);
        assert_eq!(cues[3].lines, ["است."]);
        assert!(srt(&cues).contains("\u{202B}است.\u{202C}"));
        assert!(vtt(&cues).starts_with("WEBVTT\n\n00:00:00.000 --> "));
    }

    fn one(text: &str, seconds: f32) -> Vec<Word> {
        vec![Word { text: text.into(), start: 0.0, end: seconds, join: false }]
    }

    #[test]
    fn a_paragraph_mark_never_glues_two_sentences() {
        let word = |t: &str, at: f32, join: bool| Word { text: t.into(), start: at, end: at + 0.3, join };
        let words = [word("Ken.", 0.0, false), word("\n\n", 0.4, true), word("Moving", 0.4, true), word("on.", 0.8, false)];
        let lines: Vec<String> = cues(&words, Style::Standard).iter().map(Cue::text).collect();
        assert_eq!(lines, ["Ken.", "Moving on."]);
    }

    #[test]
    fn scripts_without_spaces_are_cut_between_words() {
        let japanese = "今日はとてもいい天気ですから、みんなで公園へ散歩に行って、おいしいお弁当を食べながらゆっくり話をしましょう。";
        let chinese = "今天天气非常好我们打算一起去公园散步然后在湖边吃午饭顺便聊一聊最近发生的事情大家都很期待";
        let thai = "วันนี้อากาศดีมากเราจะไปเดินเล่นที่สวนสาธารณะและกินข้าวกลางวันด้วยกันกับเพื่อนหลายคนที่ไม่ได้เจอกันนาน";
        for sentence in [japanese, chinese, thai] {
            let cues = cues(&one(sentence, 12.0), Style::Standard);
            assert!(cues.len() >= 2, "{sentence}");
            assert_eq!(cues.iter().map(Cue::text).collect::<String>(), sentence, "nothing lost, no space added");
            for line in cues.iter().flat_map(|c| &c.lines) {
                assert!(width(line) <= 44, "{line}");
                assert!(!line.starts_with(['、', '。', 'は', 'を']), "{line}");
            }
            assert!(cues.windows(2).all(|p| p[0].end <= p[1].start + 1e-3));
        }
        assert!(boundaries("ภาษาไทยง่าย").is_some_and(|b| b.len() >= 3), "Windows ICU is used");
    }

    #[test]
    fn chinese_given_one_character_at_a_time_is_put_back_together() {
        let words: Vec<Word> = "我喜欢学习中文。".chars().enumerate().map(|(i, c)| Word { text: c.into(), start: i as f32 * 0.3, end: i as f32 * 0.3 + 0.2, join: i > 0 }).collect();
        let cues = cues(&words, Style::Words);
        assert!(cues.len() < 7, "words, not single characters");
        assert_eq!(cues.iter().map(Cue::text).collect::<String>(), "我喜欢学习中文。");
    }

    #[test]
    fn sentence_ends_and_direction_in_other_scripts() {
        for said_twice in ["Բարև ձեզ։ Ինչպես եք", "नमस्ते दोस्तो। आप कैसे हैं", "مرحبا بكم؟ كيف حالكم"] {
            assert_eq!(cues(&said(said_twice), Style::Standard).len(), 2, "{said_twice}");
        }
        assert!(directed("GitHub رو باز کن").starts_with('\u{202B}'));
        assert!(directed("שלום לכולם").starts_with('\u{202B}'));
        assert_eq!(directed("We met in تهران yesterday evening"), "We met in تهران yesterday evening");
    }
}
