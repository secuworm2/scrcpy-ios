//! Minimal WebDriverAgent client (plain HTTP/1.1 over TcpStream, no dependencies).
//! WDA is reached through `ios forward <port> 8100` on 127.0.0.1.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

pub struct Wda {
    addr: String,
}

impl Wda {
    pub fn new(port: u16) -> Self {
        Wda { addr: format!("127.0.0.1:{port}") }
    }

    fn request(&self, method: &str, path: &str, body: Option<&str>, timeout: Duration) -> Result<(u16, String), String> {
        let sock = self.addr.parse().map_err(|e| format!("bad address {}: {e}", self.addr))?;
        let mut stream = TcpStream::connect_timeout(&sock, Duration::from_secs(3)).map_err(|e| format!("connect: {e}"))?;
        stream.set_read_timeout(Some(timeout)).ok();
        stream.set_write_timeout(Some(timeout)).ok();
        let body = body.unwrap_or("");
        let req = format!(
            "{method} {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            self.addr,
            body.len()
        );
        stream.write_all(req.as_bytes()).map_err(|e| format!("write: {e}"))?;
        let raw = read_response(&mut stream)?;
        parse_response(&raw)
    }

    /// True when `GET /status` answers with `"ready": true`.
    pub fn is_ready(&self) -> bool {
        matches!(self.request("GET", "/status", None, Duration::from_secs(3)), Ok((200, b)) if json_bool(&b, "ready") == Some(true))
    }

    pub fn create_session(&self) -> Result<String, String> {
        let (code, body) = self.request("POST", "/session", Some("{\"capabilities\":{}}"), Duration::from_secs(30))?;
        if code != 200 {
            return Err(format!("POST /session -> HTTP {code}"));
        }
        json_str(&body, "sessionId").ok_or_else(|| "no sessionId in response".to_string())
    }

    /// Stop WDA from waiting for the app to become idle before/after every action (halves tap latency).
    pub fn apply_fast_settings(&self, sid: &str) {
        let body = "{\"settings\":{\"waitForIdleTimeout\":0,\"animationCoolOffTimeout\":0,\"snapshotMaxDepth\":1}}";
        let _ = self.request("POST", &format!("/session/{sid}/appium/settings"), Some(body), Duration::from_secs(10));
    }

    /// Screen size in points (the coordinate space of touch actions).
    pub fn window_size(&self, sid: &str) -> Result<(f64, f64), String> {
        let (code, body) = self.request("GET", &format!("/session/{sid}/window/size"), None, Duration::from_secs(5))?;
        if code != 200 {
            return Err(format!("window/size -> HTTP {code}"));
        }
        match (json_num(&body, "width"), json_num(&body, "height")) {
            (Some(w), Some(h)) if w > 0.0 && h > 0.0 => Ok((w, h)),
            _ => Err("no window size in response".into()),
        }
    }

    /// Touch down at (x, y), hold for `hold_ms`, release.
    pub fn tap(&self, sid: &str, x: f64, y: f64, hold_ms: u32) -> Result<(), String> {
        let actions = format!(
            "{{\"type\":\"pointerMove\",\"duration\":0,\"x\":{x:.1},\"y\":{y:.1}}},\
             {{\"type\":\"pointerDown\",\"button\":0}},\
             {{\"type\":\"pause\",\"duration\":{hold_ms}}},\
             {{\"type\":\"pointerUp\",\"button\":0}}"
        );
        self.perform(sid, &actions)
    }

    /// Touch down at (x1, y1), drag to (x2, y2) over `duration_ms`, release.
    pub fn swipe(&self, sid: &str, x1: f64, y1: f64, x2: f64, y2: f64, duration_ms: u32) -> Result<(), String> {
        let actions = format!(
            "{{\"type\":\"pointerMove\",\"duration\":0,\"x\":{x1:.1},\"y\":{y1:.1}}},\
             {{\"type\":\"pointerDown\",\"button\":0}},\
             {{\"type\":\"pointerMove\",\"duration\":{duration_ms},\"x\":{x2:.1},\"y\":{y2:.1}}},\
             {{\"type\":\"pointerUp\",\"button\":0}}"
        );
        self.perform(sid, &actions)
    }

    fn perform(&self, sid: &str, pointer_actions: &str) -> Result<(), String> {
        let body = format!(
            "{{\"actions\":[{{\"type\":\"pointer\",\"id\":\"finger1\",\"parameters\":{{\"pointerType\":\"touch\"}},\"actions\":[{pointer_actions}]}}]}}"
        );
        let (code, resp) = self.request("POST", &format!("/session/{sid}/actions"), Some(&body), Duration::from_secs(20))?;
        if code == 200 {
            Ok(())
        } else {
            Err(format!("actions -> HTTP {code}: {}", resp.chars().take(200).collect::<String>()))
        }
    }
}

