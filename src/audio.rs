//! Microphone, 16 kHz mono, through parec (PipeWire or PulseAudio resample for us).
use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::thread::JoinHandle;
use std::time::Instant;

use crate::worker::Cmd;

/// Loudness of the last 50 ms, 0..1, as f32 bits: drives the wave around the send button.
pub static LEVEL: AtomicU32 = AtomicU32::new(0);

const SAMPLES: usize = 800;

pub struct Mic {
    stop: Arc<AtomicBool>,
    pub paused: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    started: Instant,
    health: Arc<Health>,
    _awake: crate::sys::Awake,
}

#[derive(Default)]
struct Health {
    /// Milliseconds after the start at which the last buffer arrived.
    heard_at: AtomicU64,
    /// Something other than pure zeros has arrived.
    sound: AtomicBool,
}

impl Mic {
    /// What is wrong with the microphone, if anything.
    pub fn trouble(&self) -> Option<&'static str> {
        let age = self.started.elapsed().as_millis() as u64;
        if age.saturating_sub(self.health.heard_at.load(Ordering::Relaxed)) > 2000 {
            return Some("The microphone stopped. Check that it is still connected.");
        }
        (age > 3000 && !self.health.sound.load(Ordering::Relaxed)).then_some("The microphone is silent. Is it muted?")
    }
}

impl Drop for Mic {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        LEVEL.store(0, Ordering::Relaxed);
    }
}

/// (source name, description) of every real input, not the monitors of the outputs.
fn sources() -> Vec<(String, String)> {
    let Ok(out) = Command::new("pactl").args(["list", "sources"]).env("LC_ALL", "C").output() else { return Vec::new() };
    parse_sources(&String::from_utf8_lossy(&out.stdout))
}

fn parse_sources(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut name = "";
    for line in text.lines().map(str::trim) {
        if let Some(n) = line.strip_prefix("Name: ") {
            name = n;
        } else if let Some(d) = line.strip_prefix("Description: ") && !name.ends_with(".monitor") {
            out.push((name.to_string(), d.to_string()));
        }
    }
    out
}

/// The microphones, by their readable names.
pub fn devices() -> Vec<String> {
    sources().into_iter().map(|s| s.1).collect()
}

/// `name`: the chosen microphone; empty, or gone, takes the system default.
pub fn start(tx: Sender<Cmd>, name: &str) -> Result<Mic, String> {
    let mut command = Command::new("parec");
    command.args(["--raw", "--format=s16le", "--rate=16000", "--channels=1", "--latency-msec=50", "--client-name=Dictagram"]);
    if !name.is_empty() && let Some((source, _)) = sources().into_iter().find(|s| s.1 == name) {
        command.arg(format!("--device={source}"));
    }
    let mut child = command.stdout(Stdio::piped()).stderr(Stdio::null()).spawn()
        .map_err(|_| "Microphone is not available. Is pulseaudio-utils installed?")?;
    let mut pipe = child.stdout.take().ok_or("Microphone is not available")?;
    let stop = Arc::new(AtomicBool::new(false));
    let paused = Arc::new(AtomicBool::new(false));
    let (stopping, pausing) = (stop.clone(), paused.clone());
    let started = Instant::now();
    let health = Arc::new(Health::default());
    let report = health.clone();
    let thread = std::thread::spawn(move || {
        let mut bytes = [0u8; SAMPLES * 2];
        let mut since = None;
        loop {
            // the last syllable is still on its way when the key comes up
            if stopping.load(Ordering::SeqCst) && (pausing.load(Ordering::Relaxed) || since.get_or_insert_with(Instant::now).elapsed().as_millis() >= 350) {
                break;
            }
            // a source that delivers nothing must not keep us from stopping
            if !readable(&pipe) {
                continue;
            }
            if pipe.read_exact(&mut bytes).is_err() {
                break;
            }
            report.heard_at.store(started.elapsed().as_millis() as u64, Ordering::Relaxed);
            let chunk: Vec<f32> = bytes.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect();
            if chunk.iter().any(|&s| s != 0.0) {
                report.sound.store(true, Ordering::Relaxed);
            }
            if pausing.load(Ordering::Relaxed) {
                LEVEL.store(0, Ordering::Relaxed);
                continue;
            }
            let rms = (chunk.iter().map(|x| x * x).sum::<f32>() / chunk.len() as f32).sqrt();
            LEVEL.store((rms * 8.0).min(1.0).to_bits(), Ordering::Relaxed);
            let _ = tx.send(Cmd::Audio(chunk));
        }
        let _ = child.kill();
        let _ = child.wait();
    });
    Ok(Mic { stop, paused, thread: Some(thread), started, health, _awake: Default::default() })
}

fn readable(pipe: &std::process::ChildStdout) -> bool {
    use std::os::fd::AsRawFd;
    let mut fd = libc::pollfd { fd: pipe.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    // SAFETY: one valid pollfd for the duration of the call.
    unsafe { libc::poll(&mut fd, 1, 50) > 0 }
}

#[cfg(test)]
mod tests {
    #[test]
    fn monitors_of_outputs_are_not_microphones() {
        let text = "Source #1\n\tName: alsa_output.x.monitor\n\tDescription: Monitor of X\nSource #2\n\tName: alsa_input.y\n\tDescription: US-2x2HR Analog Stereo\n";
        assert_eq!(super::parse_sources(text), vec![("alsa_input.y".into(), "US-2x2HR Analog Stereo".into())]);
    }
}
