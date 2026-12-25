use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct Request {
    pub method: String,
    pub path: String,
    pub query: HashMap<String, String>,
    pub headers: HashMap<String, String>,
    pub body: Vec<u8>,
    pub host: String,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .get(&name.to_ascii_lowercase())
            .map(String::as_str)
    }

    pub fn json(&self) -> Result<Value, String> {
        if self.body.is_empty() {
            return Err("empty body".to_string());
        }
        serde_json::from_slice(&self.body).map_err(|e| format!("invalid JSON: {e}"))
    }
}

#[derive(Clone, Debug)]
pub struct Response {
    pub status: u16,
    pub content_type: String,
    pub body: Vec<u8>,
    pub headers: Vec<(String, String)>,
}

impl Response {
    pub fn json(status: u16, value: Value) -> Self {
        Self {
            status,
            content_type: "application/json".to_string(),
            body: serde_json::to_vec(&value).unwrap_or_else(|_| b"{}".to_vec()),
            headers: Vec::new(),
        }
    }

    pub fn empty(status: u16) -> Self {
        Self {
            status,
            content_type: "application/json".to_string(),
            body: Vec::new(),
            headers: Vec::new(),
        }
    }
}

fn percent_decode(input: &str) -> String {
    percent_encoding::percent_decode_str(input)
        .decode_utf8_lossy()
        .to_string()
}

pub fn parse_query(raw: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for pair in raw.split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        let key = percent_decode(&k.replace('+', " "));
        let value = percent_decode(&v.replace('+', " "));
        out.insert(key, value);
    }
    out
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn read_request(stream: &mut TcpStream) -> Result<Request, ()> {
    let mut buf = Vec::new();
    let mut tmp = [0_u8; 4096];
    let header_end;
    loop {
        let n = stream.read(&mut tmp).map_err(|_| ())?;
        if n == 0 {
            return Err(());
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = find_subslice(&buf, b"\r\n\r\n") {
            header_end = pos;
            break;
        }
        if buf.len() > 64 * 1024 {
            return Err(());
        }
    }
    let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let mut lines = head.split("\r\n");
    let first = lines.next().ok_or(())?;
    let parts: Vec<&str> = first.split_whitespace().collect();
    if parts.len() < 2 {
        return Err(());
    }
    let method = parts[0].to_ascii_uppercase();
    let target = parts[1].to_string();
    let mut headers = HashMap::new();
    for line in lines {
        if line.is_empty() {
            continue;
        }
        if let Some((key, value)) = line.split_once(':') {
            headers.insert(key.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }
    let content_length = headers
        .get("content-length")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0);
    if content_length > 8 * 1024 * 1024 {
        return Err(());
    }
    let mut body = buf[(header_end + 4)..].to_vec();
    while body.len() < content_length {
        let n = stream.read(&mut tmp).map_err(|_| ())?;
        if n == 0 {
            return Err(());
        }
        body.extend_from_slice(&tmp[..n]);
    }
    body.truncate(content_length);
    let (path, query_raw) = match target.split_once('?') {
        Some((p, q)) => (p.to_string(), q.to_string()),
        None => (target, String::new()),
    };
    let host = headers
        .get("host")
        .cloned()
        .unwrap_or_default()
        .split(':')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    Ok(Request {
        method,
        path,
        query: parse_query(&query_raw),
        headers,
        body,
        host,
    })
}

fn reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        413 => "Payload Too Large",
        422 => "Unprocessable Entity",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "OK",
    }
}

fn write_response(stream: &mut TcpStream, response: &Response) {
    let mut head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n",
        response.status,
        reason_phrase(response.status),
        response.content_type,
        response.body.len()
    );
    for (key, value) in &response.headers {
        head.push_str(&format!("{key}: {value}\r\n"));
    }
    head.push_str("\r\n");
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(&response.body);
    let _ = stream.flush();
}

pub struct HttpServer {
    pub addr: SocketAddr,
    stop: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}

