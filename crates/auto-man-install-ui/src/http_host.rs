//! Minimal HTTP/1.1 loopback bridge implementing `auto.install/1` health,
//! catalog, inventory, plan, submit, and task endpoints for `apps/install-ui`.

use std::sync::Arc;

use auto_man_install::contract::{Code, InstallError, Op, Scope, INTERFACE, SCHEMA_VERSION};
use serde::Deserialize;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::{CallerAuth, InstallUiSession};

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
    let mut buf = vec![0u8; 65536];
    let n = stream.read(&mut buf).await?;
    if n == 0 {
        return Ok(());
    }
    let req = String::from_utf8_lossy(&buf[..n]);
    let mut lines = req.lines();
    let Some(first) = lines.next() else {
        return Ok(());
    };
    let parts: Vec<&str> = first.split_whitespace().collect();
    if parts.len() < 2 {
        return write_json(&mut stream, 400, json!({"error": "bad request"})).await;
    }
    let (method, full_path) = (parts[0], parts[1]);
    let (path, query) = full_path.split_once('?').unwrap_or((full_path, ""));
    let body = req.split_once("\r\n\r\n").map(|x| x.1).unwrap_or("");

    let qp = |key: &str| -> Option<String> {
        query.split('&').find_map(|kv| {
            let (k, v) = kv.split_once('=')?;
            if k == key { Some(v.to_owned()) } else { None }
        })
    };

    match (method, path) {
        ("GET", "/api/health") => {
            write_json(
                &mut stream,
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
            let auth = CallerAuth {
                interface_version: qp("interface_version").unwrap_or_default(),
                cred: qp("cred").unwrap_or_default(),
            };
            let q = qp("q").unwrap_or_default();
            reply_result(&mut stream, session.search(&auth, &q)).await
        }
        ("GET", "/api/inventory") => {
            let auth = CallerAuth {
                interface_version: qp("interface_version").unwrap_or_default(),
                cred: qp("cred").unwrap_or_default(),
            };
            reply_result(&mut stream, session.inventory(&auth)).await
        }
        ("GET", "/api/tasks") => {
            let auth = CallerAuth {
                interface_version: qp("interface_version").unwrap_or_default(),
                cred: qp("cred").unwrap_or_default(),
            };
            reply_result(&mut stream, session.tasks(&auth)).await
        }
        ("GET", p) if p.starts_with("/api/tasks/") => {
            let id = &p["/api/tasks/".len()..];
            let auth = CallerAuth {
                interface_version: qp("interface_version").unwrap_or_default(),
                cred: qp("cred").unwrap_or_default(),
            };
            reply_result(&mut stream, session.task(&auth, id)).await
        }
        ("POST", "/api/plan") => match serde_json::from_str::<PlanBody>(body) {
            Ok(b) => {
                let auth = CallerAuth {
                    interface_version: b.interface_version,
                    cred: b.cred,
                };
                reply_result(&mut stream, session.plan_action(&auth, &b.id, b.op, b.scope)).await
            }
            Err(e) => write_err(&mut stream, InstallError::new(Code::InvalidArgument, e.to_string())).await,
        },
        ("POST", "/api/submit") => match serde_json::from_str::<SubmitBody>(body) {
            Ok(b) => {
                let auth = CallerAuth {
                    interface_version: b.interface_version,
                    cred: b.cred,
                };
                reply_result(
                    &mut stream,
                    session.submit_action(&auth, &b.plan_id, b.idempotency_key.as_deref()),
                )
                .await
            }
            Err(e) => write_err(&mut stream, InstallError::new(Code::InvalidArgument, e.to_string())).await,
        },
        ("POST", "/api/retry") => match serde_json::from_str::<RetryBody>(body) {
            Ok(b) => {
                let auth = CallerAuth {
                    interface_version: b.interface_version,
                    cred: b.cred,
                };
                reply_result(&mut stream, session.retry_task(&auth, &b.task_id)).await
            }
            Err(e) => write_err(&mut stream, InstallError::new(Code::InvalidArgument, e.to_string())).await,
        },
        _ => write_json(&mut stream, 404, json!({"error": "not found"})).await,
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
