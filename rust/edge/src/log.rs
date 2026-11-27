//! Structured logs for the edge.
//!
//! Logs carry only the method, the path without its query, the status, the duration and the peer
//! address. Cookies, authorization, WebSocket headers and query strings are never read into a log
//! record.

use std::fmt::Write as _;
use std::io::{self, Write as _};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use http::StatusCode;

#[derive(Clone)]
pub struct Logger {
    sink: Arc<dyn Fn(&str) + Send + Sync>,
}

impl Logger {
    pub fn new<F>(sink: F) -> Self
    where
        F: Fn(&str) + Send + Sync + 'static,
    {
        Self {
            sink: Arc::new(sink),
        }
    }

    pub fn stdout() -> Self {
        Self::new(|line| {
            let mut stdout = io::stdout().lock();
            let _ = writeln!(stdout, "{line}");
            let _ = stdout.flush();
        })
    }

    fn emit(&self, line: String) {
        (self.sink)(&line);
    }

    pub fn request(
        &self,
        method: &str,
        path: &str,
        status: StatusCode,
        elapsed: Duration,
        peer: SocketAddr,
    ) {
        let path = match path.find('?') {
            Some(index) => &path[..index],
            None => path,
        };
        self.emit(format!(
            "{{\"event\":\"request\",\"method\":\"{}\",\"path\":\"{}\",\"status\":{},\"duration_ms\":{},\"peer\":\"{}\"}}",
            json_escape(method),
            json_escape(path),
            status.as_u16(),
            elapsed.as_millis(),
            json_escape(&peer.ip().to_string()),
        ));
    }

    pub fn listening(&self, address: SocketAddr) {
        self.emit(format!(
            "{{\"event\":\"listening\",\"address\":\"{}\"}}",
            json_escape(&address.to_string())
        ));
    }

    pub fn check_ok(&self) {
        self.emit("{\"event\":\"check\",\"ok\":true}".to_string());
    }

    pub fn shutdown(&self) {
        self.emit("{\"event\":\"shutdown\"}".to_string());
    }

    pub fn error(&self, message: &str) {
        self.emit(format!(
            "{{\"event\":\"error\",\"message\":\"{}\"}}",
            json_escape(message)
        ));
    }
}

pub fn json_escape(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    for character in input.chars() {
        match character {
            '"' => output.push_str("\\\""),
            '\\' => output.push_str("\\\\"),
            '\n' => output.push_str("\\n"),
            '\r' => output.push_str("\\r"),
            '\t' => output.push_str("\\t"),
            character if character < ' ' => {
                let _ = write!(output, "\\u{:04x}", u32::from(character));
            }
            character => output.push(character),
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use http::StatusCode;

    use super::{Logger, json_escape};

    fn capture() -> (Logger, Arc<Mutex<Vec<String>>>) {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&lines);
        let logger = Logger::new(move |line| sink.lock().unwrap().push(line.to_string()));
        (logger, lines)
    }

    #[test]
    fn request_log_omits_query_strings_and_headers() {
        let (logger, lines) = capture();
        logger.request(
            "GET",
            "/health?token=super-secret",
            StatusCode::OK,
            Duration::from_millis(3),
            "127.0.0.1:4321".parse::<SocketAddr>().unwrap(),
        );
        let line = lines.lock().unwrap().join("\n");
        assert!(line.contains("\"path\":\"/health\""));
        assert!(line.contains("\"method\":\"GET\""));
        assert!(line.contains("\"status\":200"));
        assert!(line.contains("\"peer\":\"127.0.0.1\""));
        assert!(!line.contains("super-secret"));
        assert!(!line.contains("cookie"));
        assert!(!line.contains("authorization"));
        assert!(!line.contains("sec-websocket"));
    }

    #[test]
    fn json_escape_handles_quotes_backslashes_and_controls() {
        assert_eq!(json_escape("a\"b\\c\n\t\r"), "a\\\"b\\\\c\\n\\t\\r");
        assert_eq!(json_escape("é"), "é");
        assert_eq!(json_escape("\u{1}"), "\\u0001");
    }
}
