//! Minimal synchronous TLS/HTTPS and RFC 6455 WebSocket client using `rustls`.

use super::crypto::random_bytes;
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use ring::digest::{digest, SHA1_FOR_LEGACY_USE_ONLY};
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};
use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const MAX_HTTP_HEADER_BYTES: usize = 64 * 1024;
const MAX_HTTP_BODY_BYTES: usize = 1024 * 1024;
const MAX_WS_FRAME_BYTES: usize = 4 * 1024 * 1024;

type TlsStream = StreamOwned<ClientConnection, TcpStream>;

enum Transport {
    Plain(TcpStream),
    Tls(Box<TlsStream>),
}

impl Read for Transport {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Plain(s) => s.read(buf),
            Self::Tls(s) => s.read(buf),
        }
    }
}

impl Write for Transport {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Plain(s) => s.write(buf),
            Self::Tls(s) => s.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Plain(s) => s.flush(),
            Self::Tls(s) => s.flush(),
        }
    }
}

impl Transport {
    fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        match self {
            Self::Plain(s) => s.set_read_timeout(timeout),
            Self::Tls(s) => s.sock.set_read_timeout(timeout),
        }
    }

    fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        match self {
            Self::Plain(s) => s.set_write_timeout(timeout),
            Self::Tls(s) => s.sock.set_write_timeout(timeout),
        }
    }

    fn shutdown(&self) {
        let tcp = match self {
            Self::Plain(s) => s,
            Self::Tls(s) => &s.sock,
        };
        let _ = tcp.shutdown(std::net::Shutdown::Both);
    }
}

fn tls_config() -> Arc<ClientConfig> {
    static CONFIG: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    Arc::clone(CONFIG.get_or_init(|| {
        let mut root_store = RootCertStore::empty();
        root_store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let cfg = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("rustls default protocol versions")
            .with_root_certificates(root_store)
            .with_no_client_auth();
        Arc::new(cfg)
    }))
}

#[derive(Debug, Clone)]
pub struct ParsedUrl {
    pub scheme: String,
    pub host: String,
    pub port: u16,
    pub path_and_query: String,
}

impl ParsedUrl {
    pub fn parse(url: &str) -> Result<Self, String> {
        // Strip fragment and redact query string from error messages.
        let without_frag = url.split('#').next().unwrap_or(url);
        let redacted = without_frag.split('?').next().unwrap_or(without_frag);
        let (scheme, rest) = without_frag
            .split_once("://")
            .ok_or_else(|| format!("invalid URL (missing scheme): {redacted}"))?;
        let scheme = scheme.to_ascii_lowercase();
        let default_port = match scheme.as_str() {
            "https" | "wss" => 443,
            "http" | "ws" => 80,
            other => return Err(format!("unsupported URL scheme: {other}")),
        };
        let split_at = rest.find(['/', '?']);
        let (authority, path_and_query) = match split_at {
            Some(idx) => {
                let tail = &rest[idx..];
                let pq = if tail.starts_with('/') {
                    tail.to_owned()
                } else {
                    format!("/{tail}")
                };
                (&rest[..idx], pq)
            }
            None => (rest, "/".to_owned()),
        };
        let (host, port) = if let Some(after_bracket) = authority.strip_prefix('[') {
            let (ipv6, tail) = after_bracket
                .split_once(']')
                .ok_or_else(|| format!("invalid IPv6 host in URL: {redacted}"))?;
            let port = if tail.is_empty() {
                default_port
            } else if let Some(p) = tail.strip_prefix(':') {
                p.parse::<u16>()
                    .map_err(|_| format!("invalid port in URL: {redacted}"))?
            } else {
                return Err(format!("invalid IPv6 host suffix in URL: {redacted}"));
            };
            (ipv6.to_owned(), port)
        } else if let Some((h, p)) = authority.rsplit_once(':') {
            let port = p
                .parse::<u16>()
                .map_err(|_| format!("invalid port in URL: {redacted}"))?;
            (h.to_owned(), port)
        } else {
            (authority.to_owned(), default_port)
        };
        if host.is_empty() {
            return Err(format!("missing host in URL: {redacted}"));
        }
        Ok(Self {
            scheme,
            host,
            port,
            path_and_query,
        })
    }

