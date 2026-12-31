//! Downloads the official model files with resume, checks each against its git object id, and
//! unzips it. Two sources, patient retries, and files fetched by hand can be brought in. A proxy
//! set in the environment is honoured.
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Duration;

/// The same files in two official places: the engine author's repository (pinned commit) and
/// Telegram's page on Hugging Face.
const SOURCES: [(&str, &str); 2] = [
    ("raw.githubusercontent.com", "/dkaraush/tinyasr/39021c5372df3d311c9968583c60331e03ab097b/models/"),
    ("huggingface.co", "/TelegramMessenger/TinyASR/resolve/main/models/"),
];

/// (file, size of the .gz, git blob id of the .gz)
pub type Pack = (&'static str, u32, &'static str);

/// Needed by every language: speech detection and language identification.
pub const BASE: [Pack; 3] = [
    ("silero_vad.onnx", 1936861, "a7c248644718ed29544de783889463a292995045"),
    ("tinylid.bin", 3878012, "80dfd7679551ab9c2e8e4319e77810aeadea3dd8"),
    ("tinypar.tpar", 714848, "32979b5bb15f2d83da7d5de3a78cd2c402d41011"),
];

/// The languages people here ask for first, then the rest.
pub const PACKS: [Pack; 38] = [
    ("en-ru-uk.tzf", 33400935, "b3c9fc7d8f0270eaeae847dfb85d43e81450308f"),
    ("tr-az.tzf", 31313514, "1aaa2c366bd33dc6d269f126d5704a2b4aecc2c7"),
    ("fa.tzf", 35815700, "548616f1c77cf1bc24e23b851b1d4f83310f2871"),
    ("en-fa.tzf", 30111631, "7e05ada18689b74815f301c02157c898bbd855a5"),
    ("ar.tzf", 31288207, "e5b5af55e1ffcb6a8810ac80c3f84070c519e02d"),
    ("fr-de.tzf", 32274593, "12ade73014b8d33d2b7b12fa23b8e8fd5e9180e0"),
    ("en-es-it-pt.tzf", 32201841, "fa7fd4dd5521159511303a93b307cef17dfbd7b7"),
    ("zh.tzf", 37248441, "ba43ae0609a817720c61a403bf7f7dd3039740b4"),
    ("ja.tzf", 38764152, "72c82e4d2acc91d8a00adabec8f50d2e7c1266e4"),
    ("ko.tzf", 37771646, "f9bdfb76ffc02fc10a2ae16b1b759f62f5679b08"),
    ("hi-mr-ur.tzf", 31845599, "27176a4e7ca0cb5f1b4fe709a5c60c257c372aeb"),
    ("am.tzf", 36730123, "16a7dd25be899759c681947841406842d7687f32"),
    ("be.tzf", 36771925, "4511fad2161cfce94c09f848f9a7ce9930f0c2af"),
    ("bg-sr-hr-bs-sl-mk.tzf", 36792926, "b9ac452fb4267758da0232cb4420d6fa2fa7e804"),
    ("bn.tzf", 35834382, "ee34ebaeaf5d2688142e9a1fb9daab21744f19a0"),
    ("el.tzf", 35845004, "5818dac493899ecc51719473660717419e3ff072"),
    ("en-km.tzf", 30127841, "d27d2c9df9ecf6fdb60a7a4f5a08e22a402c2264"),
    ("gu-bn-pa-si-or-as.tzf", 38290793, "55dd275c1bdfaf5ed1d01f5681bac8d145a0c1f2"),
    ("he.tzf", 37799563, "31950e1a4d12af7f8964f91aefaf7d0b8449eb45"),
    ("hu-fi-et.tzf", 37774766, "06470ed242f8447ce4fbd9ff5474ab6a1bc18161"),
    ("id-ms.tzf", 31307751, "e62b09365ba24bfeb475a8704dd6c37104669bf6"),
    ("ka-hy.tzf", 36813389, "912d07579523bce90740b97f6c34507873ecd3dd"),
    ("kk-ky.tzf", 37766871, "2c7ee4f5d434a94861f4b47bc2fa406a59605ee1"),
    ("ku.tzf", 36787172, "de6b8d4792a4e1aaaba0ccf8cc228ff0fa72f65a"),
    ("lt-lv.tzf", 36807639, "86b59bf69fd4cba0d93dbf651f8c6f20320f57d8"),
    ("mn.tzf", 36715471, "a41a44c3da359041fa0ba9e0a9220cd4bd11a799"),
    ("my.tzf", 35838550, "43675ed1906ef782fd3e6638925d9512b7a50d9a"),
    ("nl-sv-no-da-is-af.tzf", 38278216, "3899856af968762647f00c6d296a93497e87b93b"),
    ("pl-cs-sk.tzf", 31813790, "793fdfaa21522e330f0e2d62b8bd8154be4d40df"),
    ("ro-sq.tzf", 36809390, "46092b338d97dc2892daa5025f33ea5ce5cccf6c"),
    ("ta-te-kn-ml.tzf", 38749394, "023013fca051f4992c716fc187a42eb3ffd15deb"),
    ("tg.tzf", 36742404, "4890e8659d226ac50c34392eb592f522c1387aa7"),
    ("th-lo.tzf", 36804890, "63c26a1290c918b402e7cb198f3a9e934bc73ff5"),
    ("tk.tzf", 36778359, "4747052681da3087fc354083ac8924fad98e2e24"),
    ("tt-ba.tzf", 37754690, "a1416247f9cfb009222f5ae4fe6ee2463b132fdb"),
    ("uz.tzf", 34192850, "c401f86636f691edb358866ac1deafed68cc812f"),
    ("vi.tzf", 36794081, "eeb9ddeb0ea627bf6e808eb1381d3c5a2d6fd790"),
    ("yue.tzf", 39728127, "072482a3ba57013df0d1028769ff7af8dfa1e42d"),
];

