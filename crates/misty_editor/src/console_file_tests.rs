//! Console text export and the Console log file (GitHub issue #30: a long output could not be
//! copied out of the Console).

use super::*;
use crate::console::{Console, LogLevel};

fn temp_dir(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("misty_console_file_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn a_line_as_text_indents_the_further_lines() {
    assert_eq!(
        format_line(
            "12:03:04",
            LogLevel::Error,
            "boom\nat Foo.cs:3\nat Bar.cs:9"
        ),
        "[12:03:04] Error: boom\n    at Foo.cs:3\n    at Bar.cs:9\n"
    );
    assert_eq!(
        format_line("00:00:00", LogLevel::Info, ""),
        "[00:00:00] Info: \n"
    );
}

#[test]
fn utc_stamps_are_calendar_dates() {
    assert_eq!(utc_stamp(0), "1970-01-01 00:00:00 UTC");
    // 2024-02-29 (a leap day) 13:45:07.
    assert_eq!(utc_stamp(1_709_214_307), "2024-02-29 13:45:07 UTC");
    assert_eq!(utc_stamp(1_766_275_200), "2025-12-21 00:00:00 UTC");
}

#[test]
fn export_has_every_kept_line_whatever_the_filters() {
    let mut c = Console::default();
    c.info("first");
    c.warn("second\nwith detail");
    c.log(LogLevel::Error, "third");
    // Panel filters and search don't change what is exported.
    c.show_info = false;
    c.search = "third".into();
    let text = c.export_text();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 4, "{text}");
    assert!(lines[0].ends_with("] Info: first"));
    assert!(lines[1].ends_with("] Warning: second"));
    assert_eq!(lines[2], "    with detail");
    assert!(lines[3].ends_with("] Error: third"));

    // A fixed compile error is taken back: not exported.
    c.set_compile_errors(["CS1002: ; expected"]);
    c.set_compile_errors(Vec::<String>::new());
    assert!(!c.export_text().contains("CS1002"));

    let dir = temp_dir("export");
    let path = dir.join("out.txt");
    assert_eq!(c.export_to(&path).unwrap(), 3);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), c.export_text());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn export_of_ten_thousand_lines_is_quick() {
    let mut c = Console::default();
    for i in 0..10_000 {
        c.info(format!("line {i} of a long output"));
    }
    let t = std::time::Instant::now();
    let text = c.export_text();
    assert_eq!(text.lines().count(), 10_000);
    assert!(text.contains("line 9999 of a long output"));
    assert!(t.elapsed().as_millis() < 500, "{:?}", t.elapsed());
}

#[test]
fn the_log_file_has_every_line_uncut_even_ones_the_console_dropped() {
    let dir = temp_dir("all_lines");
    let path = path_for(&dir);
    let mut c = Console::default();
    c.info("before the file opened");
    c.set_capacity(100);
    c.set_log_file(Some(path.clone()));
    assert_eq!(c.log_file(), Some(path.as_path()));
    for i in 0..1_000 {
        c.info(format!("line {i}"));
    }
    let long = "x".repeat(crate::console::MAX_MESSAGE * 2);
    c.info(long.clone());
    c.flush_log();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.starts_with("Misty Engine "), "{}", &text[..80]);
    assert!(text.contains("] Info: before the file opened\n"));
    assert!(
        text.contains("] Info: line 0\n"),
        "dropped from the Console, kept in the file"
    );
    assert!(text.contains("] Info: line 999\n"));
    assert!(
        text.contains(&long),
        "the file gets the line before the Console cuts it"
    );
    assert!(!c.export_text().contains("line 0\n"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn errors_reach_the_file_at_once() {
    let dir = temp_dir("errors");
    let path = path_for(&dir);
    let mut c = Console::default();
    c.set_log_file(Some(path.clone()));
    c.info("waits in the buffer");
    c.log(LogLevel::Error, "NullReferenceException");
    // No flush_log: the error wrote through (and the info line before it).
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("] Info: waits in the buffer\n"));
    assert!(text.contains("] Error: NullReferenceException\n"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_new_session_keeps_the_last_log_as_prev_and_off_stops_writing() {
    let dir = temp_dir("rotate");
    let path = path_for(&dir);
    let mut c = Console::default();
    c.set_log_file(Some(path.clone()));
    c.info("session one");
    c.set_log_file(None);
    assert_eq!(c.log_file(), None);
    c.info("not written");

    let mut c2 = Console::default();
    c2.set_log_file(Some(path.clone()));
    c2.info("session two");
    c2.flush_log();
    let now = std::fs::read_to_string(&path).unwrap();
    let prev = std::fs::read_to_string(previous_path(&path)).unwrap();
    assert!(now.contains("session two") && !now.contains("session one"));
    assert!(prev.contains("session one") && !prev.contains("not written"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_full_file_starts_again() {
    let dir = temp_dir("full");
    let path = dir.join("Console.log");
    let mut f = LogFile::open(path.clone());
    let big = "y".repeat(MAX_FILE_MESSAGE);
    // Just past the limit.
    for _ in 0..=(MAX_FILE_BYTES / MAX_FILE_MESSAGE as u64) {
        f.write("00:00:00", LogLevel::Info, &big);
    }
    f.write("00:00:01", LogLevel::Info, "after the restart");
    f.flush();
    let size = std::fs::metadata(&path).unwrap().len();
    assert!(size < MAX_FILE_BYTES, "{size}");
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .contains("after the restart")
    );
    assert!(std::fs::metadata(previous_path(&path)).unwrap().len() > MAX_FILE_BYTES / 2);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_folder_that_cant_be_made_is_reported_once() {
    let dir = temp_dir("blocked");
    // A file where the Logs folder should be.
    std::fs::write(dir.join("Library"), "not a folder").unwrap();
    let mut c = Console::default();
    c.set_log_file(Some(path_for(&dir)));
    assert_eq!(c.log_file(), None);
    assert!(
        c.last()
            .unwrap()
            .message
            .starts_with("Console log file could not be written")
    );
    let _ = std::fs::remove_dir_all(&dir);
}
