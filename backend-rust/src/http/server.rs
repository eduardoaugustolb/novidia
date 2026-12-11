//! Servidor axum: conversão HTTP/WebSocket e ciclo de vida — port do
//! `Bun.serve` de `serveProxy` em `backend/http.ts`.

use super::proxy::{DashboardPort, HandlerOptions, ProxyCore, ProxySource};
use super::routes::handle_http_request;
use super::types::{HttpRequest, HttpResponse, ResponseBody};
use crate::backend_hub::WsSink;
use crate::proxy::signal::AbortSignal;
use crate::supervisor::Supervisor;
use axum::body::Body;
use axum::extract::{ConnectInfo, Request as AxumRequest, WebSocketUpgrade};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::{any, get};
use axum::Router;
use futures::StreamExt;
use serde_json::json;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::sync::mpsc;

pub struct AxumWsSink {
    tx: mpsc::UnboundedSender<WsOut>,
}

enum WsOut {
    Text(String),
    Close,
}

impl WsSink for AxumWsSink {
    fn send_text(&self, text: String) -> Result<(), String> {
        self.tx.send(WsOut::Text(text)).map_err(|e| e.to_string())
    }
    fn close(&self) -> Result<(), String> {
        let _ = self.tx.send(WsOut::Close);
        Ok(())
    }
}

pub struct AppState {
    pub proxy: Arc<ProxyCore>,
    pub supervisor: Option<Arc<Supervisor>>,
    pub shutdown_signal: AbortSignal,
}

fn axum_to_http_request(req: AxumRequest, body_bytes: Vec<u8>) -> HttpRequest {
    let method = req.method().as_str().to_string();
    let uri = req.uri();
    let host = req
        .headers()
        .get("host")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("127.0.0.1:8788")
        .to_string();
    let url = format!("http://{}{}", host, uri);
    let path = uri.path().to_string();
    let query: Vec<(String, String)> = uri
        .query()
        .map(|q| {
            form_urlencoded::parse(q.as_bytes())
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect()
        })
        .unwrap_or_default();
    let headers: Vec<(String, String)> = req
        .headers()
        .iter()
        .filter_map(|(k, v)| v.to_str().ok().map(|s| (k.as_str().to_string(), s.to_string())))
        .collect();
    HttpRequest {
        method,
        url,
        path,
        query,
        headers,
        body: body_bytes,
        signal: AbortSignal::new(),
    }
}

fn http_to_axum_response(resp: HttpResponse) -> Response {
    let status = StatusCode::from_u16(resp.status as u16).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let mut builder = Response::builder().status(status);
    for (k, v) in &resp.headers {
        builder = builder.header(k.as_str(), v.as_str());
    }
    match resp.body {
        ResponseBody::Bytes(bytes) => builder.body(Body::from(bytes)).unwrap_or_else(|_| Response::new(Body::empty())),
        ResponseBody::Empty => builder.body(Body::empty()).unwrap_or_else(|_| Response::new(Body::empty())),
        ResponseBody::Stream(stream) => {
            let mapped = stream.map(|item| item.map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e)));
            builder.body(Body::from_stream(mapped)).unwrap_or_else(|_| Response::new(Body::empty()))
        }
    }
}

async fn ws_handler(
    ws: WebSocketUpgrade,
    connect_info: ConnectInfo<SocketAddr>,
    axum::extract::State(state): axum::extract::State<Arc<AppState>>,
    req: AxumRequest,
) -> Response {
    let _ = connect_info;
    let origin = req
        .headers()
        .get("origin")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    ws.on_upgrade(move |socket| async move {
        let (mut write_half, mut read_half) = socket.split();
        let (out_tx, mut out_rx) = mpsc::unbounded_channel::<WsOut>();
        let sink: Arc<dyn WsSink> = Arc::new(AxumWsSink { tx: out_tx });
        let write_task = tokio::spawn(async move {
            use futures::SinkExt;
            while let Some(out) = out_rx.recv().await {
                match out {
                    WsOut::Text(text) => {
                        if write_half.send(axum::extract::ws::Message::Text(text.into())).await.is_err() {
                            break;
                        }
                    }
                    WsOut::Close => {
                        let _ = write_half.send(axum::extract::ws::Message::Close(None)).await;
                        break;
                    }
                }
            }
        });
        if let Some(supervisor) = &state.supervisor {
            match supervisor.ws_connect(sink.clone(), &origin).await {
                Ok(client_sink) => {
                    while let Some(msg) = read_half.next().await {
                        match msg {
                            Ok(axum::extract::ws::Message::Text(text)) => {
                                let _ = client_sink.send_text(text.to_string());
                            }
                            Ok(axum::extract::ws::Message::Binary(bytes)) => {
                                let _ = client_sink.send_text(String::from_utf8_lossy(&bytes).into_owned());
                            }
                            Ok(axum::extract::ws::Message::Close(_)) => break,
                            Err(_) => break,
                            _ => {}
                        }
                    }
                }
                Err(_) => {}
            }
        } else if let Some(hub) = state.proxy.backend_hub() {
            let client_id = hub.ws_open(sink.clone());
            while let Some(msg) = read_half.next().await {
                match msg {
                    Ok(axum::extract::ws::Message::Text(text)) => {
                        hub.ws_message(client_id, &text.to_string());
                    }
                    Ok(axum::extract::ws::Message::Binary(bytes)) => {
                        hub.ws_message(client_id, &String::from_utf8_lossy(&bytes));
                    }
                    Ok(axum::extract::ws::Message::Close(_)) => break,
                    Err(_) => break,
                    _ => {}
                }
            }
            hub.ws_close(client_id);
        }
        write_task.abort();
    })
    .into_response()
}

