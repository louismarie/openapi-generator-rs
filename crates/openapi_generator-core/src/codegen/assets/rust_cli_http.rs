//! Zero-dependency, zero-unsafe HTTP/1.1 client built on `std::net::TcpStream`.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct HttpRequest {
    pub method: String,
    pub base_url: String,
    pub path: String,
    pub query: Vec<(String, String)>,
    pub headers: BTreeMap<String, String>,
    pub body: Option<Vec<u8>>,
    pub timeout_ms: u64,
}

#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub reason: String,
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
}

/// Percent-encode a string for URL path segments or query parameters (RFC 3986 unreserved set).
pub fn urlencode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for &b in input.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

/// Standard RFC 4648 Base64 encoding for `Authorization: Basic ...` headers.
pub fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let mut i = 0;
    while i < input.len() {
        let b0 = input[i];
        let b1 = if i + 1 < input.len() { input[i + 1] } else { 0 };
        let b2 = if i + 2 < input.len() { input[i + 2] } else { 0 };
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if i + 1 < input.len() {
            out.push(TABLE[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if i + 2 < input.len() {
            out.push(TABLE[(b2 & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        i += 3;
    }
    out
}

struct ParsedUrl {
    host: String,
    port: u16,
    base_path: String,
    host_header: String,
}

fn parse_http_url(raw: &str) -> Result<ParsedUrl, String> {
    let trimmed = raw.trim();
    if trimmed.starts_with("https://") {
        return Err(
            "HTTPS is not supported by the zero-dependency stdlib TCP transport; use an http:// base URL or local reverse proxy".to_string(),
        );
    }
    let rest = trimmed
        .strip_prefix("http://")
        .ok_or_else(|| format!("invalid base URL `{trimmed}`: must start with http://"))?;
    let (authority, base_path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], rest[idx..].trim_end_matches('/').to_string()),
        None => (rest, String::new()),
    };
    if authority.is_empty() {
        return Err(format!("invalid base URL `{trimmed}`: empty host"));
    }

    let (host, port, host_header) = if let Some(after_bracket) = authority.strip_prefix('[') {
        let close = after_bracket
            .find(']')
            .ok_or_else(|| format!("invalid IPv6 host in `{trimmed}`"))?;
        let ipv6 = &after_bracket[..close];
        let remainder = &after_bracket[close + 1..];
        if let Some(port_str) = remainder.strip_prefix(':') {
            let p = port_str
                .parse::<u16>()
                .map_err(|_| format!("invalid port `{port_str}` in `{trimmed}`"))?;
            (format!("[{ipv6}]"), p, format!("[{ipv6}]:{p}"))
        } else {
            (format!("[{ipv6}]"), 80, format!("[{ipv6}]"))
        }
    } else if let Some((h, port_str)) = authority.rsplit_once(':') {
        let p = port_str
            .parse::<u16>()
            .map_err(|_| format!("invalid port `{port_str}` in `{trimmed}`"))?;
        (h.to_string(), p, format!("{h}:{p}"))
    } else {
        (authority.to_string(), 80, authority.to_string())
    };

    Ok(ParsedUrl {
        host,
        port,
        base_path,
        host_header,
    })
}

pub fn build_request_target(base_path: &str, path: &str, query: &[(String, String)]) -> String {
    let clean_path = if path.starts_with('/') {
        path.to_string()
    } else {
        format!("/{path}")
    };
    let mut target = if base_path.is_empty() {
        clean_path
    } else {
        format!("{base_path}{clean_path}")
    };
    if !query.is_empty() {
        target.push('?');
        for (idx, (k, v)) in query.iter().enumerate() {
            if idx > 0 {
                target.push('&');
            }
            target.push_str(&urlencode(k));
            target.push('=');
            target.push_str(&urlencode(v));
        }
    }
    target
}

pub fn send(req: &HttpRequest) -> Result<HttpResponse, String> {
    let parsed = parse_http_url(&req.base_url)?;
    let target = build_request_target(&parsed.base_path, &req.path, &req.query);
    let addr = format!("{}:{}", parsed.host, parsed.port);

    let mut stream =
        TcpStream::connect(&addr).map_err(|e| format!("failed to connect to {addr}: {e}"))?;
    let timeout = Duration::from_millis(req.timeout_ms.max(100));
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));

    let body_bytes = req.body.as_deref().unwrap_or(&[]);
    let mut wire = Vec::with_capacity(256 + body_bytes.len());
    let _ = write!(wire, "{} {} HTTP/1.1\r\n", req.method, target);
    let mut has_host = false;
    let mut has_ua = false;
    let mut has_accept = false;
    let mut has_cl = false;
    let mut has_conn = false;

    for (k, v) in &req.headers {
        let low = k.to_ascii_lowercase();
        if low == "host" {
            has_host = true;
        } else if low == "user-agent" {
            has_ua = true;
        } else if low == "accept" {
            has_accept = true;
        } else if low == "content-length" {
            has_cl = true;
        } else if low == "connection" {
            has_conn = true;
        }
        let _ = write!(wire, "{k}: {v}\r\n");
    }
    if !has_host {
        let _ = write!(wire, "Host: {}\r\n", parsed.host_header);
    }
    if !has_ua {
        let _ = write!(wire, "User-Agent: openapi-generator-rs-cli/0.2.0\r\n");
    }
    if !has_accept {
        let _ = write!(wire, "Accept: application/json, */*;q=0.8\r\n");
    }
    if !has_cl && (!body_bytes.is_empty() || matches!(req.method.as_str(), "POST" | "PUT" | "PATCH"))
    {
        let _ = write!(wire, "Content-Length: {}\r\n", body_bytes.len());
    }
    if !has_conn {
        let _ = write!(wire, "Connection: close\r\n");
    }
    wire.extend_from_slice(b"\r\n");
    wire.extend_from_slice(body_bytes);

    stream
        .write_all(&wire)
        .map_err(|e| format!("failed to write HTTP request: {e}"))?;
    let _ = stream.flush();

    let mut raw_resp = Vec::new();
    stream
        .read_to_end(&mut raw_resp)
        .map_err(|e| format!("failed to read HTTP response: {e}"))?;

    parse_http_response(&raw_resp, req.method.eq_ignore_ascii_case("HEAD"))
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn decode_chunked(mut data: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    loop {
        let Some(pos) = data.windows(2).position(|w| w == b"\r\n") else {
            break;
        };
        let size_line = String::from_utf8_lossy(&data[..pos]);
        let hex_str = size_line.split(';').next().unwrap_or("").trim();
        if hex_str.is_empty() {
            break;
        }
        let chunk_size = usize::from_str_radix(hex_str, 16)
            .map_err(|e| format!("invalid chunked size `{hex_str}`: {e}"))?;
        data = &data[pos + 2..];
        if chunk_size == 0 {
            break;
        }
        if data.len() < chunk_size {
            out.extend_from_slice(data);
            break;
        }
        out.extend_from_slice(&data[..chunk_size]);
        data = &data[chunk_size..];
        if data.starts_with(b"\r\n") {
            data = &data[2..];
        }
    }
    Ok(out)
}

fn parse_http_response(raw: &[u8], is_head: bool) -> Result<HttpResponse, String> {
    let header_end =
        find_header_end(raw).ok_or_else(|| "malformed HTTP response: missing header terminator".to_string())?;
    let head_str = String::from_utf8_lossy(&raw[..header_end]);
    let mut lines = head_str.split("\r\n");
    let status_line = lines
        .next()
        .ok_or_else(|| "malformed HTTP response: empty status line".to_string())?;
    let mut parts = status_line.splitn(3, ' ');
    let _http_ver = parts.next().unwrap_or("");
    let status_str = parts
        .next()
        .ok_or_else(|| format!("malformed HTTP status line: `{status_line}`"))?;
    let status = status_str
        .parse::<u16>()
        .map_err(|_| format!("invalid HTTP status code `{status_str}`"))?;
    let reason = parts.next().unwrap_or("").to_string();

    let mut headers = BTreeMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    let raw_body = &raw[header_end + 4..];
    let body = if is_head || status == 204 || status == 304 {
        Vec::new()
    } else if headers
        .get("transfer-encoding")
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"))
    {
        decode_chunked(raw_body)?
    } else if let Some(cl) = headers
        .get("content-length")
        .and_then(|v| v.parse::<usize>().ok())
    {
        raw_body[..cl.min(raw_body.len())].to_vec()
    } else {
        raw_body.to_vec()
    };

    Ok(HttpResponse {
        status,
        reason,
        headers,
        body,
    })
}