    fn host_header(&self) -> String {
        let default_port = match self.scheme.as_str() {
            "https" | "wss" => 443,
            _ => 80,
        };
        let display_host = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        if self.port == default_port {
            display_host
        } else {
            format!("{display_host}:{}", self.port)
        }
    }

    fn is_tls(&self) -> bool {
        matches!(self.scheme.as_str(), "https" | "wss")
    }
}

fn connect_transport(url: &ParsedUrl, timeout: Duration) -> Result<Transport, String> {
    let addrs: Vec<_> = (url.host.as_str(), url.port)
        .to_socket_addrs()
        .map_err(|e| format!("DNS resolution failed for {}: {e}", url.host))?
        .collect();
    let deadline = Instant::now() + timeout;
    let mut last_err = None;
    let mut tcp = None;
    for addr in addrs {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        match TcpStream::connect_timeout(&addr, remaining) {
            Ok(stream) => {
                tcp = Some(stream);
                break;
            }
            Err(e) => last_err = Some(e),
        }
    }
    let tcp = tcp.ok_or_else(|| {
        format!(
            "TCP connect to {}:{} failed: {}",
            url.host,
            url.port,
            last_err
                .map(|e| e.to_string())
                .unwrap_or_else(|| "timed out".to_owned())
        )
    })?;
    let _ = tcp.set_nodelay(true);
    let _ = tcp.set_read_timeout(Some(timeout));
    let _ = tcp.set_write_timeout(Some(timeout));

    if !url.is_tls() {
        return Ok(Transport::Plain(tcp));
    }
    let server_name = ServerName::try_from(url.host.clone())
        .map_err(|e| format!("invalid TLS server name '{}': {e}", url.host))?;
    let conn = ClientConnection::new(tls_config(), server_name)
        .map_err(|e| format!("TLS init failed: {e}"))?;
    let mut tls = StreamOwned::new(conn, tcp);
    while tls.conn.is_handshaking() {
        tls.conn
            .complete_io(&mut tls.sock)
            .map_err(|e| format!("TLS handshake failed: {e}"))?;
    }
    Ok(Transport::Tls(Box::new(tls)))
}

struct HttpResponseHead {
    status_line: String,
    headers: Vec<(String, String)>,
    leftover: Vec<u8>,
}

fn read_http_response(transport: &mut Transport) -> Result<HttpResponseHead, String> {
    let mut buf = Vec::with_capacity(1024);
    let mut tmp = [0u8; 4096];
    let header_end = loop {
        if let Some(pos) = find_subslice(&buf, b"\r\n\r\n") {
            break pos;
        }
        if buf.len() >= MAX_HTTP_HEADER_BYTES {
            return Err("HTTP response header too large".to_owned());
        }
        let n = match transport.read(&mut tmp) {
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(format!("HTTP read failed: {e}")),
        };
        if n == 0 {
            return Err("HTTP connection closed before response headers".to_owned());
        }
        buf.extend_from_slice(&tmp[..n]);
    };

    let head = String::from_utf8_lossy(&buf[..header_end]);
    let leftover = buf[header_end + 4..].to_vec();
    let mut lines = head.split("\r\n");
    let status_line = lines
        .next()
        .ok_or_else(|| "empty HTTP status line".to_owned())?
        .to_owned();
    let mut headers = Vec::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.push((k.trim().to_ascii_lowercase(), v.trim().to_owned()));
        }
    }
    Ok(HttpResponseHead {
        status_line,
        headers,
        leftover,
    })
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn header_value<'a>(headers: &'a [(String, String)], key: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v.as_str())
}

