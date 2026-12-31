//! Models, language detection, live text and the accurate pass. No network, nothing written to disk.
//! Speech is handled one sentence at a time, each with its own language. Where you speak a language
//! not written in Latin letters (Persian), its model also tells languages apart: it writes that
//! language in its own script and English in Latin letters, far surer than guessing by ear.
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

use tinyasr::{DEFAULT_BEAM, DEFAULT_CONTEXT_SCORE, Event, Models, Options, Session, Transcription, Word, lid};

pub const RATE: usize = 16_000;
/// tinylid answers at these amounts of speech (ms) and after pauses, as Telegram's dictation does.
const SWITCH: f32 = 0.8;
/// tinylid this sure is believed without asking the script.
const SURE: f32 = 0.9;
/// A hole this long (s) between two words may be speech the first ear could not write.
/// Seconds without a word that are worth a second reading.
const LOST: f32 = 2.5;
const HOLE: f32 = 0.7;

const NAMES: &str = "af:Afrikaans am:Amharic ar:Arabic as:Assamese az:Azerbaijani ba:Bashkir be:Belarusian bg:Bulgarian bn:Bengali \
bs:Bosnian cs:Czech da:Danish de:German el:Greek en:English es:Spanish et:Estonian fa:Persian fi:Finnish fr:French \
gu:Gujarati he:Hebrew hi:Hindi hr:Croatian hu:Hungarian hy:Armenian id:Indonesian is:Icelandic it:Italian ja:Japanese \
ka:Georgian kk:Kazakh km:Khmer kn:Kannada ko:Korean ku:Kurdish ky:Kyrgyz lo:Lao lt:Lithuanian lv:Latvian mk:Macedonian \
ml:Malayalam mn:Mongolian mr:Marathi ms:Malay my:Burmese nl:Dutch no:Norwegian or:Odia pa:Punjabi pl:Polish pt:Portuguese \
ro:Romanian ru:Russian si:Sinhala sk:Slovak sl:Slovenian sq:Albanian sr:Serbian sv:Swedish ta:Tamil te:Telugu tg:Tajik \
th:Thai tk:Turkmen tr:Turkish tt:Tatar uk:Ukrainian ur:Urdu uz:Uzbek vi:Vietnamese yue:Cantonese zh:Chinese";

pub fn language_name(code: &str) -> &str {
    NAMES.split_whitespace().find_map(|p| p.split_once(':').filter(|(c, _)| *c == code).map(|x| x.1)).unwrap_or(code)
}

/// Each language in its own words, for people who look for it that way.
const NATIVE: &str = "af:Afrikaans|am:አማርኛ|ar:العربية|as:অসমীয়া|az:Azərbaycanca|ba:Башҡортса|be:Беларуская|bg:Български|bn:বাংলা|bs:Bosanski|cs:Čeština|da:Dansk|de:Deutsch|el:Ελληνικά|en:English|es:Español|et:Eesti|fa:فارسی|fi:Suomi|fr:Français|gu:ગુજરાતી|he:עברית|hi:हिन्दी|hr:Hrvatski|hu:Magyar|hy:Հայերեն|id:Bahasa Indonesia|is:Íslenska|it:Italiano|ja:日本語|ka:ქართული|kk:Қазақша|km:ខ្មែរ|kn:ಕನ್ನಡ|ko:한국어|ku:Kurdî|ky:Кыргызча|lo:ລາວ|lt:Lietuvių|lv:Latviešu|mk:Македонски|ml:മലയാളം|mn:Монгол|mr:मराठी|ms:Bahasa Melayu|my:မြန်မာ|nl:Nederlands|no:Norsk|or:ଓଡ଼ିଆ|pa:ਪੰਜਾਬੀ|pl:Polski|pt:Português|ro:Română|ru:Русский|si:සිංහල|sk:Slovenčina|sl:Slovenščina|sq:Shqip|sr:Српски|sv:Svenska|ta:தமிழ்|te:తెలుగు|tg:Тоҷикӣ|th:ไทย|tk:Türkmençe|tr:Türkçe|tt:Татарча|uk:Українська|ur:اردو|uz:Oʻzbekcha|vi:Tiếng Việt|yue:粵語|zh:中文";

pub fn native_name(code: &str) -> &str {
    NATIVE.split('|').find_map(|p| p.split_once(':').filter(|(c, _)| *c == code).map(|x| x.1)).unwrap_or(code)
}

/// Written in Latin letters. Every other language's model writes English speech in Latin letters
/// and its own language in its own script.
pub fn latin_script(lang: &str) -> bool {
    "af az bs cs da de en es et fi fr hr hu id is it ku lt lv ms nl no pl pt ro sk sl sq sv sw tk tl tr uz vi".split(' ').any(|l| l == lang)
}

/// The share of plain Latin letters among all letters, and how many letters there are.
fn latin_share<'a>(words: impl IntoIterator<Item = &'a str>) -> Option<(f32, usize)> {
    let (mut latin, mut all) = (0usize, 0usize);
    for c in words.into_iter().flat_map(str::chars).filter(|c| c.is_alphabetic()) {
        all += 1;
        latin += c.is_ascii_alphabetic() as usize;
    }
    (all > 0).then(|| (latin as f32 / all as f32, all))
}

fn letters(words: &[Word]) -> usize {
    words.iter().flat_map(|w| w.text.chars()).filter(|c| c.is_alphanumeric()).count()
}

/// Your own "heard = written" pairs.
pub type Rules = Vec<(Vec<String>, String)>;

/// A word as rules compare it: no case, punctuation, joiners or Arabic/Persian letter variants.
fn plain(word: &str) -> String {
    word.chars()
        .filter(|c| c.is_alphanumeric())
        .map(|c| match c { 'ي' => 'ی', 'ك' => 'ک', c => c })
        .flat_map(char::to_lowercase)
        .collect()
}

