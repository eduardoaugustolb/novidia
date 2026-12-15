//! Gravação assíncrona de eventos em JSONL local rotacionado.

use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::fs::{self, File, OpenOptions};
use tokio::io::AsyncWriteExt;
use tokio::sync::{mpsc, oneshot};
use tokio::time::{MissedTickBehavior, interval};

use crate::error::TelemetryError;
use crate::event::TelemetryEvent;

/// Nome base dos arquivos JSONL gravados pelo recorder.
pub const DEFAULT_FILE_PREFIX: &str = "telemetry";

/// Configuração do [`TelemetryRecorder`].
#[derive(Debug, Clone)]
pub struct RecorderConfig {
    /// Diretório onde os arquivos JSONL são gravados.
    pub directory: PathBuf,
    /// Prefixo dos arquivos (`<prefix>.jsonl`, `<prefix>.1.jsonl`, ...).
    pub file_prefix: String,
    /// Tamanho máximo do arquivo corrente antes da rotação, em bytes.
    pub max_file_bytes: u64,
    /// Quantidade máxima de arquivos mantidos (o corrente inclusive).
    pub max_files: usize,
    /// Intervalo do flush periódico.
    pub flush_interval: Duration,
    /// Capacidade da fila entre o chamador e a tarefa de escrita.
    pub buffer_capacity: usize,
    /// Quantidade de eventos que dispara um flush antecipado.
    pub max_batch_size: usize,
}

impl Default for RecorderConfig {
    fn default() -> Self {
        let directory = ivvo_paths::var_os("IVVO_TELEMETRY_DIR")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME")
                    .map(|home| ivvo_paths::dot_dir(PathBuf::from(home)).join("telemetry"))
            })
            .unwrap_or_else(|| ivvo_paths::dot_dir(".").join("telemetry"));
        Self {
            directory,
            file_prefix: DEFAULT_FILE_PREFIX.to_owned(),
            max_file_bytes: 8 * 1024 * 1024,
            max_files: 5,
            flush_interval: Duration::from_secs(30),
            buffer_capacity: 1024,
            max_batch_size: 128,
        }
    }
}

impl RecorderConfig {
    /// Cria uma configuração com o diretório informado e os demais padrões.
    pub fn with_directory(directory: impl Into<PathBuf>) -> Self {
        Self {
            directory: directory.into(),
            ..Self::default()
        }
    }

    /// Caminho do arquivo corrente.
    pub fn current_path(&self) -> PathBuf {
        self.directory.join(format!("{}.jsonl", self.file_prefix))
    }

    /// Caminho do arquivo rotacionado de índice `index` (1 = mais recente).
    pub fn rotated_path(&self, index: usize) -> PathBuf {
        self.directory
            .join(format!("{}.{index}.jsonl", self.file_prefix))
    }
}

enum Command {
    Record(Box<TelemetryEvent>),
    Flush(oneshot::Sender<Result<(), TelemetryError>>),
    Shutdown(oneshot::Sender<Result<(), TelemetryError>>),
}

/// Recorder de telemetria: buffer assíncrono, flush periódico e rotação.
#[derive(Debug)]
pub struct TelemetryRecorder {
    commands: mpsc::Sender<Command>,
    config: RecorderConfig,
}

impl TelemetryRecorder {
    /// Cria o recorder, garante o diretório e inicia a tarefa de escrita.
    pub async fn new(config: RecorderConfig) -> Result<Self, TelemetryError> {
        if config.max_files == 0 {
            return Err(TelemetryError::Config(
                "max_files precisa ser maior que zero".to_owned(),
            ));
        }
        if config.max_file_bytes == 0 {
            return Err(TelemetryError::Config(
                "max_file_bytes precisa ser maior que zero".to_owned(),
            ));
        }
        if config.buffer_capacity == 0 {
            return Err(TelemetryError::Config(
                "buffer_capacity precisa ser maior que zero".to_owned(),
            ));
        }
        fs::create_dir_all(&config.directory).await?;
        let (commands, receiver) = mpsc::channel(config.buffer_capacity);
        let task_config = config.clone();
        tokio::spawn(async move {
            writer_loop(task_config, receiver).await;
        });
        Ok(Self { commands, config })
    }

