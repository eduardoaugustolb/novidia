//! Contexto de tempo: data/hora atual, fuso horário e duração da sessão.
//!
//! O harness original (`time-context`) injeta no prompt uma leitura de relógio
//! com formato ISO, o fuso em uso e o tempo decorrido desde a última
//! mensagem visível ao modelo. Aqui o mesmo papel é played por um bloco de
//! contexto gerado sob demanda: o runtime chama
//! [`ContextRuntime::time_context`](crate::ContextRuntime::time_context) antes
//! de cada requisição e injeta o bloco resultante no prompt.

use chrono::{DateTime, Datelike, Local, Offset, Timelike};

/// Rótulo do fuso exibido no bloco de tempo.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TimeContextConfig {
    /// Rótulo IANA explícito do fuso (ex.: `America/Sao_Paulo`).
    ///
    /// Quando ausente, o crate tenta derivar o fuso do sistema a partir de
    /// `/etc/localtime` e, se não for possível, usa o deslocamento UTC.
    pub time_zone: Option<String>,
}

/// Formata o deslocamento UTC no formato `+HH:MM` (ou `-HH:MM`).
pub(crate) fn format_offset(offset_seconds: i32) -> String {
    let sign = if offset_seconds < 0 { '-' } else { '+' };
    let total = offset_seconds.abs();
    format!("{sign}{:02}:{:02}", total / 3600, (total % 3600) / 60)
}

/// Formata um instante no formato ISO do harness original
/// (`YYYY-MM-DDTHH:MM:SS+HH:MM[Zone]`).
#[must_use]
pub fn format_timestamp(now: DateTime<Local>, zone_label: &str) -> String {
    let offset = now.offset().fix().local_minus_utc();
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}{}[{}]",
        now.year(),
        now.month(),
        now.day(),
        now.hour(),
        now.minute(),
        now.second(),
        format_offset(offset),
        zone_label
    )
}

/// Formata uma duração em unidades compactas (`1d 2h 3m 4s`).
///
/// Durações negativas são tratadas como zero, como no original.
#[must_use]
pub fn format_duration(elapsed: chrono::Duration) -> String {
    let total = elapsed.num_seconds().max(0);
    let days = total / 86_400;
    let hours = (total % 86_400) / 3600;
    let minutes = (total % 3600) / 60;
    let seconds = total % 60;

    let mut parts = Vec::new();
    if days > 0 {
        parts.push(format!("{days}d"));
    }
    if hours > 0 {
        parts.push(format!("{hours}h"));
    }
    if minutes > 0 {
        parts.push(format!("{minutes}m"));
    }
    parts.push(format!("{seconds}s"));
    parts.join(" ")
}

/// Deriva o nome IANA do fuso local a partir do link `/etc/localtime`.
///
/// Retorna `None` quando o sistema não expõe esse link (Windows, contêineres
/// minimalistas, etc.).
pub(crate) async fn detect_local_zone() -> Option<String> {
    let target = tokio::fs::read_link("/etc/localtime").await.ok()?;
    let text = target.to_string_lossy().into_owned();
    let name = text
        .rsplit_once("zoneinfo/")
        .map(|(_, rest)| rest.to_owned())?;
    if name.is_empty() { None } else { Some(name) }
}