pub fn rule(heard: &str, written: &str) -> Option<(Vec<String>, String)> {
    let heard: Vec<String> = heard.split_whitespace().map(plain).filter(|w| !w.is_empty()).collect();
    (!heard.is_empty() && !written.trim().is_empty()).then(|| (heard, written.trim().to_string()))
}

/// Rewrites runs of words the rules name, keeping the punctuation around them.
fn replaced<T: Clone>(items: Vec<T>, rules: &Rules, text: impl Fn(&T) -> &str, put: impl Fn(&mut T, String, &T)) -> Vec<T> {
    if rules.is_empty() {
        return items;
    }
    let keys: Vec<String> = items.iter().map(|w| plain(text(w))).collect();
    let (mut out, mut i) = (Vec::with_capacity(items.len()), 0);
    while i < items.len() {
        // the longest rule that fits here wins
        let hit = rules.iter().filter(|(h, _)| keys.get(i..i + h.len()).is_some_and(|k| k == h.as_slice())).max_by_key(|(h, _)| h.len());
        let Some((heard, written)) = hit else {
            out.push(items[i].clone());
            i += 1;
            continue;
        };
        let last = &items[i + heard.len() - 1];
        let (head, tail) = (text(&items[i]), text(last));
        let lead = &head[..head.len() - head.trim_start_matches(|c: char| !c.is_alphanumeric()).len()];
        let trail = &tail[tail.trim_end_matches(|c: char| !c.is_alphanumeric()).len()..];
        let mut word = items[i].clone();
        put(&mut word, format!("{lead}{written}{trail}"), last);
        out.push(word);
        i += heard.len();
    }
    out
}

fn replaced_words(words: Vec<Word>, rules: &Rules) -> Vec<Word> {
    replaced(words, rules, |w| &w.text, |w, text, last| (w.text, w.end) = (text, last.end))
}

fn min_confidence(speech_ms: usize) -> f32 {
    match speech_ms {
        0..1000 => 2.0,
        1000..2000 => 0.85,
        2000..5000 => 0.75,
        5000..10000 => 0.6,
        _ => 0.5,
    }
}

pub fn join<'a>(words: impl IntoIterator<Item = &'a Word>) -> String {
    let mut s = String::new();
    for w in words {
        if !s.is_empty() && !w.join && !w.text.starts_with('\n') && !s.ends_with('\n') {
            s.push(' ');
        }
        s.push_str(&w.text);
    }
    s
}

pub struct Engine {
    dir: PathBuf,
    lid: lid::Model,
    loaded: HashMap<PathBuf, Rc<Models>>,
    /// Languages automatic detection may answer with; empty means every installed one.
    pub only: Vec<String>,
    threads: usize,
    /// Your own names and jargon: the decoder is biased toward them.
    pub phrases: Vec<String>,
    pub rules: Rules,
    /// Second ear for mixed speech.
    pub mixed: bool,
    /// Long text is split into paragraphs.
    paragraphs: bool,
    /// The accurate pass failed somewhere and the live words were kept: worth telling the person.
    pub missed: bool,
    /// The last language not written in Latin letters.
    home: String,
}

/// The model files in a folder, by name.
fn packs_in(dir: &std::path::Path) -> Vec<(String, PathBuf)> {
    let Ok(dir) = std::fs::read_dir(dir) else { return Vec::new() };
    dir.flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "tzf"))
        .filter_map(|p| Some((p.file_stem()?.to_str()?.to_string(), p)))
        .collect()
}

/// The installed model that writes this language: the one picked in Settings, else the best
/// (measured on FLEURS recordings).
pub fn pack_for(dir: &std::path::Path, lang: &str) -> Option<PathBuf> {
    let preferred: &[&str] = match lang {
        "en" => &["en-ru-uk", "en-es-it-pt", "en-fa"],
        "fa" => &["fa", "en-fa"],
        "bn" => &["bn"],
        _ => &[],
    };
    let packs = packs_in(dir);
    if let Ok(c) = std::fs::read_to_string(dir.join(format!("{lang}.use")))
        && let Some(x) = packs.iter().find(|(n, _)| n == c.trim())
    {
        return Some(x.1.clone());
    }
    preferred
        .iter()
        .find_map(|p| packs.iter().find(|(n, _)| n == p))
        .or_else(|| packs.iter().filter(|(n, _)| n.split('-').any(|c| c == lang)).min_by_key(|(n, _)| n.len()))
        .map(|x| x.1.clone())
}

impl Engine {
    pub fn open(dir: PathBuf) -> Result<Engine, String> {
        let read = |n: &str| std::fs::read(dir.join(n)).map_err(|e| format!("{n}: {e}"));
        let vad = read("silero_vad.onnx")?;
        let mut lid = lid::Model::from_bytes(&read("tinylid.bin")?).map_err(|e| format!("tinylid.bin: {e}"))?;
        lid.set_vad(&vad).map_err(|e| format!("silero_vad.onnx: {e}"))?;
        let threads = std::thread::available_parallelism().map_or(4, |n| (n.get() / 2).clamp(1, 4));
        lid.set_threads(threads);
        Ok(Engine { dir, lid, loaded: HashMap::new(), only: Vec::new(), threads, phrases: Vec::new(), rules: Vec::new(), mixed: true, paragraphs: true, missed: false, home: "fa".into() })
    }

    pub fn set_paragraphs(&mut self, on: bool) {
        if self.paragraphs != on {
            self.paragraphs = on;
            self.loaded.clear(); // a running dictation keeps its own hold on the old one
        }
    }

    fn packs(&self) -> Vec<(String, PathBuf)> {
        packs_in(&self.dir)
    }