pub const STOPPED: &str = "stopped";

pub enum News {
    /// Bytes of this file already on disk.
    Have(u64),
    /// Nothing is coming; trying again in this many seconds.
    Waiting(u64),
}

/// Where a file can be fetched by hand, for a browser or a download manager.
pub fn link(name: &str) -> String {
    let (host, root) = SOURCES[0];
    format!("https://{host}{root}{name}.gz")
}

fn part_of(dir: &Path, name: &str) -> std::path::PathBuf {
    dir.join(format!("{name}.gz.part"))
}

/// Bytes of a half-finished download.
pub fn partial(dir: &Path, name: &str) -> u64 {
    std::fs::metadata(part_of(dir, name)).map_or(0, |m| m.len())
}

pub fn discard(dir: &Path, name: &str) {
    let _ = std::fs::remove_file(part_of(dir, name));
}

/// Free bytes on the drive that holds `dir`.
pub fn free_space(dir: &Path) -> Option<u64> {
    let there = dir.ancestors().find(|d| d.is_dir())?;
    let path = std::ffi::CString::new(there.as_os_str().as_encoded_bytes()).ok()?;
    // SAFETY: a zeroed statvfs is a valid out parameter and `path` is NUL terminated.
    let mut info: libc::statvfs = unsafe { std::mem::zeroed() };
    (unsafe { libc::statvfs(path.as_ptr(), &mut info) } == 0).then(|| info.f_bavail * info.f_frsize)
}

/// Appends what the server still has to `part`.
fn pull((host, root): (&str, &str), name: &str, part: &Path, most: u64, stop: &AtomicBool, report: &dyn Fn(News)) -> Result<(), String> {
    let have = std::fs::metadata(part).map_or(0, |m| m.len());
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .https_only(true)
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_recv_response(Some(Duration::from_secs(20)))
        .timeout_recv_body(Some(Duration::from_secs(600)))
        .user_agent("Dictagram")
        .build()
        .into();
    let mut request = agent.get(format!("https://{host}{root}{name}.gz"));
    if have > 0 {
        request = request.header("Range", format!("bytes={have}-"));
    }
    let mut response = request.call().map_err(|e| format!("network error: {e}"))?;
    let done = match response.status().as_u16() {
        206 => have,
        200 => 0,
        416 => {
            let _ = std::fs::remove_file(part);
            return Err("the half-finished file was unusable, starting again".into());
        }
        s => return Err(format!("server answered {s}")),
    };
    let mut file = std::fs::OpenOptions::new().create(true).write(true).append(done > 0).truncate(done == 0).open(part).map_err(|e| e.to_string())?;
    receive(response.body_mut().as_reader(), &mut file, done, most, stop, report).inspect_err(|e| {
        if e == TOO_MUCH {
            let _ = std::fs::remove_file(part);
        }
    })
}

