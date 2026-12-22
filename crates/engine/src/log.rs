//! Engine log file (rotated at 5 MiB). Never write URLs with query strings, headers or tokens.

use std::io::Write;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

static LOG: OnceLock<Mutex<Option<std::fs::File>>> = OnceLock::new();

pub fn init(path: &Path) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if std::fs::metadata(path)
        .map(|m| m.len() > 5 * 1024 * 1024)
        .unwrap_or(false)
    {
        let _ = std::fs::rename(path, path.with_extension("log.1"));
    }
    let f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .ok();
    let _ = LOG.set(Mutex::new(f));
}

pub fn write(msg: String) {
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let line = format!("{t} [{}] {msg}\n", std::process::id());
    if let Some(m) = LOG.get()
        && let Some(f) = m.lock().unwrap().as_mut()
    {
        let _ = f.write_all(line.as_bytes());
    }
    if cfg!(debug_assertions) {
        eprint!("engine: {line}");
    }
}

#[macro_export]
macro_rules! elog {
    ($($t:tt)*) => { $crate::log::write(format!($($t)*)) };
}