    /// Every language of the installed packs.
    pub fn langs(&self) -> Vec<String> {
        let mut all: Vec<String> = self.packs().iter().flat_map(|(n, _)| n.split('-').map(String::from).collect::<Vec<_>>()).collect();
        all.sort();
        all.dedup();
        all
    }

    pub fn pack(&self, lang: &str) -> Option<PathBuf> {
        pack_for(&self.dir, lang)
    }

    fn chosen(&self, lang: &str) -> Result<PathBuf, String> {
        self.pack(lang).ok_or_else(|| format!("No model for {}", language_name(lang)))
    }

    /// The model the live pass listens with. In automatic mode your own language is also the judge of
    /// the others, which the bilingual model cannot be (it writes nothing for them), so its one-language
    /// sibling shows the live text; your choice still writes the final words.
    fn live(&mut self, lang: &str, forced: bool) -> Result<Rc<Models>, String> {
        let mut path = self.chosen(lang)?;
        if !forced && !latin_script(lang) && path.file_stem().is_some_and(|n| n == "en-fa")
            && let Some((_, p)) = self.packs().into_iter().find(|(n, _)| n == lang)
        {
            path = p;
        }
        self.load(path)
    }

    fn load(&mut self, path: PathBuf) -> Result<Rc<Models>, String> {
        if let Some(m) = self.loaded.get(&path) {
            return Ok(m.clone());
        }
        let mut m = Models::load_file(&path, self.dir.join("silero_vad.onnx")).map_err(|_| {
            let name = path.file_stem().unwrap_or_default().to_string_lossy();
            format!("The model {name} is damaged. Remove it under Languages and download it again.")
        })?;
        m.set_threads(self.threads);
        // optional: splits long text into paragraphs, as Telegram does
        let para = self.dir.join("tinypar.tpar");
        if self.paragraphs && para.exists() {
            let _ = m.set_para_file(Some(&para));
        }
        let m = Rc::new(m); // freed with the engine, once it has been idle
        self.loaded.insert(path, m.clone());
        Ok(m)
    }

    fn speech_ms(&self, audio: &[f32]) -> usize {
        self.lid.speech(&audio[..audio.len().min(RATE * 60)]).map_or(0, |s| s.len() / (RATE / 1000))
    }

    fn allowed(&self) -> Vec<String> {
        let mut all = self.langs();
        if !self.only.is_empty() {
            all.retain(|l| self.only.contains(l));
        }
        all
    }

    /// Where automatic mode starts when your own language cannot judge: see [`opening`].
    fn opening(&self, last: &str) -> Option<String> {
        opening(&self.allowed(), &self.only, last).or_else(|| self.langs().first().cloned())
    }

    fn detect_among(&self, audio: &[f32], langs: &[&str]) -> Option<(String, f32)> {
        self.lid.detect(&audio[..audio.len().min(RATE * 60)], langs)
    }

    fn detect(&self, audio: &[f32]) -> Option<(String, f32)> {
        let all = self.allowed();
        self.detect_among(audio, &all.iter().map(String::as_str).collect::<Vec<_>>())
    }

    /// The language that tells others apart by its script: yours, if not written in Latin letters.
    pub fn judge(&self) -> Option<String> {
        let allowed = self.allowed();
        let ok = |l: &&String| !latin_script(l) && allowed.contains(l);
        Some(&self.home).filter(ok).or_else(|| allowed.iter().find(ok)).cloned()
    }

    /// The Latin-script language this most sounds like; English when tinylid has no view.
    fn latin_language(&self, audio: &[f32]) -> Option<String> {
        let allowed = self.allowed();
        let c: Vec<&str> = allowed.iter().map(String::as_str).filter(|l| latin_script(l)).collect();
        let fallback = c.iter().find(|l| **l == "en").or(c.first())?;
        match self.detect_among(audio, &c) {
            // an ear half sure of Turkish or Azerbaijani knows better than a blind "English"
            Some((l, p)) if p >= 0.35 && c.len() > 1 => Some(l),
            _ => Some(fallback.to_string()),
        }
    }

    /// The most accurate pass in one language: full context, beam search.
    fn words(&mut self, audio: &[f32], lang: &str) -> Result<Vec<Word>, String> {
        let chosen = self.chosen(lang)?;
        let mut best = self.read(audio, lang, chosen.clone())?;
        // next to nothing for real speech in your own language: your other models of it may hear it
        if !latin_script(lang) && letters(&best) * 180 < self.speech_ms(audio) {
            for (name, path) in self.packs() {
                if path != chosen && name.split('-').any(|c| c == lang) {
                    let other = self.read(audio, lang, path)?;
                    if letters(&other) > letters(&best) {
                        best = other;
                    }
                }
            }
        }
        Ok(best)
    }

    /// Read by the one-language model of your own language, the one that tells others apart.
    fn judged(&mut self, audio: &[f32], lang: &str) -> Result<Vec<Word>, String> {
        let path = match self.packs().into_iter().find(|(n, _)| n == lang) {
            Some((_, path)) => path,
            None => self.chosen(lang)?,
        };
        self.read(audio, lang, path)
    }

    fn read(&mut self, audio: &[f32], lang: &str, pack: PathBuf) -> Result<Vec<Word>, String> {
        let m = self.load(pack)?;
        let mut t = Transcription::new(&m, lang, DEFAULT_BEAM)?;
        let phrases: Vec<&str> = self.phrases.iter().map(String::as_str).collect();
        t.set_context_phrases(&phrases, DEFAULT_CONTEXT_SCORE);
        t.push(audio);
        t.push(&[0.0; RATE * 2 / 5]); // silence, so the last word is not cut off
        t.finish();
        Ok(t.flatten().collect())
    }