impl HttpServer {
    pub fn start<F>(addr: &str, handler: F) -> std::io::Result<Self>
    where
        F: Fn(&Request) -> Response + Send + Sync + 'static,
    {
        let listener = TcpListener::bind(addr)?;
        listener.set_nonblocking(true)?;
        let addr = listener.local_addr()?;
        let stop = Arc::new(AtomicBool::new(false));
        let handler = Arc::new(handler);
        let thread_stop = stop.clone();
        let active = Arc::new(AtomicUsize::new(0));
        let thread = thread::Builder::new()
            .stack_size(256 * 1024)
            .spawn(move || loop {
                if thread_stop.load(Ordering::SeqCst) {
                    break;
                }
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        if active.load(Ordering::SeqCst) >= 64 {
                            drop(stream);
                            continue;
                        }
                        active.fetch_add(1, Ordering::SeqCst);
                        let handler = handler.clone();
                        let active_guard = active.clone();
                        let stream = Arc::new(Mutex::new(stream));
                        let handler_result = thread::Builder::new()
                            .stack_size(256 * 1024)
                            .spawn(move || {
                                let mut stream = stream.lock().unwrap_or_else(|e| e.into_inner());
                                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                                let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                                let response = match read_request(&mut stream) {
                                    Ok(request) => handler(&request),
                                    Err(()) => Response::json(
                                        400,
                                        json!({"error":{"code":"invalid_input","message":"bad request","retryable":false,"retry_after_ms":0}}),
                                    ),
                                };
                                write_response(&mut stream, &response);
                                active_guard.fetch_sub(1, Ordering::SeqCst);
                            });
                        if handler_result.is_err() {
                            active.fetch_sub(1, Ordering::SeqCst);
                        }
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => {
                        thread::sleep(Duration::from_millis(10));
                    }
                }
            })?;
        Ok(Self {
            addr,
            stop,
            thread: Some(thread),
        })
    }
}

impl Drop for HttpServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[derive(Clone, Debug)]
pub struct ClientResponse {
    pub status: u16,
    pub headers: HashMap<String, String>,
    pub body: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClientError {
    Timeout,
    Connect(String),
    Protocol(String),
}

pub fn parse_url(url: &str) -> Result<(String, u16, String), ClientError> {
    let rest = url
        .strip_prefix("http://")
        .ok_or_else(|| ClientError::Protocol(format!("unsupported url: {url}")))?;
    let (authority, path) = match rest.find('/') {
        Some(pos) => (&rest[..pos], &rest[pos..]),
        None => (rest, "/"),
    };
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (
            h.to_string(),
            p.parse::<u16>()
                .map_err(|_| ClientError::Protocol(format!("bad port in {url}")))?,
        ),
        None => (authority.to_string(), 80),
    };
    if host.is_empty() {
        return Err(ClientError::Protocol(format!("missing host in {url}")));
    }
    Ok((host, port, path.to_string()))
}

pub fn request(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Option<&[u8]>,
    timeout: Duration,
) -> Result<ClientResponse, ClientError> {
    request_with_host(method, url, None, headers, body, timeout)
}

