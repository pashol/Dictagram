//! Transcribe files:  cli [--lang fa] [--export] [--formats srt,vtt,txt,lrc,json] [--only fa,en] [--out result.tsv] a.wav b.mp3 ...
use std::io::Write;
use std::path::PathBuf;
use std::time::Instant;

use dictagram::asr::{Engine, RATE, join};
use dictagram::subs::Style;
use dictagram::{export, models_dir, transcribe_file, wav};

fn main() {
    if let Err(e) = run() {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let (mut forced, mut save, mut out, mut mixed, mut files) = (None, false, None, true, Vec::new());
    let mut only = Vec::new();
    let mut style = Style::Standard;
    let mut formats = String::from("srt");
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--lang" => forced = args.next(),
            // the languages automatic detection may answer with, as the app limits them
            "--only" => only = args.next().unwrap_or_default().split(',').map(String::from).collect(),
            "--export" => save = true,
            "--formats" => (save, formats) = (true, args.next().unwrap_or_default()),
            "--style" => style = Style::from_name(&args.next().unwrap_or_default()),
            "--no-mixed" => mixed = false,
            "--out" => out = args.next(),
            _ => files.push(PathBuf::from(a)),
        }
    }
    if files.is_empty() {
        return Err("usage: cli [--lang xx] [--export] [--no-mixed] [--out file.tsv] audio files".into());
    }
    // the result file is emptied first, so it must not be one of the recordings
    if out.as_ref().is_some_and(|out| is_one_of(out.as_ref(), &files)) {
        return Err("--out names one of the audio files".into());
    }
    let mut e = Engine::open(models_dir())?;
    e.mixed = mixed;
    e.only = only;
    let mut sink: Box<dyn Write> = match &out {
        Some(p) => Box::new(std::fs::File::create(p).map_err(|e| e.to_string())?),
        None => Box::new(std::io::stdout()),
    };
    for f in files {
        let ms = wav::load(&f)?.len() * 1000 / RATE;
        let t = Instant::now();
        let (lang, words) = transcribe_file(&mut e, &f, forced.as_deref(), &mut |_, _| true)?;
        let spent = t.elapsed().as_millis();
        if save {
            export(&f, &words, style, &formats)?;
        }
        let name = f.file_name().unwrap_or_default().to_string_lossy().into_owned();
        writeln!(sink, "{name}\t{lang}\t1.00\t{ms}\t{spent}\t{}", join(&words).replace('\n', " ")).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Whether `path` is one of `files`, under whatever name.
fn is_one_of(path: &std::path::Path, files: &[PathBuf]) -> bool {
    std::fs::canonicalize(path).is_ok_and(|p| files.iter().any(|f| std::fs::canonicalize(f).is_ok_and(|f| f == p)))
}

#[cfg(test)]
mod tests {
    #[test]
    fn out_must_not_be_a_recording() {
        let dir = std::env::temp_dir().join(format!("dictagram-cli-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.wav");
        std::fs::write(&file, "x").unwrap();
        assert!(super::is_one_of(&dir.join(".").join("a.wav"), std::slice::from_ref(&file)));
        assert!(!super::is_one_of(&dir.join("new.tsv"), &[file]));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
