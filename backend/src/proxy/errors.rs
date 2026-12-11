//! Erros e classificação de falhas — port de `backend/proxy/failures.ts`.

use std::collections::HashMap;
use std::fmt;

#[derive(Debug, Clone)]
pub struct UpstreamError {
    status: i64,
    message: String,
    headers: HashMap<String, String>,
    /// Dica de classificação quando a origem é um erro tipado (ex.: timeout
    /// do orquestrador vira `stall` antes de qualquer regex, como no TS).
    failure_hint: Option<FailureKind>,
}

impl UpstreamError {
    pub fn new(status: i64, message: String) -> Self {
        UpstreamError { status, message, headers: HashMap::new(), failure_hint: None }
    }
    pub fn with_header(mut self, name: &str, value: String) -> Self {
        self.headers.insert(name.to_string(), value);
        self
    }
    pub fn set_header(&mut self, name: &str, value: String) {
        self.headers.insert(name.to_string(), value);
    }
    pub fn with_failure_hint(mut self, hint: FailureKind) -> Self {
        self.failure_hint = Some(hint);
        self
    }
    pub fn status(&self) -> i64 {
        self.status
    }
    pub fn message(&self) -> &str {
        &self.message
    }
    pub fn header(&self, name: &str) -> Option<String> {
        self.headers.get(name).cloned()
    }
    pub fn headers(&self) -> &HashMap<String, String> {
        &self.headers
    }
    pub fn failure_hint(&self) -> Option<FailureKind> {
        self.failure_hint
    }
    pub fn failure_hint_is_stall(&self) -> bool {
        self.failure_hint == Some(FailureKind::Stall)
    }
    pub fn is_model_circuit_error(&self) -> bool {
        self.status == 503
            && self.message == "O modelo está temporariamente indisponível."
            && self.headers.contains_key("retry-after")
    }
}

impl fmt::Display for UpstreamError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}
impl std::error::Error for UpstreamError {}

#[derive(Debug, Clone)]
pub struct ModelCircuitError {
    inner: UpstreamError,
}

impl ModelCircuitError {
    pub fn new(retry_after_secs: i64) -> Self {
        ModelCircuitError {
            inner: UpstreamError::new(
                503,
                "O modelo está temporariamente indisponível.".to_string(),
            )
            .with_header("retry-after", retry_after_secs.to_string()),
        }
    }
    pub fn status(&self) -> i64 {
        self.inner.status()
    }
    pub fn message(&self) -> &str {
        self.inner.message()
    }
    pub fn header(&self, name: &str) -> Option<String> {
        self.inner.header(name)
    }
    pub fn into_upstream(self) -> UpstreamError {
        self.inner
    }
    pub fn as_upstream(&self) -> &UpstreamError {
        &self.inner
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeoutPhase {
    FirstByte,
    Stall,
}

#[derive(Debug, Clone)]
pub struct OrchestratorTimeoutError {
    timeout_ms: i64,
    phase: TimeoutPhase,
}

impl OrchestratorTimeoutError {
    pub fn new(timeout_ms: i64, phase: TimeoutPhase) -> Self {
        OrchestratorTimeoutError { timeout_ms, phase }
    }
    pub fn timeout_ms(&self) -> i64 {
        self.timeout_ms
    }
    pub fn phase(&self) -> TimeoutPhase {
        self.phase
    }
    pub fn status(&self) -> i64 {
        504
    }
    pub fn message(&self) -> String {
        match self.phase {
            TimeoutPhase::FirstByte => format!(
                "O modelo excedeu a janela de resposta do orquestrador ({} ms).",
                self.timeout_ms
            ),
            TimeoutPhase::Stall => format!(
                "O modelo parou de responder dentro do prazo do orquestrador ({} ms).",
                self.timeout_ms
            ),
        }
    }
    pub fn into_upstream(self) -> UpstreamError {
        UpstreamError::new(504, self.message()).with_failure_hint(FailureKind::Stall)
    }
}

#[derive(Debug, Clone)]
pub struct OutputBudgetError {
    inner: UpstreamError,
}

impl OutputBudgetError {
    pub fn new() -> Self {
        OutputBudgetError {
            inner: UpstreamError::new(
                502,
                "O GLM atingiu o limite de saída sem gerar texto nem ferramentas. Aumente --glm-min-output-tokens ou compacte a conversa.".to_string(),
            ),
        }
    }
    pub fn status(&self) -> i64 {
        self.inner.status()
    }
    pub fn message(&self) -> &str {
        self.inner.message()
    }
    pub fn into_upstream(self) -> UpstreamError {
        self.inner
    }
}
impl Default for OutputBudgetError {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone)]
pub struct BusyError {
    pub retry_after_secs: i64,
    message: String,
}

impl BusyError {
    pub fn new(retry_after_secs: i64, message: &str) -> Self {
        BusyError { retry_after_secs, message: message.to_string() }
    }
    pub fn message(&self) -> &str {
        &self.message
    }
}
impl fmt::Display for BusyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}
impl std::error::Error for BusyError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FailureKind {
    Captcha,
    RateLimit,
    Consent,
    Auth,
    Client,
    Browser,
    Stall,
    Server,
}

