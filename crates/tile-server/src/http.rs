//! The HTTP/1.1 that this service needs, and nothing else.
//!
//! Requests are read to the end of the headers, then `Content-Length` bytes of
//! body; every response is `Connection: close`, because a tile render is one
//! question and one answer and keeping the socket alive buys nothing.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpStream;

use tile_core::json::Json;

/// Largest header block and body this service will read. A tile fragment is
/// HTML; a paste is text. 8 MiB is far past both and keeps one client from
/// pinning a worker thread's memory.
const MAX_HEADERS: usize = 64 * 1024;
const MAX_BODY: usize = 8 * 1024 * 1024;

pub struct Request {
    pub method: String,
    pub path: String,
    pub query_string: String,
    pub headers: BTreeMap<String, String>,
    pub body: String,
}

impl Request {
    pub fn query(&self, key: &str) -> Option<String> {
        self.query_string.split('&').find_map(|pair| {
            let (k, v) = pair.split_once('=')?;
            if percent_decode(k) == key {
                Some(percent_decode(v))
            } else {
                None
            }
        })
    }

    pub fn content_type(&self) -> String {
        self.headers
            .get("content-type")
            .cloned()
            .unwrap_or_default()
    }
}

pub struct Response {
    pub status: u16,
    pub content_type: String,
    pub body: Vec<u8>,
    pub headers: Vec<(String, String)>,
}

impl Response {
    pub fn json(status: u16, value: Json) -> Response {
        Response::bytes(status, "application/json", value.dump().into_bytes())
    }

    pub fn text(status: u16, text: String) -> Response {
        Response::bytes(status, "text/plain; charset=utf-8", text.into_bytes())
    }

    pub fn html(status: u16, html: String) -> Response {
        Response::bytes(status, "text/html; charset=utf-8", html.into_bytes())
    }

    pub fn bytes(status: u16, content_type: &str, body: Vec<u8>) -> Response {
        Response {
            status,
            content_type: content_type.to_string(),
            body,
            headers: Vec::new(),
        }
    }

    pub fn with_header(mut self, name: &str, value: &str) -> Response {
        self.headers.push((name.to_string(), value.to_string()));
        self
    }

    fn reason(&self) -> &'static str {
        match self.status {
            200 => "OK",
            302 => "Found",
            307 => "Temporary Redirect",
            400 => "Bad Request",
            404 => "Not Found",
            405 => "Method Not Allowed",
            413 => "Payload Too Large",
            503 => "Service Unavailable",
            _ => "OK",
        }
    }
}

/// Read one request. `Ok(None)` is a client that connected and left before
/// sending anything, which is not an error worth a 400.
pub fn read_request(stream: &mut TcpStream) -> Result<Option<Request>, String> {
    let mut buffer: Vec<u8> = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        if let Some(index) = find_headers_end(&buffer) {
            break index;
        }
        if buffer.len() > MAX_HEADERS {
            return Err("header block too large".to_string());
        }
        match stream.read(&mut chunk) {
            Ok(0) => {
                return if buffer.is_empty() {
                    Ok(None)
                } else {
                    Err("connection closed inside the headers".to_string())
                }
            }
            Ok(n) => buffer.extend_from_slice(&chunk[..n]),
            Err(error) => return Err(format!("read: {error}")),
        }
    };

    let head = String::from_utf8_lossy(&buffer[..header_end]).into_owned();
    let mut lines = head.split("\r\n");
    let request_line = lines.next().ok_or("empty request")?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next().ok_or("no method")?.to_ascii_uppercase();
    let target = parts.next().ok_or("no target")?.to_string();
    let (path, query_string) = match target.split_once('?') {
        Some((path, query)) => (path.to_string(), query.to_string()),
        None => (target, String::new()),
    };

    let mut headers = BTreeMap::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }

    let content_length: usize = headers
        .get("content-length")
        .map(|value| value.parse().unwrap_or(0))
        .unwrap_or(0);
    if content_length > MAX_BODY {
        return Err(format!("body of {content_length} bytes is over the limit"));
    }

    let mut body = buffer[header_end + 4..].to_vec();
    while body.len() < content_length {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => body.extend_from_slice(&chunk[..n]),
            Err(error) => return Err(format!("read body: {error}")),
        }
    }
    body.truncate(content_length);

    Ok(Some(Request {
        method,
        path,
        query_string,
        headers,
        body: String::from_utf8_lossy(&body).into_owned(),
    }))
}

pub fn write_response(stream: &mut TcpStream, response: &Response) -> std::io::Result<()> {
    let mut head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\nX-Content-Type-Options: nosniff\r\n",
        response.status,
        response.reason(),
        response.content_type,
        response.body.len()
    );
    for (name, value) in &response.headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;
    stream.write_all(&response.body)
}

fn find_headers_end(buffer: &[u8]) -> Option<usize> {
    buffer.windows(4).position(|window| window == b"\r\n\r\n")
}

/// `%20` and `+` in a query value; the path is not decoded because the router
/// splits it on `/` and a decoded `%2F` must not become a segment boundary.
fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                let hex = &input[i + 1..i + 3];
                match u8::from_str_radix(hex, 16) {
                    Ok(byte) => {
                        out.push(byte);
                        i += 3;
                    }
                    Err(_) => {
                        out.push(bytes[i]);
                        i += 1;
                    }
                }
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            byte => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_a_query_value() {
        assert_eq!(percent_decode("a%2Fb+c"), "a/b c");
        assert_eq!(percent_decode("plain"), "plain");
        assert_eq!(percent_decode("%ZZ"), "%ZZ");
    }
}