    /// Configuração efetiva do recorder.
    pub fn config(&self) -> &RecorderConfig {
        &self.config
    }

    /// Enfileira um evento. O evento é sanitizado e validado antes de entrar
    /// no buffer.
    pub async fn record(&self, event: TelemetryEvent) -> Result<(), TelemetryError> {
        let event = event.sanitized();
        event.validate()?;
        self.commands
            .send(Command::Record(Box::new(event)))
            .await
            .map_err(|_| TelemetryError::RecorderClosed)
    }

    /// Enfileira vários eventos preservando a ordem.
    pub async fn record_all<I>(&self, events: I) -> Result<(), TelemetryError>
    where
        I: IntoIterator<Item = TelemetryEvent>,
    {
        for event in events {
            self.record(event).await?;
        }
        Ok(())
    }

    /// Força a escrita do buffer pendente em disco.
    pub async fn flush(&self) -> Result<(), TelemetryError> {
        let (sender, receiver) = oneshot::channel();
        self.commands
            .send(Command::Flush(sender))
            .await
            .map_err(|_| TelemetryError::RecorderClosed)?;
        receiver.await.map_err(|_| TelemetryError::RecorderClosed)?
    }

    /// Escreve o buffer pendente e encerra a tarefa de escrita.
    pub async fn shutdown(self) -> Result<(), TelemetryError> {
        let (sender, receiver) = oneshot::channel();
        self.commands
            .send(Command::Shutdown(sender))
            .await
            .map_err(|_| TelemetryError::RecorderClosed)?;
        receiver.await.map_err(|_| TelemetryError::RecorderClosed)?
    }

    /// Lê todos os eventos gravados (arquivos rotacionados + corrente).
    pub async fn read_events(&self) -> Result<Vec<TelemetryEvent>, TelemetryError> {
        read_events(&self.config).await
    }

    /// Lê os eventos e devolve também a quantidade de linhas inválidas.
    pub async fn read_events_with_errors(
        &self,
    ) -> Result<(Vec<TelemetryEvent>, usize), TelemetryError> {
        read_events_with_errors(&self.config).await
    }
}

/// Lê os eventos de um diretório gravado pelo recorder.
pub async fn read_events(config: &RecorderConfig) -> Result<Vec<TelemetryEvent>, TelemetryError> {
    Ok(read_events_with_errors(config).await?.0)
}

/// Lê os eventos e conta as linhas que não puderam ser interpretadas.
pub async fn read_events_with_errors(
    config: &RecorderConfig,
) -> Result<(Vec<TelemetryEvent>, usize), TelemetryError> {
    let mut events = Vec::new();
    let mut skipped = 0usize;
    for path in ordered_paths(config) {
        let content = match fs::read_to_string(&path).await {
            Ok(content) => content,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        };
        for line in content.lines() {
            if line.trim().is_empty() {
                continue;
            }
            match serde_json::from_str::<TelemetryEvent>(line) {
                Ok(event) => events.push(event),
                Err(error) => {
                    skipped += 1;
                    tracing::warn!(path = %path.display(), %error, "linha de telemetria ignorada");
                }
            }
        }
    }
    Ok((events, skipped))
}

/// Lista os caminhos existentes em ordem cronológica (mais antigo primeiro).
fn ordered_paths(config: &RecorderConfig) -> Vec<PathBuf> {
    let keep = config.max_files.saturating_sub(1);
    let mut paths: Vec<PathBuf> = (1..=keep)
        .rev()
        .map(|index| config.rotated_path(index))
        .collect();
    paths.push(config.current_path());
    paths
}