impl FailureKind {
    pub fn all() -> [FailureKind; 8] {
        [
            FailureKind::Captcha,
            FailureKind::RateLimit,
            FailureKind::Consent,
            FailureKind::Auth,
            FailureKind::Client,
            FailureKind::Browser,
            FailureKind::Stall,
            FailureKind::Server,
        ]
    }
    pub fn as_str(&self) -> &'static str {
        match self {
            FailureKind::Captcha => "captcha",
            FailureKind::RateLimit => "rate_limit",
            FailureKind::Consent => "consent",
            FailureKind::Auth => "auth",
            FailureKind::Client => "client",
            FailureKind::Browser => "browser",
            FailureKind::Stall => "stall",
            FailureKind::Server => "server",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FailurePolicy {
    pub tries: i64,
    pub base_ms: i64,
    pub cooldown429_ms: Option<i64>,
}

/// Cada tentativa cunha um token de captcha novo, logo o custo não é zero.
pub fn failure_defaults(kind: FailureKind) -> FailurePolicy {
    match kind {
        FailureKind::Captcha => FailurePolicy { tries: 3, base_ms: 0, cooldown429_ms: None },
        // O 529 é a plataforma congestionada; esperar 8 s e depois 16 s castiga o cliente.
        FailureKind::RateLimit => FailurePolicy { tries: 4, base_ms: 2_000, cooldown429_ms: Some(60_000) },
        FailureKind::Stall => FailurePolicy { tries: 2, base_ms: 1_000, cooldown429_ms: None },
        FailureKind::Browser => FailurePolicy { tries: 4, base_ms: 2_000, cooldown429_ms: None },
        FailureKind::Server => FailurePolicy { tries: 3, base_ms: 1_500, cooldown429_ms: None },
        FailureKind::Consent => FailurePolicy { tries: 2, base_ms: 1_000, cooldown429_ms: None },
        FailureKind::Auth => FailurePolicy { tries: 0, base_ms: 0, cooldown429_ms: None },
        FailureKind::Client => FailurePolicy { tries: 1, base_ms: 0, cooldown429_ms: None },
    }
}

pub fn extract_max_images_limit(message: &str) -> Option<i64> {
    // /\bAt most (\d+) image(?:\(s\)|s)? may be provided in one prompt\b/i
    let lower = message.to_ascii_lowercase();
    let needle = "at most ";
    let start = lower.find(needle)?;
    // \b antes de "At": o caractere anterior (se houver) não é [A-Za-z0-9_].
    if start > 0 {
        let prev = lower.as_bytes()[start - 1];
        if prev.is_ascii_alphanumeric() || prev == b'_' {
            return None;
        }
    }
    let rest = &message[start + needle.len()..];
    let digit_len = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digit_len == 0 {
        return None;
    }
    let limit: i64 = rest[..digit_len].parse().ok()?;
    let after = rest[digit_len..].strip_prefix(' ')?;
    let lower_after = after.to_ascii_lowercase();
    let tail = lower_after
        .strip_prefix("image")
        .map(|t| {
            if let Some(t) = t.strip_prefix("(s)") {
                t
            } else if let Some(t) = t.strip_prefix('s') {
                t
            } else {
                t
            }
        })?;
    if !tail.starts_with(" may be provided in one prompt") {
        return None;
    }
    let end = tail.find(" may be provided in one prompt").unwrap() + " may be provided in one prompt".len();
    // \b depois de "prompt": próximo char não é [A-Za-z0-9_].
    if let Some(c) = tail[end..].chars().next() {
        if c.is_ascii_alphanumeric() || c == '_' {
            return None;
        }
    }
    Some(limit)
}

pub fn is_client_validation_message(message: &str) -> bool {
    extract_max_images_limit(message).is_some()
}

fn re(pattern: &str) -> regex::Regex {
    regex::Regex::new(pattern).expect("regex estatica invalida")
}

pub fn classify(error: &UpstreamError) -> FailureKind {
    if let Some(hint) = error.failure_hint {
        return hint;
    }
    let status = error.status();
    let message = error.message();
    if re("(?i)captcha|token is invalid").is_match(message) {
        return FailureKind::Captcha;
    }
    if status == 429 || status == 529 || re("(?i)rate.?limit|too many|queue").is_match(message) {
        return FailureKind::RateLimit;
    }
    if status == 401 || status == 403 {
        return FailureKind::Auth;
    }
    if re("(?i)Aviso de uso pendente|aviso de privacidade|Acknowledge").is_match(message) {
        return FailureKind::Consent;
    }
    if re("(?i)parou de enviar|não iniciou a geração|Timeout").is_match(message) {
        return FailureKind::Stall;
    }
    if re("(?i)interrompeu|Target closed|has been closed|crash|browser|Navegador indisponível").is_match(message) {
        return FailureKind::Browser;
    }
    if (400..500).contains(&status) || is_client_validation_message(message) {
        return FailureKind::Client;
    }
    FailureKind::Server
}

/// `retryDelay` do TS com fonte de aleatoriedade injetável (testes).
/// `random_unit` deve estar em [0, 1): no TS é `Math.random()`.
pub fn retry_delay_with(
    attempt: i64,
    base_ms: i64,
    error: &UpstreamError,
    fallback_ms: i64,
    random_unit: f64,
) -> i64 {
    let header = error.header("retry-after").map(|h| h.trim().to_string());
    let suggested: Option<f64> = header.as_deref().map(|h| {
        if !h.is_empty() && h.bytes().all(|b| b.is_ascii_digit()) {
            h.parse::<f64>().unwrap_or(f64::NAN) * 1_000.0
        } else {
            parse_http_date_ms(h)
        }
    });
    if error.status() == 429 {
        if let Some(s) = suggested {
            if s.is_finite() {
                let v = s.max(0.0).max(base_ms as f64);
                return v.round() as i64;
            }
        }
    }
    if base_ms == 0 {
        return 0;
    }
    if fallback_ms != 0 {
        return fallback_ms;
    }
    let exponential = base_ms as f64 * 2f64.powi((attempt - 1) as i32);
    let floor = suggested.filter(|s| s.is_finite()).unwrap_or(0.0);
    let capped = exponential.max(floor).min(60_000.0);
    (capped * (1.0 + random_unit * 0.25)).round() as i64
}

fn parse_http_date_ms(value: &str) -> f64 {
    // `new Date(header).getTime() - Date.now()` no TS; aqui tentamos os
    // formatos de data HTTP usuais e devolvemos NaN se falhar.
    let now = chrono::Utc::now().timestamp_millis();
    for fmt in [
        "%a, %d %b %Y %H:%M:%S GMT",
        "%A, %d-%b-%y %H:%M:%S GMT",
        "%a %b %e %H:%M:%S %Y",
    ] {
        if let Ok(dt) = chrono::NaiveDateTime::parse_from_str(value, fmt) {
            return (dt.and_utc().timestamp_millis() - now) as f64;
        }
    }
    if let Ok(dt) = chrono::DateTime::parse_from_rfc2822(value) {
        return (dt.timestamp_millis() - now) as f64;
    }
    f64::NAN
}

/// `sleep`/`retryDelay` de produção (Math.random -> thread_rng).
pub fn retry_delay(attempt: i64, base_ms: i64, error: &UpstreamError) -> i64 {
    use rand::Rng;
    let r: f64 = rand::rng().random();
    retry_delay_with(attempt, base_ms, error, 0, r)
}

/// `retryDelay(attempt, base, error, fallback)` de produção.
pub fn retry_delay_ms(attempt: i64, base_ms: i64, error: &UpstreamError, fallback_ms: i64) -> i64 {
    use rand::Rng;
    let r: f64 = rand::rng().random();
    retry_delay_with(attempt, base_ms, error, fallback_ms, r)
}
