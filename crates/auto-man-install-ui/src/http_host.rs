//! Minimal HTTP/1.1 loopback bridge implementing `auto.install/1` health,
//! catalog, inventory, plan, submit, task and retry endpoints for Auto Store
//! and the compatibility `apps/install-ui` front end.
//!
//! Request boundary: a single request is read completely before dispatch.
//! Headers are bounded to [`MAX_HEADER_BYTES`], JSON bodies to
//! [`MAX_BODY_BYTES`], and the whole read must finish within
//! [`REQUEST_TIMEOUT`]. Only complete UTF-8 requests reach the session; a
//! short read, a length mismatch, invalid encoding or a timeout is rejected
//! before any plan or submit method is called.
//!
//! Blocking session work (catalog and index reads, inventory, tasks, plans,
//! submit and retry) runs on Tokio's blocking pool. HTTP reads and writes
//! stay async; the session's state mutex is never held across a blocking
//! call.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use auto_man_install::contract::{Code, InstallError, Op, Scope, INTERFACE, SCHEMA_VERSION};
use serde::Deserialize;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::{timeout_at, Instant};

use crate::{CallerAuth, InstallUiSession};

/// Header section ceiling (excluding the terminating CRLF CRLF).
pub const MAX_HEADER_BYTES: usize = 16 * 1024;
/// Declared JSON request body ceiling.
pub const MAX_BODY_BYTES: usize = 1024 * 1024;
/// Total time allowed to receive one complete request.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Deserialize)]
struct PlanBody {
    interface_version: String,
    cred: String,
    id: String,
    op: Op,
    #[serde(default)]
    scope: Option<Scope>,
}

