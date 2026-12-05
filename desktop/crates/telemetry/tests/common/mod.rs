//! Utilitários compartilhados pelos testes do crate.
//!
//! Cada binário de teste compila este módulo separadamente, por isso itens
//! usados apenas por um subconjunto de testes geram aviso de código morto.
#![allow(dead_code)]

use std::path::PathBuf;
use std::sync::Arc;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::Mutex;
use uuid::Uuid;

/// Diretório temporário único por teste.
pub fn temp_dir(label: &str) -> PathBuf {
    std::env::temp_dir().join(format!("novidia-telemetry-{label}-{}", Uuid::new_v4()))
}

/// Resposta fixa de um servidor HTTP de teste.
#[derive(Clone)]
pub struct TestServer {
    pub url: String,
    pub requests: Arc<Mutex<Vec<String>>>,
}

impl TestServer {
    pub async fn start(status: &'static str, body: &'static str) -> TestServer {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind do servidor de teste");
        let address = listener.local_addr().expect("endereço local");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&requests);
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let mut buffer = vec![0u8; 8192];
                let read = socket.read(&mut buffer).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&buffer[..read]).to_string();
                captured.lock().await.push(request);
                let response = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(response.as_bytes()).await;
                let _ = socket.shutdown().await;
            }
        });
        TestServer {
            url: format!("http://{address}"),
            requests,
        }
    }

    pub async fn request_count(&self) -> usize {
        self.requests.lock().await.len()
    }
}