    fn hear(&self, audio: &[f32]) -> Option<(String, f32)> {
        if self.only.len() != 1 {
            return self.detect(audio);
        }
        let all = self.langs();
        self.detect_among(audio, &all.iter().map(String::as_str).collect::<Vec<_>>())
    }

    /// Clearly another language than the locked one.
    pub fn foreign(&self, audio: &[f32], lang: &str) -> bool {
        let sure = if audio.len() < RATE * 5 / 4 { 0.9 } else { 0.8 };
        audio.len() >= RATE / 2 && self.hear(audio).is_some_and(|(l, p)| l != lang && p >= sure)
    }

    /// A first guess at the language of a whole recording, for its sentences to start from.
    pub fn guess(&self, audio: &[f32]) -> Result<String, String> {
        if let Some((lang, p)) = self.detect(audio)
            && p >= 0.6
        {
            return Ok(lang);
        }
        self.judge().or_else(|| self.allowed().first().cloned()).ok_or_else(|| "No language model installed".into())
    }

    /// Where to cut a recording: at its pauses, into stretches short enough for one accurate pass.
    pub fn segments(&self, audio: &[f32]) -> Vec<(usize, usize)> {
        self.stretches(audio, false)
    }

    /// `segments` that, with `by_language`, also cuts where the language changes.
    pub fn stretches(&self, audio: &[f32], by_language: bool) -> Vec<(usize, usize)> {
        const LONGEST: usize = RATE * 20;
        let ranges = self.lid.speech_ranges(audio).unwrap_or_else(|| vec![(0, audio.len())]);
        let mut joined: Vec<(usize, usize)> = Vec::new();
        let mut before: Option<String> = None;
        for (s, e) in ranges {
            let now = (by_language && e - s >= RATE * 5 / 4).then(|| self.hear(&audio[s..e])).flatten().filter(|x| x.1 >= 0.7).map(|x| x.0);
            let changed = now.is_some() && before.is_some() && now != before;
            if now.is_some() { before = now.clone(); }
            match joined.last_mut() {
                // a breath inside a sentence, or a few words too short to judge on their own
                Some(last) if !changed && e - last.0 <= LONGEST && (s.saturating_sub(last.1) < RATE * 6 / 10 || (last.1 - last.0 < RATE * 3 && s.saturating_sub(last.1) < RATE * 3 / 2)) => last.1 = e,
                _ => {
                    before = now; // after a pause, start over
                    joined.push((s, e));
                }
            }
        }
        // Speech with no pause stays whole: a cut inside it makes the model miss the seconds that
        // follow, and the engine splits long audio itself, at sentence ends and with context.
        joined
    }

    /// Speech in milliseconds, counted no further than `enough`: the detector's cost grows with the audio.
    fn speech_upto(&self, audio: &[f32], enough: usize) -> usize {
        let mut ms = 0;
        for block in audio.chunks(RATE * 4) {
            ms += self.speech_ms(block);
            if ms >= enough {
                break;
            }
        }
        ms
    }

    /// Which language a finished stretch is in, with its words.
    fn choose(&mut self, audio: &[f32], hint: &str, ms: usize) -> Result<(String, Vec<Word>), String> {
        let judge = self.judge();
        if let Some((l, p)) = self.detect(audio) {
            // sure of itself, or a language the script cannot tell apart better
            let third = judge.as_ref().is_none_or(|j| l != *j && l != "en");
            if p >= SURE || (third && p >= min_confidence(ms).min(0.6)) {
                let words = self.words(audio, &l)?;
                return Ok((l, words));
            }
        }
        let Some(judge) = judge else {
            return Ok((hint.into(), self.words(audio, hint)?));
        };
        let own = self.words(audio, &judge)?;
        if latin_share(own.iter().map(|w| w.text.as_str())).is_some_and(|(share, _)| share < 0.5) {
            return Ok((judge, own));
        }
        // Latin letters, or nothing at all: not the judge's language
        let Some(other) = self.latin_language(audio) else { return Ok((judge, own)) };
        let words = self.words(audio, &other)?;
        Ok(if words.is_empty() && !own.is_empty() { (judge, own) } else { (other, words) })
    }

    /// One finished sentence: decides its language (unless `forced`, or `sure` from the live pass),
    /// writes it, fills holes with the second ear and applies your rules.
    pub fn sentence(&mut self, audio: &[f32], hint: &str, forced: bool, sure: bool) -> Result<(String, Vec<Word>), String> {
        let ms = self.speech_ms(audio);
        if ms == 0 {
            return Ok((hint.into(), Vec::new()));
        }
        // a Latin-script guess made while speaking is checked again when your own language can
        // tell: its model writes English in Latin letters and its own speech in its own script
        let keep = forced || (sure && (!latin_script(hint) || self.judge().is_none()));
        let (mut lang, mut words) = if keep { (hint.to_string(), self.words(audio, hint)?) } else { self.choose(audio, hint, ms)? };
        // a kept language that wrote next to nothing was the wrong one
        if keep && !forced && letters(&words) * 300 < ms {
            (lang, words) = self.choose(audio, hint, ms)?;
        }
        if !latin_script(&lang) {
            self.home = lang.clone();
        }
        // the helping passes only add words: one that fails must not take the good reading with it
        let _ = self.read_again(audio, &lang, &mut words);
        if self.mixed {
            let _ = self.second_ear(audio, &lang, &mut words);
        }
        Ok((lang, replaced_words(words, &self.rules)))
    }

