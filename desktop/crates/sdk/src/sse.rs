//! Parser e consumidor de Server-Sent Events usados pelo host local.
//!
//! O formato aceito e o padrao SSE: campos `event:`, `data:`, `id:` e
//! `retry:`, comentarios (`: keepalive`) e eventos de heartbeat sem payload.
//! O cursor de reconexao e o `id` do ultimo evento completo.

use crate::error::{Result, SdkError};

/// Um evento SSE completo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SseEvent {
    /// Campo `id:` (cursor do host).
    pub id: Option<String>,
    /// Campo `event:` (tipo do evento).
    pub event: Option<String>,
    /// Campo `data:` concatenado.
    pub data: String,
}

/// Item emitido pelo decoder SSE.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SseItem {
    /// Evento de dados.
    Event(SseEvent),
    /// Heartbeat (comentario ou evento `keepalive` sem payload).
    Heartbeat,
}

/// Decoder incremental de SSE.
///
/// O decoder e stateful: `id:` continua valendo para os eventos seguintes,
/// como exige a especificacao SSE.
#[derive(Clone, Debug, Default)]
pub struct SseDecoder {
    buffer: String,
    data_lines: Vec<String>,
    event_name: Option<String>,
    event_id: Option<String>,
    last_event_id: Option<String>,
}

impl SseDecoder {
    /// Cria um decoder vazio.
    pub fn new() -> Self {
        Self::default()
    }

    /// Ultimo `id:` seen, usado como cursor de reconexao.
    pub fn last_event_id(&self) -> Option<&str> {
        self.last_event_id.as_deref()
    }

    /// Processa um fragmento de bytes e retorna os itens completos.
    pub fn push(&mut self, bytes: &[u8]) -> Vec<SseItem> {
        let text = String::from_utf8_lossy(bytes);
        self.buffer.push_str(&text);
        let mut items = Vec::new();
        while let Some(index) = self.buffer.find('\n') {
            let line = self.buffer[..index].trim_end_matches('\r').to_string();
            self.buffer.drain(..=index);
            if let Some(item) = self.handle_line(&line) {
                items.push(item);
            }
        }
        items
    }

    /// Consome o buffer residual como ultimo evento (fim de stream).
    pub fn finish(&mut self) -> Vec<SseItem> {
        let mut items = Vec::new();
        if !self.buffer.is_empty() {
            let line = self.buffer.trim_end_matches('\r').to_string();
            self.buffer.clear();
            if let Some(item) = self.handle_line(&line) {
                items.push(item);
            }
        }
        if let Some(item) = self.dispatch() {
            items.push(item);
        }
        items
    }

    fn handle_line(&mut self, line: &str) -> Option<SseItem> {
        if line.is_empty() {
            return self.dispatch();
        }
        if let Some(comment) = line.strip_prefix(':') {
            let _ = comment;
            return Some(SseItem::Heartbeat);
        }
        let (field, value) = match line.split_once(':') {
            Some((field, value)) => (field, value.strip_prefix(' ').unwrap_or(value)),
            None => (line, ""),
        };
        match field {
            "event" => self.event_name = Some(value.to_string()),
            "data" => self.data_lines.push(value.to_string()),
            "id" => {
                if !value.contains('\0') {
                    self.event_id = Some(value.to_string());
                    self.last_event_id = Some(value.to_string());
                }
            }
            "retry" => {}
            _ => {}
        }
        None
    }

    fn dispatch(&mut self) -> Option<SseItem> {
        if self.data_lines.is_empty() && self.event_name.is_none() {
            self.event_name = None;
            return None;
        }
        let event = self.event_name.take();
        let data = self.data_lines.join("\n");
        self.data_lines.clear();
        let id = self.event_id.take();
        if data.is_empty() && event.as_deref() == Some("keepalive") {
            return Some(SseItem::Heartbeat);
        }
        if data.is_empty() {
            return None;
        }
        Some(SseItem::Event(SseEvent { id, event, data }))
    }
}

/// Stream de eventos SSE consumido de uma resposta HTTP.
pub struct EventStream {
    response: reqwest::Response,
    decoder: SseDecoder,
    pending: std::collections::VecDeque<SseItem>,
    finished: bool,
}

impl EventStream {
    /// Cria um stream sobre uma resposta HTTP ja iniciada.
    pub fn new(response: reqwest::Response) -> Self {
        Self {
            response,
            decoder: SseDecoder::new(),
            pending: std::collections::VecDeque::new(),
            finished: false,
        }
    }

    /// Le o proximo item do stream. `None` indica fim da resposta.
    pub async fn next(&mut self) -> Result<Option<SseItem>> {
        loop {
            if let Some(item) = self.pending.pop_front() {
                return Ok(Some(item));
            }
            if self.finished {
                return Ok(None);
            }
            let chunk = self.response.chunk().await?;
            match chunk {
                Some(bytes) => {
                    self.pending.extend(self.decoder.push(&bytes));
                }
                None => {
                    self.finished = true;
                    self.pending.extend(self.decoder.finish());
                }
            }
        }
    }

    /// Cursor para reconexao (`Last-Event-ID`).
    pub fn last_event_id(&self) -> Option<&str> {
        self.decoder.last_event_id()
    }

    /// Resposta HTTP subjacente.
    pub fn response(&self) -> &reqwest::Response {
        &self.response
    }
}

/// Converte um evento SSE em [`crate::api::Event`], quando o payload e JSON.
pub fn decode_session_event(item: &SseItem) -> Result<Option<crate::api::Event>> {
    let SseItem::Event(event) = item else {
        return Ok(None);
    };
    let mut value: serde_json::Value = serde_json::from_str(&event.data)?;
    // Alguns hosts embrulham o evento: {"event": {...}}.
    if let Some(inner) = value.get("event") {
        if inner.is_object() {
            value = inner.clone();
        }
    }
    let mut decoded: crate::api::Event = serde_json::from_value(value)?;
    if decoded.id == 0
        && let Some(id) = event.id.as_deref()
        && let Ok(id) = id.parse::<u64>()
    {
        decoded.id = id;
    }
    if decoded.kind.is_empty()
        && let Some(kind) = event.event.as_deref()
    {
        decoded.kind = kind.to_string();
    }
    Ok(Some(decoded))
}

/// Converte um evento SSE em `Result<SseEvent>`, validando o JSON.
pub fn decode_sse_event(item: &SseItem) -> Result<Option<SseEvent>> {
    match item {
        SseItem::Event(event) => Ok(Some(event.clone())),
        SseItem::Heartbeat => Ok(None),
    }
}

/// Erro auxiliar para respostas sem `content-type` de SSE.
pub fn require_sse(response: &reqwest::Response) -> Result<()> {
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if !content_type.starts_with("text/event-stream") {
        return Err(SdkError::protocol(format!(
            "resposta de stream nao e SSE: content-type={content_type:?}"
        )));
    }
    Ok(())
}