#[derive(Debug, Deserialize)]
struct SubmitBody {
    interface_version: String,
    cred: String,
    plan_id: String,
    #[serde(default)]
    idempotency_key: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RetryBody {
    interface_version: String,
    cred: String,
    task_id: String,
}

#[derive(Debug, Deserialize)]
struct LaunchBody {
    interface_version: String,
    cred: String,
    id: String,
}

struct HttpRequest {
    method: String,
    path: String,
    params: BTreeMap<String, String>,
    headers: Vec<(String, String)>,
    body: String,
}

pub async fn serve(listener: TcpListener, session: Arc<InstallUiSession>) -> std::io::Result<()> {
    loop {
        let (stream, _) = listener.accept().await?;
        let sess = Arc::clone(&session);
        tokio::spawn(async move {
            let _ = handle_conn(stream, sess).await;
        });
    }
}

async fn handle_conn(mut stream: TcpStream, session: Arc<InstallUiSession>) -> std::io::Result<()> {
    match read_request(&mut stream).await {
        Ok(Some(req)) => dispatch(&mut stream, session, req).await,
        Ok(None) => Ok(()),
        Err(err) => {
            // A disconnected client may no longer be writable; closing is the
            // only observable outcome then. Complete requests never get here.
            let _ = write_err(&mut stream, err).await;
            Ok(())
        }
    }
}

fn bad_request(message: impl Into<String>) -> InstallError {
    InstallError::new(Code::InvalidArgument, message)
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

async fn read_more(
    stream: &mut TcpStream,
    buf: &mut Vec<u8>,
    deadline: Instant,
) -> auto_man_install::contract::Result<usize> {
    if Instant::now() >= deadline {
        return Err(bad_request(format!(
            "HTTP request was not completed within {} ms",
            REQUEST_TIMEOUT.as_millis()
        )));
    }
    let mut chunk = [0u8; 4096];
    match timeout_at(deadline, stream.read(&mut chunk)).await {
        Err(_) => Err(bad_request(format!(
            "HTTP request was not completed within {} ms",
            REQUEST_TIMEOUT.as_millis()
        ))),
        Ok(Err(e)) => Err(InstallError::new(
            Code::ReadFailed,
            format!("HTTP request read failed: {e}"),
        )),
        Ok(Ok(0)) => Ok(0),
        Ok(Ok(n)) => {
            buf.extend_from_slice(&chunk[..n]);
            Ok(n)
        }
    }
}

async fn read_request(
    stream: &mut TcpStream,
) -> auto_man_install::contract::Result<Option<HttpRequest>> {
    let deadline = Instant::now() + REQUEST_TIMEOUT;
    let mut buf = Vec::new();
    let header_end = loop {
        if let Some(pos) = find_header_end(&buf) {
            if pos > MAX_HEADER_BYTES {
                return Err(bad_request(format!(
                    "HTTP request headers exceed {MAX_HEADER_BYTES} bytes"
                )));
            }
            break pos;
        }
        if buf.len() > MAX_HEADER_BYTES {
            return Err(bad_request(format!(
                "HTTP request headers exceed {MAX_HEADER_BYTES} bytes"
            )));
        }
        let n = read_more(stream, &mut buf, deadline).await?;
        if n == 0 {
            if buf.is_empty() {
                return Ok(None);
            }
            return Err(bad_request(format!(
                "truncated HTTP request headers: EOF after {} bytes",
                buf.len()
            )));
        }
    };

    let head = std::str::from_utf8(&buf[..header_end])
        .map_err(|_| bad_request("HTTP request headers are not valid UTF-8"))?
        .to_owned();
    let mut lines = head.split("\r\n");
    let request_line = lines
        .next()
        .ok_or_else(|| bad_request("missing HTTP request line"))?;
    let parts: Vec<&str> = request_line.split_whitespace().collect();
    if parts.len() != 3 {
        return Err(bad_request("malformed HTTP request line"));
    }
    let (method, target, version) = (parts[0], parts[1], parts[2]);
    if !matches!(version, "HTTP/1.1" | "HTTP/1.0") {
        return Err(bad_request(format!(
            "unsupported HTTP version `{version}`; expected HTTP/1.0 or HTTP/1.1"
        )));
    }
    if target.contains('#') {
        return Err(bad_request("HTTP request target must not carry a fragment"));
    }
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    if !path.starts_with('/') {
        return Err(bad_request("HTTP request target path must start with `/`"));
    }

    let mut headers = Vec::<(String, String)>::new();
    let mut content_length: Option<usize> = None;
    for line in lines {
        if line.contains('\n') || line.contains('\r') {
            return Err(bad_request("malformed HTTP header line ending"));
        }
        if line.starts_with(' ') || line.starts_with('\t') {
            return Err(bad_request("obsolete folded HTTP headers are not accepted"));
        }
        let (name, value) = line
            .split_once(':')
            .ok_or_else(|| bad_request(format!("malformed HTTP header `{line}`")))?;
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
        {
            return Err(bad_request(format!("invalid HTTP header name `{name}`")));
        }
        let lower = name.to_ascii_lowercase();
        let value = value.trim_matches([' ', '\t']);
        if value.contains(['\r', '\n', '\0']) {
            return Err(bad_request(format!(
                "invalid control character in HTTP header `{name}`"
            )));
        }
        if lower == "transfer-encoding" {
            return Err(bad_request(
                "Transfer-Encoding is not supported; send a Content-Length JSON body",
            ));
        }
        if lower == "content-length" {
            if content_length.is_some() {
                return Err(bad_request("duplicate Content-Length header"));
            }
            if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
                return Err(bad_request("invalid Content-Length header"));
            }
            let parsed: u64 = value
                .parse()
                .map_err(|_| bad_request("invalid Content-Length header"))?;
            if parsed > MAX_BODY_BYTES as u64 {
                return Err(bad_request(format!(
                    "request body of {parsed} bytes exceeds the {MAX_BODY_BYTES}-byte boundary"
                )));
            }
            content_length = Some(parsed as usize);
        }
        headers.push((lower, value.to_owned()));
    }

    let content_length = content_length.unwrap_or(0);
    let body_start = header_end + 4;
    let expected_end = body_start
        .checked_add(content_length)
        .ok_or_else(|| bad_request("Content-Length overflows the request buffer"))?;
    if buf.len() > expected_end {
        return Err(bad_request(format!(
            "request body length mismatch: Content-Length {content_length}, received at least {}",
            buf.len() - body_start
        )));
    }
    while buf.len() < expected_end {
        let n = read_more(stream, &mut buf, deadline).await?;
        if n == 0 {
            return Err(bad_request(format!(
                "truncated HTTP request body: Content-Length {content_length}, received {}",
                buf.len() - body_start
            )));
        }
        if buf.len() > expected_end {
            return Err(bad_request(format!(
                "request body length mismatch: Content-Length {content_length}, received at least {}",
                buf.len() - body_start
            )));
        }
    }
    let body = std::str::from_utf8(&buf[body_start..expected_end])
        .map_err(|_| bad_request("HTTP request body is not valid UTF-8"))?
        .to_owned();
    let params = parse_query(query)?;
    Ok(Some(HttpRequest {
        method: method.to_owned(),
        path: path.to_owned(),
        params,
        headers,
        body,
    }))
}

fn parse_query(query: &str) -> auto_man_install::contract::Result<BTreeMap<String, String>> {
    let mut params = BTreeMap::new();
    if query.is_empty() {
        return Ok(params);
    }
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        let key = form_decode(key)?;
        let value = form_decode(value)?;
        if params.insert(key.clone(), value).is_some() {
            return Err(bad_request(format!("duplicate query parameter `{key}`")));
        }
    }
    Ok(params)
}