/// Attempt to decode a complete HTTP `chunked` body.
///
/// Returns `Ok(None)` when more bytes are needed from the socket.
fn try_decode_chunked(mut data: &[u8]) -> Result<Option<Vec<u8>>, String> {
    let mut out = Vec::new();
    loop {
        let Some(pos) = find_subslice(data, b"\r\n") else {
            return Ok(None);
        };
        let size_str = std::str::from_utf8(&data[..pos])
            .map_err(|_| "invalid HTTP chunk size encoding")?
            .split(';')
            .next()
            .unwrap_or("")
            .trim();
        let size = usize::from_str_radix(size_str, 16)
            .map_err(|_| format!("invalid HTTP chunk size: {size_str}"))?;
        data = &data[pos + 2..];
        if size == 0 {
            // Wait for empty trailer terminator ("\r\n") or trailer section ending in "\r\n\r\n".
            if data.starts_with(b"\r\n") || find_subslice(data, b"\r\n\r\n").is_some() {
                return Ok(Some(out));
            }
            return Ok(None);
        }
        let needed = size
            .checked_add(2)
            .ok_or_else(|| "HTTP chunk size overflow".to_owned())?;
        if data.len() < needed {
            return Ok(None);
        }
        if &data[size..needed] != b"\r\n" {
            return Err("malformed HTTP chunk terminator".to_owned());
        }
        if out.len().saturating_add(size) > MAX_HTTP_BODY_BYTES {
            return Err("HTTP response body exceeds 1 MB".to_owned());
        }
        out.extend_from_slice(&data[..size]);
        data = &data[needed..];
    }
}

/// Perform a simple synchronous HTTPS/HTTP POST request returning the response body.
pub fn https_post_bytes(
    url: &str,
    content_type: &str,
    body: &[u8],
    timeout: Duration,
) -> Result<Vec<u8>, String> {
    let parsed = ParsedUrl::parse(url)?;
    let mut transport = connect_transport(&parsed, timeout)?;
    let req = format!(
        "POST {} HTTP/1.1\r\nHost: {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        parsed.path_and_query,
        parsed.host_header(),
        content_type,
        body.len()
    );
    transport
        .write_all(req.as_bytes())
        .and_then(|_| transport.write_all(body))
        .and_then(|_| transport.flush())
        .map_err(|e| format!("HTTP POST write failed: {e}"))?;

    let HttpResponseHead {
        status_line,
        headers,
        leftover: mut raw_body,
    } = read_http_response(&mut transport)?;
    let status_code = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);

    let mut tmp = [0u8; 4096];
    let is_chunked = header_value(&headers, "transfer-encoding")
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
    // RFC 9112: ignore Content-Length when Transfer-Encoding: chunked is present.
    let content_length = if is_chunked {
        None
    } else {
        header_value(&headers, "content-length").and_then(|v| v.parse::<usize>().ok())
    };
    if let Some(len) = content_length {
        if len > MAX_HTTP_BODY_BYTES {
            return Err("HTTP response body exceeds 1 MB".to_owned());
        }
    }

    let payload = if is_chunked {
        loop {
            if let Some(decoded) = try_decode_chunked(&raw_body)? {
                break decoded;
            }
            if raw_body.len() > MAX_HTTP_BODY_BYTES {
                return Err("HTTP chunked response exceeds 1 MB".to_owned());
            }
            match transport.read(&mut tmp) {
                Ok(0) => return Err("truncated HTTP chunked response".to_owned()),
                Ok(n) => raw_body.extend_from_slice(&tmp[..n]),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(format!("HTTP body read failed: {e}")),
            }
        }
    } else {
        while content_length.is_none_or(|len| raw_body.len() < len) {
            if raw_body.len() > MAX_HTTP_BODY_BYTES {
                return Err("HTTP response body exceeds 1 MB".to_owned());
            }
            match transport.read(&mut tmp) {
                Ok(0) => break,
                Ok(n) => raw_body.extend_from_slice(&tmp[..n]),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e)
                    if e.kind() == io::ErrorKind::UnexpectedEof && content_length.is_none() =>
                {
                    break;
                }
                Err(e) => return Err(format!("HTTP body read failed: {e}")),
            }
        }
        if let Some(len) = content_length {
            if raw_body.len() < len {
                return Err("truncated HTTP response body".to_owned());
            }
            raw_body.truncate(len);
        }
        raw_body
    };
    transport.shutdown();

    if !(200..300).contains(&status_code) {
        return Err(format!("HTTP POST returned {status_line}"));
    }
    Ok(payload)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WsMessage {
    Binary(Vec<u8>),
    Text(String),
    Close,
}

pub struct WsClient {
    transport: Transport,
    rx_buf: Vec<u8>,
    frag_opcode: Option<u8>,
    frag_buf: Vec<u8>,
    closed: bool,
}

