//! Telemetria e feedback do NOVIDIA Harness.
//!
//! O crate cobre os pacotes `telemetry` e `feedback` do deepseek-harness:
//! coleta de eventos de uso do harness, armazenamento local rotacionado em
//! JSONL, agregação por modelo/provider/dia/ferramenta, exportação (JSON/CSV)
//! com consentimento explícito, envio de feedback do usuário e leitura da
//! telemetria do proxy NVIDIA local.
//!
//! Princípios:
//!
//! - Nada sai da máquina sem consentimento explícito (`consent`) e sem que o
//!   opt-out global (`opt_out`) esteja desligado.
//! - Segredos nunca são gravados: todo texto passa por [`sanitize::sanitize_text`]
//!   antes de tocar o disco ou a rede.
//! - A biblioteca não usa `unwrap`/`expect`; erros são `TelemetryError`.

pub mod aggregate;
pub mod error;
pub mod event;
pub mod export;
pub mod feedback;
pub mod proxy;
pub mod recorder;
pub mod sanitize;

pub use aggregate::{AggregateReport, AggregateTotals, Aggregator, Dimension, GroupMetrics};
pub use error::TelemetryError;
pub use event::{EventStatus, TELEMETRY_EVENT_SCHEMA_VERSION, TelemetryErrorInfo, TelemetryEvent};
pub use export::{DeliveryStatus, ExportFormat, Exporter, ExporterConfig, PrivacyMode, SkipReason};
pub use feedback::{
    Feedback, FeedbackAttachment, FeedbackCategory, FeedbackCollector, FeedbackCollectorConfig,
    FeedbackDeliveryStatus, FeedbackRating, FeedbackSkipReason,
};
pub use proxy::{
    ModelTokenUsage, ProxyDailyTelemetry, ProxyItemTelemetry, ProxyModelTelemetry,
    ProxyRunTelemetry, ProxyTelemetryClient, ProxyTelemetryEvent, ProxyTelemetrySnapshot,
    ProxyTelemetryTotals,
};
pub use recorder::{RecorderConfig, TelemetryRecorder};
pub use sanitize::{sanitize_field, sanitize_text};
