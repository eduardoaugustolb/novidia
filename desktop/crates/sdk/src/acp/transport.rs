//! Transportes ACP: JSON-RPC sobre stdio e pares em memoria para testes.

use std::process::Stdio;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::{Mutex, mpsc};

use crate::error::{Result, SdkError};

/// Transporte de mensagens JSON-RPC ACP.
#[async_trait]
pub trait AcpTransport: Send + Sync {
    /// Envia uma mensagem JSON.
    async fn write(&self, message: &Value) -> Result<()>;
    /// Le a proxima mensagem; `None` significa fim do transporte.
    async fn read(&self) -> Result<Option<Value>>;
    /// Encerra o transporte.
    async fn close(&self) -> Result<()> {
        Ok(())
    }
}

/// Transporte ACP sobre stdio de um processo filho.
pub struct StdioTransport {
    stdin: Mutex<Option<ChildStdin>>,
    stdout: Mutex<BufReader<ChildStdout>>,
    child: Mutex<Option<Child>>,
}

impl StdioTransport {
    /// Inicializa o transporte sobre um processo ja iniciado.
    pub fn new(mut child: Child) -> Result<Self> {
        let stdin = child.stdin.take().ok_or_else(|| {
            SdkError::protocol("processo ACP nao possui stdin conectado para escrita")
        })?;
        let stdout = child.stdout.take().ok_or_else(|| {
            SdkError::protocol("processo ACP nao possui stdout conectado para leitura")
        })?;
        Ok(Self {
            stdin: Mutex::new(Some(stdin)),
            stdout: Mutex::new(BufReader::new(stdout)),
            child: Mutex::new(Some(child)),
        })
    }

    /// Inicia um processo e conecta o transporte a ele.
    pub async fn spawn(command: impl AsRef<std::ffi::OsStr>) -> Result<Self> {
        let child = Command::new(command)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()?;
        Self::new(child)
    }

    /// Inicia um processo com argumentos e diretorio de trabalho.
    pub async fn spawn_with(
        command: impl AsRef<std::ffi::OsStr>,
        args: &[String],
        cwd: Option<std::path::PathBuf>,
    ) -> Result<Self> {
        let mut builder = Command::new(command);
        builder
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true);
        if let Some(cwd) = cwd {
            builder.current_dir(cwd);
        }
        let child = builder.spawn()?;
        Self::new(child)
    }
}

#[async_trait]
impl AcpTransport for StdioTransport {
    async fn write(&self, message: &Value) -> Result<()> {
        let mut guard = self.stdin.lock().await;
        let stdin = guard
            .as_mut()
            .ok_or_else(|| SdkError::closed("stdin ACP ja encerrado"))?;
        let payload = serde_json::to_string(message)?;
        stdin.write_all(payload.as_bytes()).await?;
        stdin.write_all(b"\n").await?;
        stdin.flush().await?;
        Ok(())
    }

    async fn read(&self) -> Result<Option<Value>> {
        let mut guard = self.stdout.lock().await;
        let mut line = String::new();
        loop {
            line.clear();
            let read = guard.read_line(&mut line).await?;
            if read == 0 {
                return Ok(None);
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            match serde_json::from_str(trimmed) {
                Ok(value) => return Ok(Some(value)),
                Err(error) => {
                    tracing::warn!(%error, "linha ACP ignorada por JSON invalido");
                    continue;
                }
            }
        }
    }

    async fn close(&self) -> Result<()> {
        {
            let mut guard = self.stdin.lock().await;
            guard.take();
        }
        let mut guard = self.child.lock().await;
        if let Some(mut child) = guard.take() {
            if let Err(error) = child.kill().await {
                tracing::debug!(%error, "processo ACP ja encerrado");
            }
            let _ = child.wait().await;
        }
        Ok(())
    }
}

/// Transporte em memoria, usado em testes e integracoes embutidas.
#[derive(Clone, Debug)]
pub struct ChannelTransport {
    outbox: mpsc::UnboundedSender<Value>,
    inbox: Arc<Mutex<mpsc::UnboundedReceiver<Value>>>,
}

impl ChannelTransport {
    /// Cria um par de transportes conectados entre si.
    pub fn pair() -> (ChannelTransport, ChannelTransport) {
        let (left_tx, left_rx) = mpsc::unbounded_channel::<Value>();
        let (right_tx, right_rx) = mpsc::unbounded_channel::<Value>();
        (
            ChannelTransport {
                outbox: left_tx,
                inbox: Arc::new(Mutex::new(right_rx)),
            },
            ChannelTransport {
                outbox: right_tx,
                inbox: Arc::new(Mutex::new(left_rx)),
            },
        )
    }
}

#[async_trait]
impl AcpTransport for ChannelTransport {
    async fn write(&self, message: &Value) -> Result<()> {
        self.outbox
            .send(message.clone())
            .map_err(|_| SdkError::closed("par ACP em memoria encerrado"))
    }

    async fn read(&self) -> Result<Option<Value>> {
        let mut guard = self.inbox.lock().await;
        let value = guard
            .recv()
            .await
            .ok_or_else(|| SdkError::closed("par ACP em memoria encerrado"))?;
        Ok(Some(value))
    }
}

/// Envolve qualquer transporte em um `Arc` dinamico.
pub type SharedTransport = Arc<dyn AcpTransport>;