/// Decode one UTF-8 form component exactly once: `+` and `%20` are a space,
/// `%2B` is a literal `+`, and invalid percent escapes or non-UTF-8 bytes are
/// rejected instead of lossily replaced.
fn form_decode(input: &str) -> auto_man_install::contract::Result<String> {
    let bytes = input.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                decoded.push(b' ');
                i += 1;
            }
            b'%' => {
                let hi = bytes
                    .get(i + 1)
                    .and_then(|b| hex_value(*b))
                    .ok_or_else(|| bad_request("invalid percent escape in query"))?;
                let lo = bytes
                    .get(i + 2)
                    .and_then(|b| hex_value(*b))
                    .ok_or_else(|| bad_request("invalid percent escape in query"))?;
                decoded.push((hi << 4) | lo);
                i += 3;
            }
            other => {
                decoded.push(other);
                i += 1;
            }
        }
    }
    String::from_utf8(decoded)
        .map_err(|_| bad_request("query parameter is not valid UTF-8 after percent decoding"))
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Resolve the caller identity for protected GET endpoints. The Store sends
/// `Authorization: Bearer <cred>` plus `interface_version` in the query; the
/// legacy front end keeps `cred` in the query. Supplying both credential
/// sources is an ambiguous conflict and is refused before any service call.
fn get_auth(req: &HttpRequest) -> auto_man_install::contract::Result<CallerAuth> {
    let mut auth_values = req
        .headers
        .iter()
        .filter(|(name, _)| name == "authorization")
        .map(|(_, value)| value.as_str());
    let header = auth_values.next();
    if auth_values.next().is_some() {
        return Err(bad_request("multiple Authorization headers"));
    }
    let bearer = match header {
        None => None,
        Some(raw) => {
            let mut pieces = raw.splitn(2, ' ');
            let scheme = pieces.next().unwrap_or("");
            let token = pieces.next().unwrap_or("").trim();
            if !scheme.eq_ignore_ascii_case("Bearer")
                || token.is_empty()
                || token.chars().any(|c| c.is_whitespace() || c.is_control())
            {
                return Err(InstallError::new(
                    Code::UnsupportedAction,
                    "permission_denied: invalid Authorization bearer token",
                ));
            }
            Some(token.to_owned())
        }
    };
    let query_cred = req.params.get("cred").cloned();
    let cred = match (bearer, query_cred) {
        (Some(_), Some(_)) => {
            return Err(bad_request(
                "conflicting caller credentials: send Authorization Bearer or query `cred`, not both",
            ))
        }
        (Some(token), None) => token,
        (None, Some(value)) => value,
        (None, None) => String::new(),
    };
    Ok(CallerAuth {
        interface_version: req
            .params
            .get("interface_version")
            .cloned()
            .unwrap_or_default(),
        cred,
    })
}