impl WsClient {
    pub fn connect(
        url: &str,
        extra_headers: &[(&str, &str)],
        timeout: Duration,
    ) -> Result<Self, String> {
        let parsed = ParsedUrl::parse(url)?;
        if !matches!(parsed.scheme.as_str(), "ws" | "wss") {
            return Err(format!("WebSocket URL must use ws:// or wss://: {url}"));
        }
        let mut transport = connect_transport(&parsed, timeout)?;

        let mut key_bytes = [0u8; 16];
        random_bytes(&mut key_bytes).map_err(str::to_owned)?;
        let ws_key = BASE64.encode(key_bytes);

        let mut req = format!(
            "GET {} HTTP/1.1\r\nHost: {}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {}\r\nSec-WebSocket-Version: 13\r\n",
            parsed.path_and_query,
            parsed.host_header(),
            ws_key
        );
        for (k, v) in extra_headers {
            req.push_str(k);
            req.push_str(": ");
            req.push_str(v);
            req.push_str("\r\n");
        }
        req.push_str("\r\n");

        transport
            .write_all(req.as_bytes())
            .and_then(|_| transport.flush())
            .map_err(|e| format!("WebSocket handshake write failed: {e}"))?;

        let HttpResponseHead {
            status_line,
            headers,
            leftover,
        } = read_http_response(&mut transport)?;
        if !status_line.contains(" 101 ") && !status_line.ends_with(" 101") {
            return Err(format!("WebSocket handshake rejected: {status_line}"));
        }

        let expected = ws_accept_key(&ws_key);
        let actual = header_value(&headers, "sec-websocket-accept").unwrap_or("");
        if actual != expected {
            return Err("WebSocket handshake invalid Sec-WebSocket-Accept".to_owned());
        }

        // Switch to short read polling so the single session thread stays responsive to Stop/Cancel.
        let _ = transport.set_read_timeout(Some(Duration::from_millis(15)));
        let _ = transport.set_write_timeout(Some(timeout));

        Ok(Self {
            transport,
            rx_buf: leftover,
            frag_opcode: None,
            frag_buf: Vec::new(),
            closed: false,
        })
    }

    pub fn send_binary(&mut self, data: &[u8]) -> Result<(), String> {
        self.send_frame(0x02, data)
    }

    pub fn send_pong(&mut self, data: &[u8]) -> Result<(), String> {
        self.send_frame(0x0a, data)
    }

    pub fn close(&mut self) {
        if !self.closed {
            let _ = self.send_frame(0x08, &[]);
            self.closed = true;
            self.transport.shutdown();
        }
    }

    fn send_frame(&mut self, opcode: u8, payload: &[u8]) -> Result<(), String> {
        if self.closed {
            return Err("WebSocket connection is closed".to_owned());
        }
        if payload.len() > MAX_WS_FRAME_BYTES {
            return Err("WebSocket frame exceeds 4 MB".to_owned());
        }
        let mut frame = Vec::with_capacity(payload.len() + 14);
        frame.push(0x80 | (opcode & 0x0f));
        let len = payload.len();
        if len < 126 {
            frame.push(0x80 | len as u8);
        } else if len <= 0xffff {
            frame.push(0x80 | 126);
            frame.extend_from_slice(&(len as u16).to_be_bytes());
        } else {
            frame.push(0x80 | 127);
            frame.extend_from_slice(&(len as u64).to_be_bytes());
        }
        let mut mask = [0u8; 4];
        random_bytes(&mut mask).map_err(str::to_owned)?;
        frame.extend_from_slice(&mask);
        for (i, &b) in payload.iter().enumerate() {
            frame.push(b ^ mask[i & 3]);
        }
        self.transport
            .write_all(&frame)
            .and_then(|_| self.transport.flush())
            .map_err(|e| format!("WebSocket write failed: {e}"))
    }