const TOO_MUCH: &str = "the server sent far more than the file holds";

fn receive(mut body: impl Read, file: &mut impl Write, mut done: u64, most: u64, stop: &AtomicBool, report: &dyn Fn(News)) -> Result<(), String> {
    let mut buf = vec![0u8; 16 * 1024];
    loop {
        if stop.load(Relaxed) {
            return Err(STOPPED.into());
        }
        let read = body.read(&mut buf).map_err(|e| format!("network error: {e}"))?;
        if read == 0 {
            return Ok(());
        }
        file.write_all(&buf[..read]).map_err(|e| e.to_string())?;
        done += read as u64;
        // a broken server or proxy must not fill the drive
        if done > most {
            return Err(TOO_MUCH.into());
        }
        report(News::Have(done));
    }
}

fn blob_id(data: &[u8]) -> String {
    use sha1::{Digest, Sha1};
    let hash = Sha1::new().chain_update(format!("blob {}\0", data.len())).chain_update(data).finalize();
    hash.iter().map(|b| format!("{b:02x}")).collect()
}

/// The deflate stream inside a gzip file.
fn gunzip(d: &[u8]) -> Result<Vec<u8>, String> {
    let bad = || "damaged download".to_string();
    if d.len() < 18 || d[0..3] != [0x1f, 0x8b, 8] {
        return Err(bad());
    }
    let (flags, mut at) = (d[3], 10);
    if flags & 4 != 0 {
        at += 2 + u16::from_le_bytes([d[10], d[11]]) as usize;
    }
    for bit in [8, 16] {
        if flags & bit != 0 {
            at += d.get(at..).and_then(|r| r.iter().position(|&b| b == 0)).ok_or_else(bad)? + 1;
        }
    }
    if flags & 2 != 0 {
        at += 2;
    }
    miniz_oxide::inflate::decompress_to_vec(d.get(at..d.len() - 8).ok_or_else(bad)?).map_err(|_| bad())
}

/// Written beside and renamed into place, so a half-written model is never taken for a whole one.
fn place(dir: &Path, name: &str, data: &[u8]) -> Result<(), String> {
    let new = dir.join(format!("{name}.new"));
    // on the disk before it takes the name: a power cut must not leave an empty "model"
    let write = || -> std::io::Result<()> {
        let mut file = std::fs::File::create(&new)?;
        file.write_all(data)?;
        file.sync_all()
    };
    write().and_then(|_| std::fs::rename(&new, dir.join(name))).map_err(|e| {
        let _ = std::fs::remove_file(&new);
        format!("could not save {name}: {e}")
    })
}

/// An empty file is not a model: it is fetched again.
fn present(file: &Path) -> bool {
    std::fs::metadata(file).is_ok_and(|m| m.len() > 0)
}