async fn writer_loop(config: RecorderConfig, mut receiver: mpsc::Receiver<Command>) {
    let mut writer = RotatingWriter::new(config);
    if let Err(error) = writer.open_current().await {
        tracing::error!(%error, "falha ao criar o arquivo de telemetria");
    }
    let mut buffer: Vec<TelemetryEvent> = Vec::new();
    let mut ticker = interval(writer.config.flush_interval);
    ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
    ticker.tick().await;

    loop {
        tokio::select! {
            command = receiver.recv() => {
                match command {
                    Some(Command::Record(event)) => {
                        buffer.push(*event);
                        if buffer.len() >= writer.config.max_batch_size {
                            if let Err(error) = writer.write_batch(&buffer).await {
                                tracing::error!(%error, "falha ao gravar telemetria");
                            }
                            buffer.clear();
                        }
                    }
                    Some(Command::Flush(sender)) => {
                        let result = writer.write_batch(&buffer).await;
                        buffer.clear();
                        let _ = sender.send(result);
                    }
                    Some(Command::Shutdown(sender)) => {
                        let result = writer.write_batch(&buffer).await;
                        buffer.clear();
                        let _ = sender.send(result);
                        break;
                    }
                    None => {
                        if let Err(error) = writer.write_batch(&buffer).await {
                            tracing::error!(%error, "falha ao gravar telemetria no encerramento");
                        }
                        break;
                    }
                }
            }
            _ = ticker.tick() => {
                if let Err(error) = writer.write_batch(&buffer).await {
                    tracing::error!(%error, "falha no flush periódico de telemetria");
                }
                buffer.clear();
            }
        }
    }
}

struct RotatingWriter {
    config: RecorderConfig,
    file: Option<File>,
    bytes: u64,
}

impl RotatingWriter {
    fn new(config: RecorderConfig) -> Self {
        Self {
            config,
            file: None,
            bytes: 0,
        }
    }

    async fn write_batch(&mut self, events: &[TelemetryEvent]) -> Result<(), TelemetryError> {
        if events.is_empty() {
            return Ok(());
        }
        let mut payload = String::new();
        for event in events {
            payload.push_str(&serde_json::to_string(event)?);
            payload.push('\n');
        }
        let bytes = payload.as_bytes();
        let file = self.open_current().await?;
        file.write_all(bytes).await?;
        file.flush().await?;
        self.bytes = self.bytes.saturating_add(bytes.len() as u64);
        if self.bytes >= self.config.max_file_bytes {
            self.rotate().await?;
        }
        Ok(())
    }

    async fn open_current(&mut self) -> Result<&mut File, TelemetryError> {
        if self.file.is_none() {
            let file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(self.config.current_path())
                .await?;
            let bytes = file.metadata().await.map(|meta| meta.len()).unwrap_or(0);
            self.bytes = bytes;
            self.file = Some(file);
        }
        self.file
            .as_mut()
            .ok_or_else(|| TelemetryError::Io(std::io::Error::other("arquivo indisponível")))
    }

    async fn rotate(&mut self) -> Result<(), TelemetryError> {
        self.file = None;
        let keep = self.config.max_files.saturating_sub(1);
        let current = self.config.current_path();
        if keep == 0 {
            match fs::remove_file(&current).await {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
            self.bytes = 0;
            let _ = self.open_current().await?;
            return Ok(());
        }
        for index in (1..=keep).rev() {
            let source = self.config.rotated_path(index);
            if fs::try_exists(&source).await.unwrap_or(false) {
                let destination = self.config.rotated_path(index + 1);
                fs::rename(&source, &destination).await?;
            }
        }
        if fs::try_exists(&current).await.unwrap_or(false) {
            fs::rename(&current, self.config.rotated_path(1)).await?;
        }
        let obsolete = self.config.rotated_path(keep + 1);
        match fs::remove_file(&obsolete).await {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        self.bytes = 0;
        let _ = self.open_current().await?;
        Ok(())
    }
}

/// Remove todos os arquivos JSONL do diretório do recorder.
pub async fn clear(config: &RecorderConfig) -> Result<(), TelemetryError> {
    let keep = config.max_files.saturating_sub(1);
    let mut paths: Vec<PathBuf> = (1..=keep).map(|index| config.rotated_path(index)).collect();
    paths.push(config.current_path());
    for path in paths {
        match fs::remove_file(&path).await {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

/// Caminho do arquivo corrente de um diretório, útil para depuração.
pub fn current_file(config: &RecorderConfig) -> PathBuf {
    config.current_path()
}

/// Verifica se o caminho existe no disco.
pub async fn exists(path: &Path) -> bool {
    fs::try_exists(path).await.unwrap_or(false)
}