async fn dispatch(
    stream: &mut TcpStream,
    session: Arc<InstallUiSession>,
    req: HttpRequest,
) -> std::io::Result<()> {
    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/api/health") => {
            write_json(
                stream,
                200,
                json!({
                    "interface": INTERFACE,
                    "schema_version": SCHEMA_VERSION,
                    "status": "ok"
                }),
            )
            .await
        }
        ("GET", "/api/catalog") => {
            let auth = match get_auth(&req) {
                Ok(auth) => auth,
                Err(e) => return write_err(stream, e).await,
            };
            let q = req.params.get("q").cloned().unwrap_or_default();
            let sess = Arc::clone(&session);
            let result = run_blocking("search", move || sess.search(&auth, &q)).await;
            reply_result(stream, result).await
        }
        ("GET", "/api/inventory") => {
            let auth = match get_auth(&req) {
                Ok(auth) => auth,
                Err(e) => return write_err(stream, e).await,
            };
            let sess = Arc::clone(&session);
            let result = run_blocking("inventory", move || sess.inventory(&auth)).await;
            reply_result(stream, result).await
        }
        ("GET", "/api/tasks") => {
            let auth = match get_auth(&req) {
                Ok(auth) => auth,
                Err(e) => return write_err(stream, e).await,
            };
            let sess = Arc::clone(&session);
            let result = run_blocking("tasks", move || sess.tasks(&auth)).await;
            reply_result(stream, result).await
        }
        ("GET", p) if p.starts_with("/api/tasks/") => {
            let auth = match get_auth(&req) {
                Ok(auth) => auth,
                Err(e) => return write_err(stream, e).await,
            };
            let id = p["/api/tasks/".len()..].to_owned();
            let sess = Arc::clone(&session);
            let result = run_blocking("task", move || sess.task(&auth, &id)).await;
            reply_result(stream, result).await
        }
        ("POST", "/api/plan") => match serde_json::from_str::<PlanBody>(&req.body) {
            Ok(b) => {
                let auth = CallerAuth {
                    interface_version: b.interface_version,
                    cred: b.cred,
                };
                let sess = Arc::clone(&session);
                let result =
                    run_blocking("plan", move || sess.plan_action(&auth, &b.id, b.op, b.scope))
                        .await;
                reply_result(stream, result).await
            }
            Err(e) => {
                write_err(
                    stream,
                    InstallError::new(Code::InvalidArgument, e.to_string()),
                )
                .await
            }
        },
        ("POST", "/api/submit") => match serde_json::from_str::<SubmitBody>(&req.body) {
            Ok(b) => {
                let auth = CallerAuth {
                    interface_version: b.interface_version,
                    cred: b.cred,
                };
                let sess = Arc::clone(&session);
                let result = run_blocking("submit", move || {
                    sess.submit_action(&auth, &b.plan_id, b.idempotency_key.as_deref())
                })
                .await;
                reply_result(stream, result).await
            }
            Err(e) => {
                write_err(
                    stream,
                    InstallError::new(Code::InvalidArgument, e.to_string()),
                )
                .await
            }
        },
        ("POST", "/api/retry") => match serde_json::from_str::<RetryBody>(&req.body) {
            Ok(b) => {
                let auth = CallerAuth {
                    interface_version: b.interface_version,
                    cred: b.cred,
                };
                let sess = Arc::clone(&session);
                let result =
                    run_blocking("retry", move || sess.retry_task(&auth, &b.task_id)).await;
                reply_result(stream, result).await
            }
            Err(e) => {
                write_err(
                    stream,
                    InstallError::new(Code::InvalidArgument, e.to_string()),
                )
                .await
            }
        },
        ("POST", "/api/launch") => match serde_json::from_str::<LaunchBody>(&req.body) {
            Ok(b) => {
                let auth = CallerAuth {
                    interface_version: b.interface_version,
                    cred: b.cred,
                };
                let sess = Arc::clone(&session);
                let result =
                    run_blocking("launch", move || sess.launch_action(&auth, &b.id)).await;
                reply_result(stream, result).await
            }
            Err(e) => {
                write_err(
                    stream,
                    InstallError::new(Code::InvalidArgument, e.to_string()),
                )
                .await
            }
        },
        ("POST", "/api/rollback") => match serde_json::from_str::<LaunchBody>(&req.body) {
            Ok(b) => {
                let auth = CallerAuth {
                    interface_version: b.interface_version,
                    cred: b.cred,
                };
                let sess = Arc::clone(&session);
                let result =
                    run_blocking("rollback", move || sess.rollback_action(&auth, &b.id)).await;
                reply_result(stream, result).await
            }
            Err(e) => {
                write_err(
                    stream,
                    InstallError::new(Code::InvalidArgument, e.to_string()),
                )
                .await
            }
        },
        _ => write_json(stream, 404, json!({"error": "not found"})).await,
    }
}

/// Run a session operation that may talk to files, subprocesses or the
/// network off the async HTTP worker. A panicked/cancelled worker becomes a
/// bounded structured error with the operation named in the host log.
async fn run_blocking<T: Send + 'static>(
    operation: &'static str,
    f: impl FnOnce() -> auto_man_install::contract::Result<T> + Send + 'static,
) -> auto_man_install::contract::Result<T> {
    match tokio::task::spawn_blocking(f).await {
        Ok(result) => result,
        Err(join_error) => {
            eprintln!("[auto-install-ui-host] `{operation}` worker failed: {join_error}");
            Err(InstallError::new(
                Code::ProviderFailed,
                format!("install session `{operation}` worker failed; see host log"),
            ))
        }
    }
}

async fn reply_result<T: serde::Serialize>(
    stream: &mut TcpStream,
    res: auto_man_install::contract::Result<T>,
) -> std::io::Result<()> {
    match res {
        Ok(v) => write_json(stream, 200, serde_json::to_value(v).unwrap()).await,
        Err(e) => write_err(stream, e).await,
    }
}

async fn write_err(stream: &mut TcpStream, err: InstallError) -> std::io::Result<()> {
    let status = match err.code {
        Code::InvalidSchema | Code::InvalidArgument => 400,
        Code::UnknownId | Code::TaskUnknown | Code::PlanUnknown => 404,
        Code::UnsupportedAction | Code::NotManaged | Code::UnsupportedScope => 403,
        Code::StateChanged | Code::IdempotencyConflict | Code::ProfileBusy => 409,
        _ => 500,
    };
    write_json(stream, status, serde_json::to_value(err).unwrap()).await
}

async fn write_json(
    stream: &mut TcpStream,
    status: u16,
    value: serde_json::Value,
) -> std::io::Result<()> {
    let body = serde_json::to_string(&value).unwrap();
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        _ => "Internal Server Error",
    };
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(resp.as_bytes()).await?;
    stream.flush().await
}
