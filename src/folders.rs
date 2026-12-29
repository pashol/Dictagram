//! Choosing where the models live, and moving them there.
use std::path::{Path, PathBuf};

use dictagram::{models_choice, models_dir};

fn is_model(name: &str) -> bool {
    name.ends_with(".tzf") || name.ends_with(".gz.part") || ["silero_vad.onnx", "tinylid.bin", "tinypar.tpar"].contains(&name)
}

fn names(dir: &Path) -> Result<Vec<String>, String> {
    let list = std::fs::read_dir(dir).map_err(|e| e.to_string())?;
    Ok(list.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
}

/// Moves the model files to the chosen folder and remembers it. A folder that holds other
/// things gets a subfolder of its own, so nothing is mixed up.
pub fn relocate(chosen: &Path) -> Result<PathBuf, String> {
    let from = models_dir();
    let there = names(chosen)?;
    let to = if there.is_empty() || there.iter().any(|n| is_model(n)) { chosen.to_path_buf() } else { chosen.join("Dictagram models") };
    std::fs::create_dir_all(&to).map_err(|e| e.to_string())?;
    let same = from.canonicalize().ok().zip(to.canonicalize().ok()).is_some_and(|(a, b)| a == b);
    let mine: Vec<String> = if same { Vec::new() } else { names(&from).unwrap_or_default().into_iter().filter(|n| is_model(n)).collect() };
    let size = |p: &Path| std::fs::metadata(p).map(|m| m.len()).ok();
    for name in &mine {
        if size(&to.join(name)) != size(&from.join(name)) {
            std::fs::copy(from.join(name), to.join(name)).map_err(|e| format!("{name}: {e}"))?;
        }
    }
    let file = models_choice();
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(&file, to.display().to_string()).map_err(|e| e.to_string())?;
    // the old copies go only once the new place is in use
    for name in &mine {
        let _ = std::fs::remove_file(from.join(name));
    }
    Ok(to)
}
