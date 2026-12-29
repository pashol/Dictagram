//! Audio files to 16 kHz mono. WAV is read here, mp3/m4a/flac/ogg by symphonia;
//! anything else (Opus voice notes) goes through ffmpeg if it is installed.
use std::io::Read;
use std::path::Path;
use std::process::Command;

use symphonia::core::{audio::SampleBuffer, codecs::DecoderOptions, errors::Error, formats::FormatOptions, io::MediaSourceStream, meta::MetadataOptions, probe::Hint};

use crate::asr::RATE;

fn to_16k(mono: Vec<f32>, rate: u32) -> Result<Vec<f32>, String> {
    if rate as usize == RATE {
        return Ok(mono);
    }
    if !tinyasr::lid::RATES.contains(&rate) {
        return Err(format!("unsupported sample rate: {rate} Hz"));
    }
    Ok(tinyasr::lid::resample(&mono, rate, RATE as u32))
}

pub fn load(path: &Path) -> Result<Vec<f32>, String> {
    let mut head = [0u8; 12];
    let mut file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if file.read_exact(&mut head).is_ok() && &head[0..4] == b"RIFF" && &head[8..12] == b"WAVE" {
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        if let Ok(a) = parse(&bytes) {
            return Ok(a);
        }
    }
    decode(path).or_else(|_| {
        ffmpeg(path).map_err(|why| {
            // the decoders' own words mean nothing to the person holding the file
            if why.starts_with("install ffmpeg") {
                "Cannot read this file. Some formats, such as Opus voice notes, need ffmpeg installed.".into()
            } else {
                "No audio could be read from this file. It may be damaged or not a sound file.".into()
            }
        })
    })
}

fn decode(path: &Path) -> Result<Vec<f32>, String> {
    let err = |e: Error| e.to_string();
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let stream = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(x) = path.extension().and_then(|x| x.to_str()) {
        hint.with_extension(x);
    }
    let probed = symphonia::default::get_probe().format(&hint, stream, &FormatOptions::default(), &MetadataOptions::default()).map_err(err)?;
    let mut format = probed.format;
    let track = format.default_track().ok_or("no audio track")?;
    let id = track.id;
    let mut decoder = symphonia::default::get_codecs().make(&track.codec_params, &DecoderOptions::default()).map_err(err)?;
    let (mut mono, mut rate) = (Vec::new(), 0u32);
    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(Error::IoError(_)) | Err(Error::ResetRequired) => break,
            Err(e) => return Err(err(e)),
        };
        if packet.track_id() != id {
            continue;
        }
        match decoder.decode(&packet) {
            Ok(buf) => {
                let spec = *buf.spec();
                rate = spec.rate;
                let channels = spec.channels.count().max(1);
                let mut samples = SampleBuffer::<f32>::new(buf.capacity() as u64, spec);
                samples.copy_interleaved_ref(buf);
                mono.extend(samples.samples().chunks(channels).map(|f| f.iter().sum::<f32>() / channels as f32));
            }
            Err(Error::DecodeError(_)) => continue,
            Err(e) => return Err(err(e)),
        }
    }
    if mono.is_empty() {
        return Err("no audio in the file".into());
    }
    to_16k(mono, rate)
}

fn ffmpeg(path: &Path) -> Result<Vec<f32>, String> {
    let mut cmd = Command::new("ffmpeg");
    let out = cmd
        .args(["-v", "error", "-i"])
        .arg(path)
        .args(["-vn", "-ac", "1", "-ar", "16000", "-f", "f32le", "-"])
        .output()
        .map_err(|_| "install ffmpeg for this format")?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).into_owned());
    }
    Ok(out.stdout.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect())
}

fn parse(b: &[u8]) -> Result<Vec<f32>, String> {
    let (mut at, mut format, mut channels, mut rate, mut bits) = (12, 0u16, 0usize, 0u32, 0u16);
    let u16_at = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
    let u32_at = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
    while at + 8 <= b.len() {
        let (id, len) = (&b[at..at + 4], u32_at(at + 4) as usize);
        let body = at + 8;
        let end = body.saturating_add(len).min(b.len());
        if id == b"fmt " && end - body >= 16 {
            (format, channels, rate, bits) = (u16_at(body), u16_at(body + 2) as usize, u32_at(body + 4), u16_at(body + 14));
            if format == 0xFFFE && end - body >= 26 {
                format = u16_at(body + 24); // WAVE_FORMAT_EXTENSIBLE
            }
        } else if id == b"data" {
            let size = (bits / 8) as usize;
            if channels == 0 || !matches!((format, bits), (1, 16) | (1, 24) | (1, 32) | (3, 32)) {
                return Err("unsupported WAV".into());
            }
            let sample = |s: &[u8]| match (format, bits) {
                (1, 16) => i16::from_le_bytes([s[0], s[1]]) as f32 / 32768.0,
                (1, 24) => (i32::from_le_bytes([0, s[0], s[1], s[2]]) >> 8) as f32 / 8_388_608.0,
                (1, 32) => i32::from_le_bytes([s[0], s[1], s[2], s[3]]) as f32 / 2_147_483_648.0,
                _ => f32::from_le_bytes([s[0], s[1], s[2], s[3]]),
            };
            let mono: Vec<f32> = b[body..end]
                .chunks_exact(size * channels)
                .map(|f| f.chunks_exact(size).map(sample).sum::<f32>() / channels as f32)
                .collect();
            return to_16k(mono, rate);
        }
        at = body.saturating_add(len + (len & 1));
    }
    Err("WAV file has no audio data".into())
}
