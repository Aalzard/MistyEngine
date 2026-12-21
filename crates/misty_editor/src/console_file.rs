//! Console text: the kept lines as plain text (Console ▸ Export / Copy All) and the log file
//! every line is written to as it is logged (`<Project>/Library/Logs/Console.log`).
//!
//! The Console keeps only its newest lines and cuts long ones; the log file has every line,
//! whole (up to [`MAX_FILE_MESSAGE`]), so a long output can be read or shared after the fact.
//! Each editor start moves the previous file to `Console-prev.log`; a file that grows past
//! [`MAX_FILE_BYTES`] is moved there too and a new one is started.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::console::{LogEntry, LogLevel};

/// A file past this size is moved to `Console-prev.log` and a new one started.
pub const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
/// Longest message written to the file (bytes); longer ones are cut.
pub const MAX_FILE_MESSAGE: usize = 1024 * 1024;

/// Where the Console log file of the project at `root` goes.
pub fn path_for(root: &Path) -> PathBuf {
    root.join("Library").join("Logs").join("Console.log")
}

/// The file the previous log is moved to.
pub fn previous_path(path: &Path) -> PathBuf {
    path.with_file_name("Console-prev.log")
}

fn level_name(level: LogLevel) -> &'static str {
    match level {
        LogLevel::Info => "Info",
        LogLevel::Warning => "Warning",
        LogLevel::Error => "Error",
    }
}

/// One line as text: `[12:03:04] Error: message`, the message's further lines indented by
/// four spaces, and a line break at the end.
pub fn format_line(time: &str, level: LogLevel, message: &str) -> String {
    let mut out = String::with_capacity(message.len() + 24);
    out.push('[');
    out.push_str(time);
    out.push_str("] ");
    out.push_str(level_name(level));
    out.push_str(": ");
    let mut lines = message.lines();
    out.push_str(lines.next().unwrap_or(""));
    out.push('\n');
    for l in lines {
        out.push_str("    ");
        out.push_str(l);
        out.push('\n');
    }
    out
}

/// The lines as text, oldest first (see [`format_line`]); taken-back lines are left out.
pub fn export<'a>(entries: impl IntoIterator<Item = &'a LogEntry>) -> String {
    entries
        .into_iter()
        .filter(|e| !e.retracted)
        .map(|e| format_line(&e.time, e.level, &e.message))
        .collect()
}

/// `YYYY-MM-DD HH:MM:SS UTC` for a Unix time.
pub fn utc_stamp(secs: u64) -> String {
    let (days, day) = (secs / 86_400, secs % 86_400);
    // Days since 1970-01-01 to a civil date (H. Hinnant's algorithm).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02} UTC",
        day / 3600,
        (day / 60) % 60,
        day % 60
    )
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// The open log file.
pub struct LogFile {
    path: PathBuf,
    out: Option<BufWriter<File>>,
    bytes: u64,
    /// The last write failed (reported once, then the file is left alone).
    pub failed: Option<String>,
}

impl LogFile {
    /// Start a new log at `path`: an older one there becomes `Console-prev.log`.
    pub fn open(path: PathBuf) -> Self {
        let mut f = Self {
            path,
            out: None,
            bytes: 0,
            failed: None,
        };
        f.start();
        f
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn start(&mut self) {
        self.out = None;
        self.bytes = 0;
        if let Some(dir) = self.path.parent()
            && let Err(e) = std::fs::create_dir_all(dir)
        {
            self.failed = Some(format!("{}: {e}", dir.display()));
            return;
        }
        if self.path.exists() {
            let _ = std::fs::rename(&self.path, previous_path(&self.path));
        }
        match File::create(&self.path) {
            Ok(file) => {
                self.out = Some(BufWriter::new(file));
                let head = format!(
                    "Misty Engine {} console log, started {}\n",
                    env!("CARGO_PKG_VERSION"),
                    utc_stamp(now_secs())
                );
                self.write_raw(&head);
            }
            Err(e) => self.failed = Some(format!("{}: {e}", self.path.display())),
        }
    }

    fn write_raw(&mut self, text: &str) {
        let Some(out) = self.out.as_mut() else {
            return;
        };
        if let Err(e) = out.write_all(text.as_bytes()) {
            self.failed = Some(format!("{}: {e}", self.path.display()));
            self.out = None;
            return;
        }
        self.bytes += text.len() as u64;
    }

    /// Append a line. Errors are written through at once (the editor may be about to crash);
    /// other lines wait in the buffer for [`LogFile::flush`] or a full buffer.
    pub fn write(&mut self, time: &str, level: LogLevel, message: &str) {
        if self.out.is_none() {
            return;
        }
        let message = if message.len() > MAX_FILE_MESSAGE {
            let mut cut = MAX_FILE_MESSAGE;
            while !message.is_char_boundary(cut) {
                cut -= 1;
            }
            &message[..cut]
        } else {
            message
        };
        let line = format_line(time, level, message);
        if self.bytes + line.len() as u64 > MAX_FILE_BYTES {
            self.flush();
            self.start();
        }
        self.write_raw(&line);
        if level == LogLevel::Error {
            self.flush();
        }
    }

    pub fn flush(&mut self) {
        if let Some(out) = self.out.as_mut()
            && let Err(e) = out.flush()
        {
            self.failed = Some(format!("{}: {e}", self.path.display()));
            self.out = None;
        }
    }
}

#[cfg(test)]
#[path = "console_file_tests.rs"]
mod tests;