/// Fetches one file, carrying on where an earlier try stopped. Gives up only after about four
/// minutes in which nothing at all arrives.
pub fn fetch(dir: &Path, pack: Pack, stop: &AtomicBool, report: &dyn Fn(News)) -> Result<(), String> {
    let (name, size, id) = pack;
    if present(&dir.join(name)) {
        return Ok(());
    }
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    if free_space(dir).is_some_and(|free| free < size as u64 * 3) {
        return Err("not enough free space on this drive".into());
    }
    let part = part_of(dir, name);
    let length = || partial(dir, name);
    let (mut failures, mut source) = (0u32, 0usize);
    while length() < size as u64 {
        let before = length();
        let result = pull(SOURCES[source], name, &part, size as u64 + (1 << 20), stop, report);
        if stop.load(Relaxed) {
            return Err(STOPPED.into());
        }
        if length() > before {
            failures = 0;
        } else {
            failures += 1;
            source = (source + 1) % SOURCES.len();
        }
        if length() >= size as u64 {
            break;
        }
        if failures >= 12 {
            return Err(result.err().unwrap_or_else(|| "the download stopped".into()));
        }
        for left in (1..=(1u64 << failures.min(5)).min(30)).rev() {
            report(News::Waiting(left));
            for _ in 0..10 {
                if stop.load(Relaxed) {
                    return Err(STOPPED.into());
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
    let data = std::fs::read(&part).map_err(|e| e.to_string())?;
    if blob_id(&data) != id {
        let _ = std::fs::remove_file(&part);
        return Err("checksum does not match, try again".into());
    }
    place(dir, name, &gunzip(&data)?)?;
    let _ = std::fs::remove_file(&part);
    Ok(())
}

/// Takes in a model file fetched some other way (.gz as published, or already unzipped).
pub fn import(dir: &Path, path: &Path) -> Result<&'static str, String> {
    const UNKNOWN: &str = "not one of the model files, or the download is incomplete";
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    let file = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let mut known = BASE.iter().chain(PACKS.iter());
    if data.starts_with(&[0x1f, 0x8b]) {
        let id = blob_id(&data);
        let pack = known.find(|p| p.2 == id).ok_or(UNKNOWN)?;
        place(dir, pack.0, &gunzip(&data)?)?;
        discard(dir, pack.0);
        return Ok(pack.0);
    }
    let pack = known.find(|p| p.0 == file && p.0.ends_with(".tzf") && data.starts_with(b"TZF")).ok_or(UNKNOWN)?;
    // a cut or damaged file must not take the place of a model that works: it has to load first
    if let Ok(vad) = std::fs::read(dir.join("silero_vad.onnx"))
        && tinyasr::Models::load(tinyasr::Files { asr: &data, vad: &vad }).is_err()
    {
        return Err("this model file is damaged or incomplete".into());
    }
    place(dir, pack.0, &data)?;
    discard(dir, pack.0);
    Ok(pack.0)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_flood_is_stopped_and_an_empty_file_is_no_model() {
        let stop = std::sync::atomic::AtomicBool::new(false);
        let mut out = Vec::new();
        assert!(super::receive(&[0u8; 100][..], &mut out, 0, 99, &stop, &|_| {}).is_err());
        assert!(super::receive(&[0u8; 100][..], &mut out, 0, 100, &stop, &|_| {}).is_ok());
        let empty = std::env::temp_dir().join(format!("dictagram-empty-{}", std::process::id()));
        std::fs::write(&empty, "").unwrap();
        assert!(!super::present(&empty));
        std::fs::remove_file(empty).unwrap();
    }

    /// Needs the installed speech detector: cargo test -- --ignored damaged
    #[test]
    #[ignore]
    fn a_damaged_import_leaves_the_working_model() {
        let dir = std::env::temp_dir().join(format!("dictagram-import-{}", std::process::id()));
        let models = dir.join("models");
        std::fs::create_dir_all(&models).unwrap();
        std::fs::copy(dictagram::models_dir().join("silero_vad.onnx"), models.join("silero_vad.onnx")).unwrap();
        std::fs::write(models.join("fa.tzf"), "the working one").unwrap();
        std::fs::write(dir.join("fa.tzf"), "TZF cut off").unwrap();
        assert!(super::import(&models, &dir.join("fa.tzf")).is_err());
        assert_eq!(std::fs::read_to_string(models.join("fa.tzf")).unwrap(), "the working one");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn blob_id_is_gits() {
        // `printf 'hello\n' | git hash-object --stdin`
        assert_eq!(super::blob_id(b"hello\n"), "ce013625030ba8dba906f756967f9e9ca394464a");
    }
}