    /// Now and then the model writes nothing for seconds of clear speech, because of where its
    /// piece happened to begin. Those seconds are read again, starting a moment later.
    fn read_again(&mut self, audio: &[f32], lang: &str, words: &mut Vec<Word>) -> Result<(), String> {
        let total = audio.len() as f32 / RATE as f32;
        let mut holes = Vec::new();
        let mut from = 0.0f32;
        for (i, w) in words.iter().enumerate() {
            if w.start - from > LOST {
                holes.push((i, from, w.start));
            }
            from = w.end + 0.2;
        }
        if total - from > LOST {
            holes.push((words.len(), from, total));
        }
        for (at, a, b) in holes.into_iter().rev() {
            let j = ((b * RATE as f32) as usize).min(audio.len());
            for later in [0.4, 1.0] {
                let start = a + later;
                let i = (start * RATE as f32) as usize;
                let spoken = if i < j { self.speech_ms(&audio[i..j]) } else { 0 };
                if spoken < 1200 {
                    break;
                }
                let mut extra = self.words(&audio[i..j], lang)?;
                // a few stray letters over a long stretch are noise, not the lost sentence
                if letters(&extra) * 200 < spoken {
                    continue;
                }
                for w in &mut extra {
                    w.start += start;
                    w.end += start;
                }
                // the word that ends the hole must not come twice
                extra.retain(|w| w.start < b - 0.15);
                words.splice(at..at, extra);
                break;
            }
        }
        Ok(())
    }

    /// A model that cannot write the other script (an English one, or the bilingual Persian one)
    /// leaves holes where the other language was spoken; the second ear fills them in that script.
    fn second_ear(&mut self, audio: &[f32], lang: &str, words: &mut Vec<Word>) -> Result<(), String> {
        let second = if latin_script(lang) {
            self.judge()
        } else {
            // every other model writes English itself
            let bilingual = self.pack(lang).is_some_and(|p| p.file_stem().is_some_and(|n| n == "en-fa"));
            bilingual.then(|| "en".to_string())
        };
        let Some(second) = second.filter(|s| self.pack(s).is_some()) else { return Ok(()) };
        self.fill_holes(audio, &second, words)
    }