pub fn request_with_host(
    method: &str,
    url: &str,
    host_header: Option<&str>,
    headers: &[(String, String)],
    body: Option<&[u8]>,
    timeout: Duration,
) -> Result<ClientResponse, ClientError> {
    if url.starts_with("https://") {
        return request_https(method, url, host_header, headers, body, timeout);
    }
    let (host, port, path) = parse_url(url)?;
    let addr = format!("{host}:{port}")
        .to_socket_addrs()
        .map_err(|e| ClientError::Connect(e.to_string()))?
        .next()
        .ok_or_else(|| ClientError::Connect("cannot resolve host".to_string()))?;
    let mut stream = TcpStream::connect_timeout(&addr, timeout).map_err(|e| {
        if e.kind() == std::io::ErrorKind::TimedOut {
            ClientError::Timeout
        } else {
            ClientError::Connect(e.to_string())
        }
    })?;
    stream
        .set_read_timeout(Some(timeout))
        .map_err(|e| ClientError::Connect(e.to_string()))?;
    stream
        .set_write_timeout(Some(timeout))
        .map_err(|e| ClientError::Connect(e.to_string()))?;
    let payload = body.unwrap_or(&[]);
    let host_line = host_header
        .map(str::to_string)
        .unwrap_or_else(|| format!("{host}:{port}"));
    let mut head = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host_line}\r\nConnection: close\r\nAccept: application/json\r\n"
    );
    let mut has_type = false;
    for (key, value) in headers {
        if key.eq_ignore_ascii_case("content-type") {
            has_type = true;
        }
        head.push_str(&format!("{key}: {value}\r\n"));
    }
    if !has_type && !payload.is_empty() {
        head.push_str("Content-Type: application/json\r\n");
    }
    if !payload.is_empty() {
        head.push_str(&format!("Content-Length: {}\r\n", payload.len()));
    }
    head.push_str("\r\n");
    stream
        .write_all(head.as_bytes())
        .map_err(|e| ClientError::Connect(e.to_string()))?;
    if !payload.is_empty() {
        stream
            .write_all(payload)
            .map_err(|e| ClientError::Connect(e.to_string()))?;
    }
    stream
        .flush()
        .map_err(|e| ClientError::Connect(e.to_string()))?;
    let mut raw = Vec::new();
    let mut tmp = [0_u8; 8192];
    loop {
        match stream.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => raw.extend_from_slice(&tmp[..n]),
            Err(e)
                if e.kind() == std::io::ErrorKind::TimedOut
                    || e.kind() == std::io::ErrorKind::WouldBlock =>
            {
                return Err(ClientError::Timeout)
            }
            Err(e) => return Err(ClientError::Connect(e.to_string())),
        }
    }
    let Some(pos) = find_subslice(&raw, b"\r\n\r\n") else {
        return Err(ClientError::Protocol("incomplete response".to_string()));
    };
    let head_text = String::from_utf8_lossy(&raw[..pos]).to_string();
    let mut lines = head_text.split("\r\n");
    let status_line = lines.next().unwrap_or("");
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| ClientError::Protocol("bad status line".to_string()))?;
    let mut resp_headers = HashMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            resp_headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    let body = raw[(pos + 4)..].to_vec();
    Ok(ClientResponse {
        status,
        headers: resp_headers,
        body,
    })
}

fn request_https(
    method: &str,
    url: &str,
    host_header: Option<&str>,
    headers: &[(String, String)],
    body: Option<&[u8]>,
    timeout: Duration,
) -> Result<ClientResponse, ClientError> {
    let client = reqwest::blocking::Client::builder()
        .timeout(timeout)
        .build()
        .map_err(|e| ClientError::Connect(e.to_string()))?;
    let http_method = reqwest::Method::from_bytes(method.as_bytes())
        .map_err(|e| ClientError::Protocol(format!("bad method: {e}")))?;
    let mut request = client.request(http_method, url);
    for (key, value) in headers {
        request = request.header(key, value);
    }
    if let Some(host) = host_header {
        request = request.header("Host", host);
    }
    if let Some(payload) = body {
        request = request
            .header("Content-Type", "application/json")
            .body(payload.to_vec());
    }
    let response = request.send().map_err(|e| {
        if e.is_timeout() {
            ClientError::Timeout
        } else {
            ClientError::Connect(e.to_string())
        }
    })?;
    let status = response.status().as_u16();
    let headers = response
        .headers()
        .iter()
        .map(|(k, v)| {
            (
                k.as_str().to_ascii_lowercase(),
                v.to_str().unwrap_or_default().to_string(),
            )
        })
        .collect();
    let body = response
        .bytes()
        .map_err(|e| ClientError::Connect(e.to_string()))?
        .to_vec();
    Ok(ClientResponse {
        status,
        headers,
        body,
    })
}
