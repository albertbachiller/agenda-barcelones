use crate::collect_and_save;
use reqwest::Client;
use serde::Serialize;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Mutex;

struct ServerState {
    client: Client,
    refresh_lock: Mutex<()>,
    web_root: PathBuf,
}

#[derive(Serialize)]
struct RefreshSuccess<'a> {
    ok: bool,
    mode: &'static str,
    meta: &'a crate::models::SyncMeta,
    events: &'a [crate::models::Event],
}

#[derive(Serialize)]
struct RefreshError {
    ok: bool,
    error: String,
}

pub async fn run_server(client: Client, port: u16) -> Result<(), String> {
    let web_root = Path::new("web")
        .canonicalize()
        .map_err(|e| format!("No se encontró la carpeta web/: {}", e))?;

    if !web_root.join("eventos.json").exists() {
        println!("No existe web/eventos.json todavía; ejecutando primera recolección...");
        let _ = collect_and_save(&client).await;
    }

    let state = Arc::new(ServerState {
        client,
        refresh_lock: Mutex::new(()),
        web_root,
    });

    let addr = format!("0.0.0.0:{}", port);
    let listener = TcpListener::bind(&addr)
        .await
        .map_err(|e| format!("No se pudo abrir {}: {}", addr, e))?;

    println!("Servidor híbrido activo en http://localhost:{}", port);
    println!("Pulsa 'Actualitzar ara' en la web para consultar todas las fuentes en tiempo real.");

    loop {
        let (stream, _) = match listener.accept().await {
            Ok(pair) => pair,
            Err(e) => {
                eprintln!("Aviso conexión entrante: {}", e);
                continue;
            }
        };

        let st = Arc::clone(&state);
        tokio::spawn(async move {
            let _ = handle_connection(stream, st).await;
        });
    }
}

async fn handle_connection(mut stream: TcpStream, state: Arc<ServerState>) -> std::io::Result<()> {
    let mut buf = [0u8; 8192];
    let n = stream.read(&mut buf).await?;
    if n == 0 {
        return Ok(());
    }

    let req = String::from_utf8_lossy(&buf[..n]);
    let Some(first_line) = req.lines().next() else {
        return Ok(());
    };
    let mut parts = first_line.split_whitespace();
    let method = parts.next().unwrap_or("GET");
    let raw_target = parts.next().unwrap_or("/");
    let path_only = raw_target.split('?').next().unwrap_or("/");

    if method == "OPTIONS" {
        return write_response(
            &mut stream,
            "204 No Content",
            "text/plain; charset=utf-8",
            b"",
        )
        .await;
    }

    if path_only == "/api/refresh" && (method == "POST" || method == "GET") {
        let _guard = state.refresh_lock.lock().await;
        match collect_and_save(&state.client).await {
            Ok(out) => {
                let payload = RefreshSuccess {
                    ok: true,
                    mode: "server",
                    meta: &out.meta,
                    events: &out.events,
                };
                let body = serde_json::to_vec(&payload).unwrap_or_else(|_| b"{}".to_vec());
                return write_response(
                    &mut stream,
                    "200 OK",
                    "application/json; charset=utf-8",
                    &body,
                )
                .await;
            }
            Err(err) => {
                let payload = RefreshError {
                    ok: false,
                    error: err,
                };
                let body = serde_json::to_vec(&payload).unwrap_or_else(|_| b"{}".to_vec());
                return write_response(
                    &mut stream,
                    "502 Bad Gateway",
                    "application/json; charset=utf-8",
                    &body,
                )
                .await;
            }
        }
    }

    if method != "GET" && method != "HEAD" {
        return write_response(
            &mut stream,
            "405 Method Not Allowed",
            "text/plain; charset=utf-8",
            b"Method Not Allowed",
        )
        .await;
    }

    let rel = if path_only == "/" {
        "index.html"
    } else {
        path_only.trim_start_matches('/')
    };

    let Some(file_path) = safe_join(&state.web_root, rel) else {
        return write_response(
            &mut stream,
            "404 Not Found",
            "text/plain; charset=utf-8",
            b"Not Found",
        )
        .await;
    };

    match tokio::fs::read(&file_path).await {
        Ok(bytes) => {
            let ct = content_type_for(&file_path);
            let body = if method == "HEAD" { &[][..] } else { &bytes[..] };
            write_response(&mut stream, "200 OK", ct, body).await
        }
        Err(_) => {
            write_response(
                &mut stream,
                "404 Not Found",
                "text/plain; charset=utf-8",
                b"Not Found",
            )
            .await
        }
    }
}

fn safe_join(root: &Path, rel: &str) -> Option<PathBuf> {
    let rel_path = Path::new(rel);
    for comp in rel_path.components() {
        if !matches!(comp, Component::Normal(_)) {
            return None;
        }
    }
    let joined = root.join(rel_path);
    let canonical = joined.canonicalize().ok()?;
    if canonical.starts_with(root) && canonical.is_file() {
        Some(canonical)
    } else {
        None
    }
}

fn content_type_for(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" => "application/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        _ => "application/octet-stream",
    }
}

async fn write_response(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    body: &[u8],
) -> std::io::Result<()> {
    let header = format!(
        "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        status,
        content_type,
        body.len()
    );
    stream.write_all(header.as_bytes()).await?;
    if !body.is_empty() {
        stream.write_all(body).await?;
    }
    stream.flush().await
}