/// Reads exactly one HTTP response. WDA ignores `Connection: close` and keeps the socket open,
/// so the end of the response is found from Content-Length / chunked framing, not from EOF.
fn read_response(stream: &mut impl Read) -> Result<Vec<u8>, String> {
    let mut raw = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        if let Some(split) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&raw[..split]).to_ascii_lowercase();
            let body_start = split + 4;
            if let Some(len) = head
                .lines()
                .find_map(|l| l.strip_prefix("content-length:"))
                .and_then(|v| v.trim().parse::<usize>().ok())
            {
                if raw.len() >= body_start + len {
                    return Ok(raw);
                }
            } else if head.contains("transfer-encoding: chunked") {
                if raw[body_start..].ends_with(b"0\r\n\r\n") {
                    return Ok(raw);
                }
            } else if head.starts_with("http/1.1 204") || head.starts_with("http/1.1 304") {
                return Ok(raw);
            }
        }
        match stream.read(&mut chunk) {
            Ok(0) => return Ok(raw), // peer closed: whatever we have is the whole response
            Ok(n) => raw.extend_from_slice(&chunk[..n]),
            Err(e) => return Err(format!("read: {e}")),
        }
    }
}

fn parse_response(raw: &[u8]) -> Result<(u16, String), String> {
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").ok_or("malformed HTTP response")?;
    let head = String::from_utf8_lossy(&raw[..split]).to_string();
    let code = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse::<u16>().ok())
        .ok_or("bad HTTP status line")?;
    let body_raw = &raw[split + 4..];
    let chunked = head.to_ascii_lowercase().contains("transfer-encoding: chunked");
    let body = if chunked { dechunk(body_raw) } else { body_raw.to_vec() };
    Ok((code, String::from_utf8_lossy(&body).to_string()))
}

fn dechunk(mut data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let Some(eol) = data.windows(2).position(|w| w == b"\r\n") else { break };
        let size_str = String::from_utf8_lossy(&data[..eol]);
        let Ok(size) = usize::from_str_radix(size_str.split(';').next().unwrap_or("").trim(), 16) else { break };
        data = &data[eol + 2..];
        if size == 0 || data.len() < size {
            if size != 0 {
                out.extend_from_slice(data);
            }
            break;
        }
        out.extend_from_slice(&data[..size]);
        data = &data[size..];
        data = data.strip_prefix(b"\r\n").unwrap_or(data);
    }
    out
}

/// Returns the text after `"key":` with leading whitespace removed.
fn value_after<'a>(body: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("\"{key}\"");
    let at = body.find(&needle)? + needle.len();
    let rest = body[at..].trim_start().strip_prefix(':')?;
    Some(rest.trim_start())
}

fn json_str(body: &str, key: &str) -> Option<String> {
    let rest = value_after(body, key)?.strip_prefix('"')?;
    Some(rest[..rest.find('"')?].to_string())
}

fn json_bool(body: &str, key: &str) -> Option<bool> {
    let rest = value_after(body, key)?;
    if rest.starts_with("true") {
        Some(true)
    } else if rest.starts_with("false") {
        Some(false)
    } else {
        None
    }
}

fn json_num(body: &str, key: &str) -> Option<f64> {
    let rest = value_after(body, key)?;
    let end = rest.find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E'))).unwrap_or(rest.len());
    rest[..end].parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_session_and_size() {
        let b = r#"{"value":{"width":375,"height":667.5},"sessionId":"ABC-1"}"#;
        assert_eq!(json_str(b, "sessionId").as_deref(), Some("ABC-1"));
        assert_eq!(json_num(b, "width"), Some(375.0));
        assert_eq!(json_num(b, "height"), Some(667.5));
        assert_eq!(json_str(b, "missing"), None);
    }

    #[test]
    fn parses_pretty_printed_wda_status() {
        // WDA pretty-prints JSON with a space before the colon.
        let b = "{\n  \"value\" : {\n    \"state\" : \"success\",\n    \"ready\" : true\n  },\n  \"sessionId\" : \"X\"\n}";
        assert_eq!(json_bool(b, "ready"), Some(true));
        assert_eq!(json_bool("{\"ready\": false}", "ready"), Some(false));
        assert_eq!(json_str(b, "sessionId").as_deref(), Some("X"));
    }

    /// A reader that serves the response and then blocks like a keep-alive socket (errors instead of EOF).
    struct KeepAlive(std::io::Cursor<Vec<u8>>);
    impl Read for KeepAlive {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            match self.0.read(buf)? {
                0 => Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "would block")),
                n => Ok(n),
            }
        }
    }

    #[test]
    fn read_response_stops_at_content_length_without_eof() {
        let resp = b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello".to_vec();
        let raw = read_response(&mut KeepAlive(std::io::Cursor::new(resp))).unwrap();
        assert_eq!(parse_response(&raw).unwrap(), (200, "hello".to_string()));
        let chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n0\r\n\r\n".to_vec();
        let raw = read_response(&mut KeepAlive(std::io::Cursor::new(chunked))).unwrap();
        assert_eq!(parse_response(&raw).unwrap(), (200, "abc".to_string()));
    }

    #[test]
    fn parses_plain_and_chunked_responses() {
        let plain = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}";
        assert_eq!(parse_response(plain).unwrap(), (200, "{}".to_string()));
        let chunked = b"HTTP/1.1 404 Not Found\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n";
        assert_eq!(parse_response(chunked).unwrap(), (404, "hello world".to_string()));
    }
}
