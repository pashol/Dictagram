//! The one thread that owns the dictation models.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};

use dictagram::asr::{Dictation, Engine, Kind, RATE, join};
use dictagram::models_dir;

pub enum Cmd {
    /// Nothing to do: only to look at the idle time again.
    Wake,
    Start { id: u64, forced: Option<String>, mixed: bool, paragraphs: bool, words: (Vec<String>, dictagram::asr::Rules), langs: Vec<String> },
    Audio(Vec<f32>),
    Stop(u64),
    Language(Option<String>),
    Cancel,
    Flush,
}

#[derive(Default)]
pub struct Shared {
    /// The accurate pass is running (the panel shimmers).
    pub polishing: bool,
    pub job: Option<crate::jobs::Job>,
    /// Files waiting their turn.
    pub queue: Vec<std::path::PathBuf>,
    /// The dictation the words belong to.
    pub words_of: u64,
    pub words: Vec<(String, Kind, bool)>,
    pub lang: String,
    /// The language has been recognised, not just assumed.
    pub sure: bool,
    /// Finished dictations waiting to be delivered.
    pub results: Vec<(u64, String)>,
    pub error: String,
    pub notice: Option<String>,
}

/// The dictation the user closed last: what is still queued for it is thrown away unheard.
pub static CANCELLED: AtomicU64 = AtomicU64::new(0);

/// Seconds the models stay in memory when unused (0: for good), as chosen in Settings.
pub static KEEP_READY: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(30);

pub fn spawn(shared: Arc<Mutex<Shared>>, notify: impl Fn() + Send + 'static) -> Sender<Cmd> {
    let (tx, rx) = channel();
    std::thread::spawn(move || run(rx, shared, notify));
    tx
}

fn ready(engine: &mut Option<Engine>) -> Result<&mut Engine, String> {
    if engine.is_none() {
        *engine = Some(Engine::open(models_dir()).map_err(|_| "Models are missing. Open Settings and download a language.")?);
    }
    engine.as_mut().ok_or_else(|| "engine".into())
}

fn run(rx: Receiver<Cmd>, shared: Arc<Mutex<Shared>>, notify: impl Fn()) {
    let mut engine: Option<Engine> = None;
    let mut dictation: Option<Dictation> = None;
    let mut current = 0u64;
    let mut last = String::from(crate::sys::keyboard_languages().first().copied().unwrap_or("en"));
    let mut waiting: Option<Cmd> = None;
    // the words on screen always say which dictation they belong to
    let show = |d: &Dictation, id: u64| {
        let words = d.words();
        let mut s = shared.lock().unwrap();
        if s.words_of == id {
            s.words = words;
            s.lang = d.lang.clone();
            s.sure = d.sure();
        }
    };
    loop {
        let next = waiting.take().or_else(|| {
            // nothing to say for a while: give the model memory back
            let keep = KEEP_READY.load(SeqCst);
            if engine.is_some() && dictation.is_none() && keep > 0 {
                match rx.recv_timeout(std::time::Duration::from_secs(keep.into())) {
                    Ok(c) => return Some(c),
                    Err(RecvTimeoutError::Timeout) => {
                        engine = None;
                        crate::sys::trim_memory();
                    }
                    Err(RecvTimeoutError::Disconnected) => return None,
                }
            }
            rx.recv().ok()
        });
        let Some(cmd) = next else { return };
        // a fault inside the recognizer must not leave a button that does nothing from then on
        let outcome = catch_unwind(AssertUnwindSafe(|| -> Result<(), String> {
            match cmd {
                Cmd::Wake => {}
                Cmd::Start { id, forced, mixed, paragraphs, words, langs } => {
                    current = id;
                    dictation = None;
                    if CANCELLED.load(SeqCst) == id {
                        return Ok(());
                    }
                    let e = ready(&mut engine)?;
                    e.missed = false;
                    e.set_paragraphs(paragraphs);
                    e.mixed = mixed;
                    (e.phrases, e.rules) = words;
                    e.only = langs;
                    let d = Dictation::start(e, forced.as_deref(), &last)?;
                    show(&d, current);
                    dictation = Some(d);
                }
                Cmd::Audio(mut chunk) => {
                    // catch up in one go if the last pass took a while
                    while chunk.len() < RATE * 2 {
                        match rx.try_recv() {
                            Ok(Cmd::Audio(more)) => chunk.extend(more),
                            Ok(other) => {
                                waiting = Some(other);
                                break;
                            }
                            Err(_) => break,
                        }
                    }
                    if CANCELLED.load(SeqCst) == current {
                        dictation = None;
                    }
                    if let (Some(d), Some(e)) = (dictation.as_mut(), engine.as_mut()) {
                        d.push(e, &chunk)?;
                        show(d, current);
                    }
                }
                Cmd::Stop(id) => {
                    if CANCELLED.load(SeqCst) == id {
                        dictation = None;
                        return Ok(());
                    }
                    let mut text = String::new();
                    if let (Some(d), Some(e)) = (dictation.take(), engine.as_mut()) {
                        let (lang, words) = d.finish(e)?;
                        last = lang;
                        text = join(&words);
                        if std::mem::take(&mut e.missed) {
                            shared.lock().unwrap().notice = Some("Part of this dictation could not be checked again; please read it over".into());
                        }
                    }
                    shared.lock().unwrap().results.push((id, text));
                }
                Cmd::Flush => {
                    if let (Some(d), Some(e)) = (dictation.as_mut(), engine.as_mut()) {
                        d.flush(e)?;
                        show(d, current);
                    }
                    shared.lock().unwrap().polishing = false;
                }
                Cmd::Cancel => dictation = None,
                Cmd::Language(forced) => {
                    if let (Some(d), Some(e)) = (dictation.as_mut(), engine.as_mut()) {
                        d.set_forced(e, forced.as_deref())?;
                        show(d, current);
                    }
                }
            }
            Ok(())
        }))
        .unwrap_or_else(|_| {
            (dictation, engine) = (None, None); // the next dictation loads the models afresh
            Err("The recognizer stopped unexpectedly. Please try again.".into())
        });
        if let Err(e) = outcome {
            dictation = None;
            shared.lock().unwrap().error = e;
        }
        notify();
    }
}