use axum::response::IntoResponse;

#[axum::debug_handler]
async fn fallback_handler(
    axum::extract::State(state): axum::extract::State<Arc<AppState>>,
    req: AxumRequest,
) -> Response {
    let (parts, body) = req.into_parts();
    let body_bytes = match axum::body::to_bytes(body, 16 * 1024 * 1024).await {
        Ok(bytes) => bytes.to_vec(),
        Err(_) => {
            let (code, resp_body) = crate::proxy::protocol::error_response_body(false, 413, "Payload muito grande.");
            return HttpResponse::json_value(code, &resp_body).into_axum();
        }
    };
    let mut http_req = HttpRequest {
        method: parts.method.as_str().to_string(),
        url: {
            let host = parts
                .headers
                .get("host")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("127.0.0.1:8788")
                .to_string();
            format!("http://{}{}", host, parts.uri)
        },
        path: parts.uri.path().to_string(),
        query: parts
            .uri
            .query()
            .map(|q| form_urlencoded::parse(q.as_bytes()).map(|(k, v)| (k.into_owned(), v.into_owned())).collect())
            .unwrap_or_default(),
        headers: parts
            .headers
            .iter()
            .filter_map(|(k, v)| v.to_str().ok().map(|s| (k.as_str().to_string(), s.to_string())))
            .collect(),
        body: body_bytes,
        signal: AbortSignal::new(),
    };
    http_req.signal = state.shutdown_signal.clone();
    if let Some(supervisor) = &state.supervisor {
        if let Some(resp) = supervisor.handle_fetch(&http_req).await {
            return resp.into_axum();
        }
        return HttpResponse::json_value(426, &json!({"error": {"message": "Upgrade WebSocket requerido."}})).into_axum();
    }
    match handle_http_request(&state.proxy, &http_req).await {
        Some(resp) => resp.into_axum(),
        None => HttpResponse::json_value(426, &json!({"error": {"message": "Upgrade WebSocket requerido."}})).into_axum(),
    }
}

impl HttpResponse {
    fn into_axum(self) -> Response {
        http_to_axum_response(self)
    }
}

pub fn build_router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/api/ws", get(ws_handler))
        .fallback(any(fallback_handler))
        .with_state(state)
        .layer(axum::extract::DefaultBodyLimit::max(16 * 1024 * 1024))
}

pub struct ServeOutcome {
    pub port: i64,
    pub url: String,
}

/// Sobe o servidor do core (equivalente ao `Bun.serve` de `serveProxy`).
pub async fn serve(
    proxy: Arc<ProxyCore>,
    port: i64,
) -> Result<ServeOutcome, String> {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port as u16))
        .await
        .map_err(|e| e.to_string())?;
    let addr = listener.local_addr().map_err(|e| e.to_string())?;
    let app_state = Arc::new(AppState {
        proxy: proxy.clone(),
        supervisor: None,
        shutdown_signal: AbortSignal::new(),
    });
    let url = format!("http://127.0.0.1:{}/", addr.port());
    let shutdown_signal = app_state.shutdown_signal.clone();
    let server = axum::serve(listener, build_router(app_state)).with_graceful_shutdown(async move {
        shutdown_signal.wait_aborted().await;
    });
    let proxy2 = proxy.clone();
    tokio::spawn(async move {
        let _ = server.await;
        let _ = &proxy2;
    });
    Ok(ServeOutcome { port: addr.port() as i64, url })
}

pub async fn serve_with_supervisor(
    proxy: Arc<ProxyCore>,
    supervisor: Arc<Supervisor>,
    port: i64,
) -> Result<(ServeOutcome, Arc<AppState>), String> {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port as u16))
        .await
        .map_err(|e| e.to_string())?;
    let addr = listener.local_addr().map_err(|e| e.to_string())?;
    let app_state = Arc::new(AppState {
        proxy: proxy.clone(),
        supervisor: Some(supervisor),
        shutdown_signal: AbortSignal::new(),
    });
    let url = format!("http://127.0.0.1:{}/", addr.port());
    let shutdown_signal = app_state.shutdown_signal.clone();
    let server = axum::serve(listener, build_router(app_state.clone())).with_graceful_shutdown(async move {
        shutdown_signal.wait_aborted().await;
    });
    tokio::spawn(async move {
        let _ = server.await;
    });
    Ok((ServeOutcome { port: addr.port() as i64, url }, app_state))
}

pub fn _unused(_: HashMap<String, String>) {}
