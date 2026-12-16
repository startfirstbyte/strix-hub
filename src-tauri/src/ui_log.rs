//! Errors the webview reports, written to the desktop log.
//!
//! The UI redacts private text before it sends a report. This module only keeps each report to one
//! bounded log line, whatever the webview sends.

const MAX_MESSAGE_BYTES: usize = 1_000;
const MAX_STACK_BYTES: usize = 4_000;
const MAX_ROUTE_BYTES: usize = 32;

/// Make `text` safe for one log line of at most `max_bytes`, cut on a character boundary.
/// Line breaks are written as `\n` and `\r`; other control characters become spaces.
fn one_line(text: &str, max_bytes: usize) -> String {
    let mut line = String::new();
    for c in text.chars() {
        let mut buffer = [0; 4];
        let piece: &str = match c {
            '\n' => "\\n",
            '\r' => "\\r",
            '\u{2028}' | '\u{2029}' => " ",
            c if c.is_control() => " ",
            c => c.encode_utf8(&mut buffer),
        };
        if line.len() + piece.len() > max_bytes {
            break;
        }
        line.push_str(piece);
    }
    line
}

/// Write one UI error to the log. `route` is the kind of the view that was open.
#[tauri::command]
pub(crate) fn log_ui_error(message: String, stack: String, route: String) {
    tracing::error!(
        event = "ui_error",
        route = %one_line(&route, MAX_ROUTE_BYTES),
        error = %one_line(&message, MAX_MESSAGE_BYTES),
        stack = %one_line(&stack, MAX_STACK_BYTES),
        "The UI reported an error"
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io,
        sync::{Arc, Mutex, PoisonError},
    };

    #[derive(Clone, Default)]
    struct Capture(Arc<Mutex<Vec<u8>>>);

    impl io::Write for Capture {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let mut buffer = lock_buffer(&self.0);
            buffer.extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "`lock_or_recover` is private to the Hub crate"
    )]
    fn lock_buffer(buffer: &Mutex<Vec<u8>>) -> std::sync::MutexGuard<'_, Vec<u8>> {
        buffer.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[test]
    fn line_breaks_and_control_characters_cannot_start_a_new_line() {
        assert_eq!(
            one_line("a\r\nb\tc\u{1b}[31md\u{2028}e\0", 100),
            "a\\r\\nb c [31md e "
        );
    }

    #[test]
    fn truncation_keeps_whole_characters_and_escapes() {
        assert_eq!(one_line("abcdef", 4), "abcd");
        // Each "é" is two bytes.
        assert_eq!(one_line("ééé", 5), "éé");
        assert_eq!(one_line("ab\ncd", 3), "ab");
    }

    #[test]
    fn a_report_is_one_bounded_line() {
        let capture = Capture::default();
        let writer = capture.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .finish();
        tracing::subscriber::with_default(subscriber, || {
            log_ui_error(
                format!("boom\n{}", "m".repeat(10_000)),
                format!("at a\nat b{}", "s".repeat(10_000)),
                "room".into(),
            );
        });

        let log = String::from_utf8(lock_buffer(&capture.0).clone()).unwrap();
        assert_eq!(log.lines().count(), 1, "{log}");
        for field in [
            "ERROR",
            "event=\"ui_error\"",
            "route=room",
            "error=boom\\nmmm",
            "stack=at a\\nat b",
        ] {
            assert!(log.contains(field), "missing {field} in {log}");
        }
        assert!(log.len() < MAX_MESSAGE_BYTES + MAX_STACK_BYTES + 300);
    }
}