    /// Non-blocking-friendly poll for the next complete WebSocket message.
    ///
    /// Returns `Ok(None)` when the 15ms read timeout elapses with no complete frame yet.
    pub fn poll_message(&mut self) -> Result<Option<WsMessage>, String> {
        if self.closed {
            return Ok(Some(WsMessage::Close));
        }
        loop {
            if let Some((fin, opcode, payload)) = self.try_take_frame()? {
                match opcode {
                    0x09 => {
                        let _ = self.send_pong(&payload);
                    }
                    0x0a => {
                        // Ignore Pong
                    }
                    0x08 => {
                        self.closed = true;
                        self.transport.shutdown();
                        return Ok(Some(WsMessage::Close));
                    }
                    0x01 | 0x02 => {
                        if fin {
                            return Ok(Some(if opcode == 0x01 {
                                WsMessage::Text(String::from_utf8_lossy(&payload).into_owned())
                            } else {
                                WsMessage::Binary(payload)
                            }));
                        }
                        self.frag_opcode = Some(opcode);
                        self.frag_buf = payload;
                    }
                    0x00 => {
                        if let Some(op) = self.frag_opcode {
                            if self.frag_buf.len() + payload.len() > MAX_WS_FRAME_BYTES {
                                return Err("fragmented WebSocket message exceeds 4 MB".to_owned());
                            }
                            self.frag_buf.extend_from_slice(&payload);
                            if fin {
                                let op = self.frag_opcode.take().unwrap_or(op);
                                let full = std::mem::take(&mut self.frag_buf);
                                return Ok(Some(if op == 0x01 {
                                    WsMessage::Text(String::from_utf8_lossy(&full).into_owned())
                                } else {
                                    WsMessage::Binary(full)
                                }));
                            }
                        }
                    }
                    _ => {}
                }
                continue;
            }

            let mut tmp = [0u8; 4096];
            match self.transport.read(&mut tmp) {
                Ok(0) => {
                    self.closed = true;
                    return Ok(Some(WsMessage::Close));
                }
                Ok(n) => {
                    self.rx_buf.extend_from_slice(&tmp[..n]);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {
                    // TLS peer closed TCP without sending close_notify.
                    self.closed = true;
                    return Ok(Some(WsMessage::Close));
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    return Ok(None);
                }
                Err(e) => return Err(format!("WebSocket read failed: {e}")),
            }
        }
    }

    fn try_take_frame(&mut self) -> Result<Option<(bool, u8, Vec<u8>)>, String> {
        if self.rx_buf.len() < 2 {
            return Ok(None);
        }
        let b0 = self.rx_buf[0];
        let b1 = self.rx_buf[1];
        let fin = (b0 & 0x80) != 0;
        let opcode = b0 & 0x0f;
        let masked = (b1 & 0x80) != 0;
        let mut offset = 2usize;
        let mut len = (b1 & 0x7f) as usize;
        if len == 126 {
            if self.rx_buf.len() < offset + 2 {
                return Ok(None);
            }
            len = u16::from_be_bytes([self.rx_buf[offset], self.rx_buf[offset + 1]]) as usize;
            offset += 2;
        } else if len == 127 {
            if self.rx_buf.len() < offset + 8 {
                return Ok(None);
            }
            let raw = u64::from_be_bytes(
                self.rx_buf[offset..offset + 8]
                    .try_into()
                    .expect("slice len"),
            );
            if raw > MAX_WS_FRAME_BYTES as u64 {
                return Err("WebSocket frame exceeds 4 MB".to_owned());
            }
            len = raw as usize;
            offset += 8;
        }
        if len > MAX_WS_FRAME_BYTES {
            return Err("WebSocket frame exceeds 4 MB".to_owned());
        }
        let mask = if masked {
            if self.rx_buf.len() < offset + 4 {
                return Ok(None);
            }
            let m = [
                self.rx_buf[offset],
                self.rx_buf[offset + 1],
                self.rx_buf[offset + 2],
                self.rx_buf[offset + 3],
            ];
            offset += 4;
            Some(m)
        } else {
            None
        };
        if self.rx_buf.len() < offset + len {
            return Ok(None);
        }
        let mut payload = self.rx_buf[offset..offset + len].to_vec();
        self.rx_buf.drain(..offset + len);
        if let Some(m) = mask {
            for (i, b) in payload.iter_mut().enumerate() {
                *b ^= m[i & 3];
            }
        }
        Ok(Some((fin, opcode, payload)))
    }
}

impl Drop for WsClient {
    fn drop(&mut self) {
        self.close();
    }
}

fn ws_accept_key(client_key: &str) -> String {
    let mut input = Vec::with_capacity(client_key.len() + WS_GUID.len());
    input.extend_from_slice(client_key.as_bytes());
    input.extend_from_slice(WS_GUID.as_bytes());
    let d = digest(&SHA1_FOR_LEGACY_USE_ONLY, &input);
    BASE64.encode(d.as_ref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_urls_and_computes_rfc6455_accept() {
        let u = ParsedUrl::parse("wss://example.com/ocean/api/v1/ws?a=1").expect("parse");
        assert_eq!(u.scheme, "wss");
        assert_eq!(u.host, "example.com");
        assert_eq!(u.port, 443);
        assert_eq!(u.path_and_query, "/ocean/api/v1/ws?a=1");

        // RFC 6455 §1.3 test vector
        assert_eq!(
            ws_accept_key("dGhlIHNhbXBsZSBub25jZQ=="),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );

        let no_slash = ParsedUrl::parse("wss://example.com?device_id=1#frag").expect("no slash");
        assert_eq!(no_slash.host, "example.com");
        assert_eq!(no_slash.path_and_query, "/?device_id=1");

        let v6 = ParsedUrl::parse("wss://[::1]:8443/ws").expect("ipv6");
        assert_eq!(v6.host, "::1");
        assert_eq!(v6.host_header(), "[::1]:8443");
        assert!(ParsedUrl::parse("wss://[::1]oops/ws").is_err());

        // Redact query parameters from error messages
        let err = ParsedUrl::parse("ftp://example.com/ws?device_id=secret").unwrap_err();
        assert!(!err.contains("secret"));
    }

    #[test]
    fn chunked_decoder_handles_boundaries_and_rejects_malformed() {
        assert_eq!(
            try_decode_chunked(b"5;ext=1\r\nhello\r\n0\r\n\r\n").unwrap(),
            Some(b"hello".to_vec())
        );
        assert_eq!(
            try_decode_chunked(b"2\r\nhi\r\n0\r\nX-Trailer: 1\r\n\r\n").unwrap(),
            Some(b"hi".to_vec())
        );
        assert_eq!(try_decode_chunked(b"5\r\nhel").unwrap(), None);
        assert_eq!(try_decode_chunked(b"2\r\nhi\r\n0\r\n").unwrap(), None);
        assert!(try_decode_chunked(b"2\r\nhiXX").is_err());
        assert!(try_decode_chunked(b"ffffffffffffffff\r\n").is_err());
    }

    #[test]
    fn roundtrips_plain_websocket_echo() {
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let server = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().expect("accept");
            let mut buf = [0u8; 1024];
            let n = sock.read(&mut buf).expect("read req");
            let req = String::from_utf8_lossy(&buf[..n]);
            let key = req
                .lines()
                .find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    k.eq_ignore_ascii_case("sec-websocket-key")
                        .then(|| v.trim().to_owned())
                })
                .expect("ws key");
            let accept = ws_accept_key(&key);
            let resp = format!(
                "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
            );
            sock.write_all(resp.as_bytes()).expect("write 101");

            // Read masked binary frame from client (small payload < 126)
            let mut hdr = [0u8; 6];
            sock.read_exact(&mut hdr).expect("read hdr");
            let len = (hdr[1] & 0x7f) as usize;
            let mask = &hdr[2..6];
            let mut payload = vec![0u8; len];
            sock.read_exact(&mut payload).expect("read body");
            for (i, b) in payload.iter_mut().enumerate() {
                *b ^= mask[i & 3];
            }
            // Send unmasked echo back
            let mut reply = vec![0x82, payload.len() as u8];
            reply.extend_from_slice(&payload);
            sock.write_all(&reply).expect("write echo");
        });

        let url = format!("ws://127.0.0.1:{port}/test");
        let mut client = WsClient::connect(&url, &[], Duration::from_secs(2)).expect("connect");
        client.send_binary(b"ping-bytes").expect("send");
        let msg = loop {
            if let Some(m) = client.poll_message().expect("poll") {
                break m;
            }
        };
        assert_eq!(msg, WsMessage::Binary(b"ping-bytes".to_vec()));
        server.join().expect("server");
    }
}
