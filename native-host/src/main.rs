//! `goliath-native-host` entry point.
//!
//! stdout carries only native messaging frames (4-byte little-endian length +
//! JSON). All diagnostics go to stderr and are intentionally terse: never log
//! message bodies, cookies or bearer tokens.

#![forbid(unsafe_code)]

use std::io::{self, BufReader, BufWriter, Write};

use goliath_native_host::frame::run_loop;
use goliath_native_host::host::Host;
use serde_json::Value;

/// Write one diagnostic line to stderr. Never panics (unlike `eprintln!`) if
/// stderr is unavailable, and never touches stdout.
fn log_line(line: &str) {
    let mut stderr = io::stderr().lock();
    let _ = writeln!(stderr, "[goliath-native-host] {line}");
}

fn main() {
    // Native messaging launches us with pipes on stdin/stdout. Keep the
    // default console subsystem (Chrome handles it reliably on Windows and it
    // never shows a window when launched by the browser).
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = BufReader::new(stdin.lock());
    let mut writer = BufWriter::new(stdout.lock());

    let mut host = Host::from_env();

    let mut handler = |message: &Value| {
        let mut log = |line: &str| log_line(line);
        host.dispatch(message, &mut log)
    };
    let mut log = |line: &str| log_line(line);

    run_loop(&mut reader, &mut writer, &mut handler, &mut log);
}