    fn fill_holes(&mut self, audio: &[f32], lang: &str, words: &mut Vec<Word>) -> Result<(), String> {
        let mut holes = Vec::new();
        let mut from = 0.0f32;
        for (i, w) in words.iter().enumerate() {
            if w.start - from > HOLE {
                holes.push((i, from, w.start));
            }
            from = w.end + 0.2; // `end` is where the last token starts
        }
        let total = audio.len() as f32 / RATE as f32;
        if total - from > HOLE {
            holes.push((words.len(), from, total));
        }
        for (at, a, b) in holes.into_iter().rev() {
            let (i, j) = ((a * RATE as f32) as usize, ((b * RATE as f32) as usize).min(audio.len()));
            if i >= j || self.speech_ms(&audio[i..j]) < 350 {
                continue;
            }
            let mut extra = self.words(&audio[i..j], lang)?;
            // only the second language's own script counts, never a second guess at the first
            extra.retain(|w| latin_share([w.text.as_str()]).is_some_and(|(share, _)| (share >= 0.5) == latin_script(lang)));
            for w in &mut extra {
                w.start += a;
                w.end += a;
            }
            words.splice(at..at, extra);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    /// Will not change.
    Final,
    /// Re-decoded with context, may still change.
    Open,
    /// Newest words from the streaming pass.
    Tail,
}

/// One dictation: finished sentences plus the sentence being spoken.
pub struct Dictation {
    /// Audio of the open sentence only.
    audio: Vec<f32>,
    /// Seconds of audio already made final.
    offset: f32,
    session: Option<Session<'static>>,
    /// Keeps the session's model alive; declared after `session` so it is dropped after it.
    model: Option<Rc<Models>>,
    pub lang: String,
    forced: bool,
    sure: bool,
    done: Vec<Word>,
    committed: Vec<Word>,
    open: Vec<Word>,
    tail: Vec<Word>,
    checked_at: usize,
    /// Returns to your language in this sentence; few, so it cannot go back and forth.
    switches: u8,
    listened_at: usize,
    /// Where the last stretch was judged on its own, and the other language it then sounded like.
    recent_at: usize,
    other: String,
    rules: Rules,
}

impl Dictation {
    /// `first`: the language to show text in until another is found (the last one used).
    pub fn start(e: &mut Engine, forced: Option<&str>, first: &str) -> Result<Dictation, String> {
        let lang = match forced {
            Some(l) => l.to_string(),
            // the judge shows both its own speech and English from the first word
            None => e.judge().or_else(|| e.opening(first)).ok_or("No language model installed")?,
        };
        let mut d = Dictation {
            audio: Vec::new(), offset: 0.0, session: None, model: None, lang: String::new(), forced: forced.is_some(), sure: false,
            done: Vec::new(), committed: Vec::new(), open: Vec::new(), tail: Vec::new(),
            checked_at: 0, switches: 0, listened_at: 0, recent_at: 0, other: String::new(), rules: e.rules.clone(),
        };
        d.restart(e, &lang)?;
        Ok(d)
    }

    fn restart(&mut self, e: &mut Engine, lang: &str) -> Result<(), String> {
        let m = e.live(lang, self.forced)?;
        let t0 = Instant::now();
        // the live text searches greedily; the final words come from the accurate pass either way
        let opt = Options { clock: Some(Box::new(move || t0.elapsed().as_secs_f64())), low_cpu: true, ..Options::default() };
        // SAFETY: `self.model` holds the Rc for as long as `self.session` borrows from it
        let held: &'static Models = unsafe { &*Rc::as_ptr(&m) };
        let mut s = Session::new(held, lang, opt)?;
        let phrases: Vec<&str> = e.phrases.iter().map(String::as_str).collect();
        s.set_context_phrases(&phrases, DEFAULT_CONTEXT_SCORE);
        self.lang = lang.to_string();
        self.committed.clear();
        self.open.clear();
        self.tail.clear();
        let replay = s.replay(&self.audio);
        self.session = Some(s);
        self.model = Some(m);
        self.apply(replay);
        Ok(())
    }

    /// The language was changed while speaking.
    pub fn set_forced(&mut self, e: &mut Engine, forced: Option<&str>) -> Result<(), String> {
        self.forced = forced.is_some();
        self.reset_checks();
        match forced {
            Some(l) if l != self.lang => self.restart(e, l),
            _ => Ok(()),
        }
    }

    fn reset_checks(&mut self) {
        self.checked_at = 0;
        (self.sure, self.switches, self.listened_at) = (false, 0, 0);
        self.recent_at = 0;
        self.other.clear();
    }

    /// True when the session made a sentence final.
    fn apply(&mut self, events: Vec<Event>) -> bool {
        let mut committed = false;
        for ev in events {
            match ev {
                Event::Commit(w) => {
                    committed |= !w.is_empty();
                    self.committed.extend(w);
                    self.open.clear();
                    self.tail.clear();
                }
                Event::Replace(w) => self.committed = w,
                Event::Partial { open, tail } => {
                    self.open = open;
                    self.tail = tail;
                }
                Event::Eou { .. } => {}
            }
        }
        committed
    }

    pub fn push(&mut self, e: &mut Engine, chunk: &[f32]) -> Result<(), String> {
        self.audio.extend_from_slice(chunk);
        let events = self.session.as_mut().map(|s| s.push(chunk)).unwrap_or_default();
        if self.apply(events) {
            return self.close(e);
        }
        // once the language is confirmed it is looked at less often
        let every = if self.sure { RATE * 3 / 2 } else { RATE / 2 };
        if !self.forced && !self.lost(e)? && !self.moved_on(e)? && self.audio.len() >= self.checked_at + every {
            self.identify(e)?;
        }
        Ok(())
    }

    /// Enough speech has passed for a model of the right language to have written something.
    fn unheard_speech(&mut self, e: &Engine) -> bool {
        if self.audio.len() < self.listened_at + RATE * 2 / 5 {
            return false;
        }
        self.listened_at = self.audio.len();
        e.speech_upto(&self.audio, 1600) >= 1600
    }

    /// A Latin-script model writing nothing while speech goes on means your own language is
    /// being spoken: go back to it without waiting for the ear.
    fn lost(&mut self, e: &mut Engine) -> Result<bool, String> {
        let Some(judge) = e.judge() else { return Ok(false) };
        if !latin_script(&self.lang) || self.switches >= 2 || self.audio.len() > RATE * 30 {
            return Ok(false);
        }
        if self.latin_heard().is_some_and(|(_, n)| n >= 3) || !self.unheard_speech(e) {
            return Ok(false);
        }
        self.switches += 1;
        self.restart(e, &judge)?;
        self.sure = false;
        Ok(true)
    }

    fn latin_heard(&self) -> Option<(f32, usize)> {
        latin_share(self.committed.iter().chain(&self.open).chain(&self.tail).map(|w| w.text.as_str()))
    }

    /// Someone changed language without stopping: the model in use falls silent, or writes noise,
    /// while the sentence as a whole still sounds like its first half. So the last stretch is judged
    /// on its own; if it is plainly another language, what came before is finished and the rest
    /// starts again in that one.
    fn moved_on(&mut self, e: &mut Engine) -> Result<bool, String> {
        const RECENT: usize = RATE * 5 / 2;
        let len = self.audio.len();
        if len < RATE * 2 || len > RATE * 40 || len < self.recent_at + RATE / 2 {
            return Ok(false);
        }
        self.recent_at = len;
        let recent = &self.audio[len.saturating_sub(RECENT)..];
        // a model that writes next to nothing while speech goes on is half the proof
        let since = len as f32 / RATE as f32 - 2.5;
        let written: Vec<Word> = self.heard().into_iter().filter(|w| w.end > since).collect();
        let starved = letters(&written) * 180 < e.speech_ms(recent);
        // a sentence that has only just begun has no earlier half: only an empty page tells
        let young = len < RECENT + RATE;
        if young && !starved {
            self.other.clear();
            return Ok(false);
        }
        let (speech, sure) = match (starved, young) {
            (true, false) => (1200, 0.55),
            (true, true) => (1200, 0.75),
            _ => (1500, SURE),
        };
        let heard = if e.speech_ms(recent) >= speech { e.detect(recent) } else { None };
        let Some((lang, p)) = heard.filter(|(l, _)| *l != self.lang) else {
            self.other.clear();
            return Ok(false);
        };
        if p < sure && !self.own_script(e, &lang, recent)? {
            self.other.clear();
            return Ok(false);
        }
        if self.other != lang {
            self.other = lang; // twice in a row before anything is cut
            return Ok(false);
        }
        if young {
            self.restart(e, &lang)?; // all of it is in the new language
            self.sure = true;
            return Ok(true);
        }
        let cut = self.turn(e, &lang);
        // the first part never sounded like the old language: it was a wrong first guess
        if e.detect(&self.audio[..cut]).is_none_or(|(l, _)| l != self.lang) {
            self.restart(e, &lang)?;
            self.sure = true;
            return Ok(true);
        }
        let rest = self.audio.split_off(cut);
        let head = std::mem::replace(&mut self.audio, rest);
        let end = cut as f32 / RATE as f32;
        let mut before = self.heard();
        before.retain(|w| w.start < end);
        self.take(e, &head, before)?;
        self.reset_checks();
        self.restart(e, &lang)?;
        self.sure = true;
        Ok(true)
    }

    /// Where in the open sentence `to` began: of its quietest moments, the one with the old
    /// language plainest before it and the new one after it.
    fn turn(&self, e: &Engine, to: &str) -> usize {
        let len = self.audio.len();
        let frame = RATE / 10;
        let energy = |i: usize| self.audio[i..i + frame].iter().map(|x| x * x).sum::<f32>();
        let mut quiet: Vec<(f32, usize)> = (len.saturating_sub(RATE * 5)..len - RATE * 3 / 2).step_by(frame / 2).map(|i| (energy(i), i)).collect();
        quiet.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut places: Vec<usize> = Vec::new();
        for (_, i) in quiet {
            if places.len() < 6 && places.iter().all(|&p| p.abs_diff(i) > RATE * 3 / 10) {
                places.push(i + frame / 2);
            }
        }
        let sounds = |a: &[f32], lang: &str| e.detect(a).filter(|x| x.0 == lang).map_or(0.0, |x| x.1);
        let mut best = (f32::MIN, len - RATE * 5 / 2);
        for at in places {
            let score = sounds(&self.audio[at.saturating_sub(RATE * 2)..at], &self.lang) + sounds(&self.audio[at..(at + RATE * 2).min(len)], to);
            if score > best.0 + 0.05 {
                best = (score, at); // quieter places come first and win a near tie
            }
        }
        best.1
    }

    /// The open sentence ended: give it the accurate pass and start the next one.
    fn close(&mut self, e: &mut Engine) -> Result<(), String> {
        let len = self.audio.len();
        let cut = self.open.iter().chain(&self.tail).next().map_or(len, |w| (((w.start - 0.1).max(0.0) * RATE as f32) as usize).min(len));
        let rest = self.audio.split_off(cut);
        let head = std::mem::replace(&mut self.audio, rest);
        let heard = self.committed.clone();
        self.take(e, &head, heard)?;
        self.reset_checks();
        let lang = self.lang.clone();
        self.restart(e, &lang)
    }

    /// Pause: everything heard so far gets the accurate pass, then listening starts afresh.
    pub fn flush(&mut self, e: &mut Engine) -> Result<(), String> {
        if self.audio.is_empty() {
            return Ok(());
        }
        let head = std::mem::take(&mut self.audio);
        let heard = self.heard();
        self.take(e, &head, heard)?;
        self.reset_checks();
        let lang = self.lang.clone();
        self.restart(e, &lang)
    }

    fn heard(&self) -> Vec<Word> {
        [&self.committed[..], &self.open[..], &self.tail[..]].concat()
    }

    /// The accurate pass over `head`, whose words the live pass showed as `heard`.
    fn take(&mut self, e: &mut Engine, head: &[f32], heard: Vec<Word>) -> Result<(), String> {
        let read = e.sentence(head, &self.lang, self.forced, self.sure);
        let (lang, mut words, missed) = read_or_heard(read, &self.lang, &heard, &self.rules)?;
        e.missed |= missed;
        // a second reading must not swallow what was already on screen
        // (moving back into your own script is proven by the letters, so it may be shorter)
        let floor = if lang != self.lang && !latin_script(&lang) { 4 } else { 7 };
        if letters(&words) * 10 < letters(&heard) * floor {
            words = replaced_words(heard, &self.rules);
        }
        for w in &mut words {
            w.start += self.offset;
            w.end += self.offset;
        }
        self.offset += head.len() as f32 / RATE as f32;
        self.done.extend(words);
        self.lang = lang;
        Ok(())
    }

    /// The one rule for leaving a language while you speak: the ear names another one, and how
    /// sure it has to be depends on what a mistake would cost. Numbers measured on FLEURS and
    /// mixed Persian-English clips.
    fn identify(&mut self, e: &mut Engine) -> Result<(), String> {
        self.checked_at = self.audio.len();
        // a long sentence that is sure of its language has nothing more to say as a whole:
        // a change inside it is for `moved_on`
        if self.audio.len() > RATE * if self.sure { 12 } else { 30 } {
            return Ok(());
        }
        let ms = e.speech_upto(&self.audio, 10_000);
        if ms < 1000 {
            return Ok(());
        }
        let Some((lang, p)) = e.detect(&self.audio) else { return Ok(()) };
        if lang == self.lang {
            self.sure |= p >= 0.6;
            return Ok(());
        }
        let mut need = if latin_script(&lang) && e.judge().is_some_and(|j| j == self.lang) {
            // your model writes Latin speech in Latin letters anyway, so there is no hurry to leave
            // it, and your own speech full of English words must not
            match self.latin_heard().is_some_and(|(share, n)| share >= 0.8 && n >= 8) {
                true if ms < 3000 => 0.7,
                true => 0.5,
                false => SURE,
            }
        } else {
            min_confidence(ms).min(0.75)
        };
        if self.sure {
            need = need.max(SWITCH);
        }
        let doubted = if p < need {
            let recent = &self.audio[self.audio.len().saturating_sub(RATE * 5)..];
            ms < 1200 || !self.own_script(e, &lang, recent)?
        } else {
            self.heard_as_own(e, &lang, ms)
        };
        if doubted {
            return Ok(());
        }
        self.restart(e, &lang)?;
        self.sure = true;
        Ok(())
    }

    /// On a short stretch the ear can be sure of English and wrong. Your language's model writes
    /// English in Latin letters, so if what it has written here is in its own script, it is not English.
    fn heard_as_own(&self, e: &Engine, to: &str, ms: usize) -> bool {
        to == "en" && ms < 5000 && e.judge().is_some_and(|j| j == self.lang)
            && self.latin_heard().is_some_and(|(share, n)| share < 0.5 && n >= 6)
    }

    /// Your own language after a Latin one (Persian after English): the ear takes seconds to be sure
    /// of it, and meanwhile the model in use writes nonsense. Your language's model settles it at
    /// once, because it writes your speech in your letters and English in Latin ones.
    fn own_script(&self, e: &mut Engine, to: &str, audio: &[f32]) -> Result<bool, String> {
        if !latin_script(&self.lang) || e.judge().is_none_or(|j| j != to) {
            return Ok(false);
        }
        let words = e.judged(audio, to)?;
        let share = latin_share(words.iter().map(|w| w.text.as_str()));
        Ok(share.is_some_and(|(latin, letters)| latin < 0.2 && letters >= 8))
    }

    /// The language was recognised from this sentence, not just carried over.
    pub fn sure(&self) -> bool {
        self.sure || self.forced
    }

    pub fn words(&self) -> Vec<(String, Kind, bool)> {
        let tag = |w: &[Word], k: Kind| w.iter().map(move |w| (w.text.clone(), k, w.join)).collect::<Vec<_>>();
        let live = [tag(&self.committed, Kind::Open), tag(&self.open, Kind::Open), tag(&self.tail, Kind::Tail)].concat();
        let live = replaced(live, &self.rules, |w| &w.0, |w, text, _| w.0 = text);
        [tag(&self.done, Kind::Final), live].concat()
    }

    /// Ends the dictation and returns the last language and every word with its time.
    pub fn finish(mut self, e: &mut Engine) -> Result<(String, Vec<Word>), String> {
        self.session = None;
        let head = std::mem::take(&mut self.audio);
        let heard = self.heard();
        if let Err(why) = self.take(e, &head, heard) {
            // nothing came of the last sentence: the finished ones are still worth pasting
            if self.done.is_empty() {
                return Err(why);
            }
            e.missed = true;
        }
        Ok((self.lang, self.done))
    }
}

/// The accurate reading, or what was already on screen when it failed (then true): words that
/// were heard are never thrown away.
fn read_or_heard(read: Result<(String, Vec<Word>), String>, lang: &str, heard: &[Word], rules: &Rules) -> Result<(String, Vec<Word>, bool), String> {
    match read {
        Ok((lang, words)) => Ok((lang, words, false)),
        Err(_) if !heard.is_empty() => Ok((lang.to_string(), replaced_words(heard.to_vec(), rules), true)),
        Err(why) => Err(why),
    }
}

/// The last language used, else the first of `only` (your keyboards' come first), else any
/// allowed one: never one that is archived.
fn opening(allowed: &[String], only: &[String], last: &str) -> Option<String> {
    let last = last.to_string();
    std::iter::once(&last).chain(only).find(|l| allowed.contains(l)).or_else(|| allowed.first()).cloned()
}

/// What is pasted, after the choices in Settings: without the last full stop, with 0-9 for numbers.
pub fn tidy(text: &str, no_period: bool, latin_digits: bool) -> String {
    let mut out: String = if latin_digits {
        text.chars()
            .map(|c| match c {
                '\u{6F0}'..='\u{6F9}' => (b'0' + (c as u32 - 0x6F0) as u8) as char,
                '\u{660}'..='\u{669}' => (b'0' + (c as u32 - 0x660) as u8) as char,
                '\u{66B}' => '.',
                '\u{66C}' => ',',
                c => c,
            })
            .collect()
    } else {
        text.to_string()
    };
    if no_period {
        let end = out.trim_end();
        if end.ends_with(['.', '\u{6D4}', '\u{3002}']) && !end.ends_with("..") {
            let keep = end.len() - end.chars().next_back().map_or(0, char::len_utf8);
            out.truncate(keep);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(text: &str) -> Word {
        Word { text: text.into(), start: 0.0, end: 0.0, join: false }
    }

    #[test]
    fn heard_words_survive_a_failed_reading() {
        let rules = Rules::default();
        let (lang, words, missed) = read_or_heard(Err("boom".into()), "de", &[word("Hallo")], &rules).unwrap();
        assert_eq!((lang.as_str(), join(&words).as_str(), missed), ("de", "Hallo", true));
        assert!(read_or_heard(Err("boom".into()), "de", &[], &rules).is_err());
    }

    #[test]
    fn automatic_mode_never_opens_in_an_archived_language() {
        let list = |t: &str| t.split(' ').map(String::from).collect::<Vec<_>>();
        assert_eq!(opening(&list("en de"), &list("de en"), "fr").as_deref(), Some("de"));
        assert_eq!(opening(&list("en de"), &list("de en"), "en").as_deref(), Some("en"));
    }

    #[test]
    fn tidy_follows_the_choices() {
        assert_eq!(tidy("\u{633}\u{627}\u{644} \u{6F1}\u{6F9}\u{6F6}\u{6F7}.", true, true), "\u{633}\u{627}\u{644} 1967");
        assert_eq!(tidy("Wait...", true, false), "Wait...");
        assert_eq!(tidy("Why?", true, false), "Why?");
        assert_eq!(tidy("Done.", false, false), "Done.");
    }

    #[test]
    fn script_tells_persian_from_english() {
        let share = |t: &str| latin_share(t.split(' ')).map(|x| x.0);
        assert_eq!(share("I want to open"), Some(1.0));
        assert_eq!(share("امروز می‌خوام"), Some(0.0));
        assert_eq!(share("123 !"), None);
        assert!(latin_script("az") && latin_script("en") && !latin_script("fa") && !latin_script("ru"));
    }

    #[test]
    fn rules_keep_punctuation_and_match_variants() {
        let rules: Rules = [rule("پرزنتیشن", "presentation"), rule("گیت هاب", "GitHub"), rule("لپتاپ", "laptop")].into_iter().flatten().collect();
        let words = |t: &str| t.split(' ').map(word).collect::<Vec<_>>();
        let out = |t: &str| join(&replaced_words(words(t), &rules));
        assert_eq!(out("یه پرزنتيشن، دارم"), "یه presentation، دارم");
        assert_eq!(out("روی گیت هاب."), "روی GitHub.");
        assert_eq!(out("لپ\u{200c}تاپ من"), "laptop من");
        assert_eq!(out("سلام دنیا"), "سلام دنیا");
    }
}
