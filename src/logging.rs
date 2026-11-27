//! Donen dosya loggeri: 10 MB x 5 rotasyon.
//! HTML/body icerigi ASLA loglanmaz.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

const MAX_LOG_SIZE: u64 = 10 * 1024 * 1024;
const ROTATIONS: u32 = 5;

struct Logger {
    path: PathBuf,
    file: Mutex<File>,
}

static LOGGER: OnceLock<Logger> = OnceLock::new();

pub fn init(log_dir: &std::path::Path) {
    let _ = std::fs::create_dir_all(log_dir);
    let path = log_dir.join("atilla.log");
    let file = OpenOptions::new().create(true).append(true).open(&path);
    if let Ok(f) = file {
        let _ = LOGGER.set(Logger {
            path,
            file: Mutex::new(f),
        });
    }
}

pub fn log(level: &str, msg: &str) {
    let ts = chrono::Utc::now().to_rfc3339();
    let line = format!("[{ts}] [{level}] {msg}");
    eprintln!("{line}");
    if let Some(l) = LOGGER.get() {
        if let Ok(mut f) = l.file.lock() {
            let _ = writeln!(f, "{line}");
        }
        rotate_if_needed(l);
    }
}

pub fn info(msg: &str) {
    log("INFO", msg);
}
pub fn warn(msg: &str) {
    log("WARN", msg);
}
pub fn error(msg: &str) {
    log("ERROR", msg);
}

fn rotate_if_needed(l: &Logger) {
    let Ok(meta) = std::fs::metadata(&l.path) else { return };
    if meta.len() < MAX_LOG_SIZE {
        return;
    }
    // atilla.log -> atilla.log.1 -> ... -> atilla.log.5 silinir
    for i in (1..ROTATIONS).rev() {
        let from = l.path.with_extension(format!("log.{}", i));
        let to = l.path.with_extension(format!("log.{}", i + 1));
        let _ = std::fs::rename(&from, &to);
    }
    let _ = std::fs::rename(&l.path, l.path.with_extension("log.1"));
    if let Ok(f) = OpenOptions::new().create(true).append(true).open(&l.path) {
        *l.file.lock().unwrap() = f;
    }
}
