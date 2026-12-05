//! Agregação de eventos em métricas por modelo, provider, dia e ferramenta.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use serde::{Deserialize, Serialize};

use crate::event::{EventStatus, TelemetryEvent};

/// Dimensões suportadas pela agregação.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Dimension {
    /// Agrupa por modelo.
    Model,
    /// Agrupa por provider.
    Provider,
    /// Agrupa por dia (UTC).
    Day,
    /// Agrupa por ferramenta usada.
    Tool,
}

/// Totais consolidados de um conjunto de eventos.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AggregateTotals {
    /// Quantidade de eventos agregados.
    pub events: u64,
    /// Quantidade de sessões distintas.
    pub sessions: u64,
    /// Tokens de entrada somados.
    pub input_tokens: u64,
    /// Tokens de saída somados.
    pub output_tokens: u64,
    /// Soma de tokens de entrada e saída.
    pub total_tokens: u64,
    /// Latência mediana (p50) em milissegundos.
    pub latency_p50_ms: u64,
    /// Latência p95 em milissegundos.
    pub latency_p95_ms: u64,
    /// Eventos com erro.
    pub errors: u64,
    /// Proporção de eventos com erro (0.0 a 1.0).
    pub error_rate: f64,
    /// Custo estimado somado.
    pub estimated_cost_usd: f64,
    /// Chamadas de ferramenta contabilizadas.
    pub tool_calls: u64,
}

/// Métricas de um grupo (uma chave de uma dimensão).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GroupMetrics {
    /// Chave do grupo (modelo, provider, dia ou ferramenta).
    pub key: String,
    /// Eventos no grupo.
    pub events: u64,
    /// Sessões distintas no grupo.
    pub sessions: u64,
    /// Tokens de entrada somados.
    pub input_tokens: u64,
    /// Tokens de saída somados.
    pub output_tokens: u64,
    /// Soma de tokens de entrada e saída.
    pub total_tokens: u64,
    /// Latência mediana (p50) em milissegundos.
    pub latency_p50_ms: u64,
    /// Latência p95 em milissegundos.
    pub latency_p95_ms: u64,
    /// Eventos com erro.
    pub errors: u64,
    /// Proporção de eventos com erro (0.0 a 1.0).
    pub error_rate: f64,
    /// Custo estimado somado.
    pub estimated_cost_usd: f64,
    /// Chamadas de ferramenta contabilizadas.
    pub tool_calls: u64,
}

/// Relatório completo de agregação.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AggregateReport {
    /// Totais gerais.
    pub totals: AggregateTotals,
    /// Métricas por modelo.
    pub by_model: Vec<GroupMetrics>,
    /// Métricas por provider.
    pub by_provider: Vec<GroupMetrics>,
    /// Métricas por dia.
    pub by_day: Vec<GroupMetrics>,
    /// Métricas por ferramenta.
    pub by_tool: Vec<GroupMetrics>,
}

/// Agregador de eventos de telemetria.
#[derive(Debug, Clone, Copy, Default)]
pub struct Aggregator;

impl Aggregator {
    /// Agrega eventos em todas as dimensões suportadas.
    pub fn aggregate(events: &[TelemetryEvent]) -> AggregateReport {
        AggregateReport {
            totals: totals_for(events),
            by_model: Aggregator::by_dimension(events, Dimension::Model),
            by_provider: Aggregator::by_dimension(events, Dimension::Provider),
            by_day: Aggregator::by_dimension(events, Dimension::Day),
            by_tool: Aggregator::by_dimension(events, Dimension::Tool),
        }
    }

    /// Agrega eventos em uma dimensão específica.
    pub fn by_dimension(events: &[TelemetryEvent], dimension: Dimension) -> Vec<GroupMetrics> {
        let mut groups: BTreeMap<String, Vec<&TelemetryEvent>> = BTreeMap::new();
        for event in events {
            for key in keys_for(event, dimension) {
                groups.entry(key).or_default().push(event);
            }
        }
        groups
            .into_iter()
            .map(|(key, group)| metrics_for(&key, &group))
            .collect()
    }
}

fn keys_for(event: &TelemetryEvent, dimension: Dimension) -> Vec<String> {
    match dimension {
        Dimension::Model => vec![event.model.clone()],
        Dimension::Provider => vec![event.provider.clone()],
        Dimension::Day => vec![event.timestamp.format("%Y-%m-%d").to_string()],
        Dimension::Tool => {
            if event.tools.is_empty() {
                vec![String::new()]
            } else {
                event.tools.clone()
            }
        }
    }
}

fn totals_for(events: &[TelemetryEvent]) -> AggregateTotals {
    let mut totals = AggregateTotals {
        events: events.len() as u64,
        sessions: distinct_sessions(events.iter()) as u64,
        ..AggregateTotals::default()
    };
    let mut latencies: Vec<u64> = Vec::with_capacity(events.len());
    for event in events {
        totals.input_tokens = totals.input_tokens.saturating_add(event.input_tokens);
        totals.output_tokens = totals.output_tokens.saturating_add(event.output_tokens);
        totals.total_tokens = totals.total_tokens.saturating_add(event.total_tokens());
        totals.tool_calls = totals.tool_calls.saturating_add(event.tools.len() as u64);
        totals.estimated_cost_usd += event.estimated_cost_usd.unwrap_or(0.0);
        if event.status == EventStatus::Error {
            totals.errors = totals.errors.saturating_add(1);
        }
        latencies.push(event.latency_ms);
    }
    totals.latency_p50_ms = percentile(&mut latencies, 0.50);
    totals.latency_p95_ms = percentile(&mut latencies, 0.95);
    totals.error_rate = error_rate(totals.errors, totals.events);
    totals
}

fn metrics_for(key: &str, events: &[&TelemetryEvent]) -> GroupMetrics {
    let mut metrics = GroupMetrics {
        key: key.to_owned(),
        events: events.len() as u64,
        sessions: distinct_sessions(events.iter().copied()) as u64,
        ..GroupMetrics::default()
    };
    let mut latencies: Vec<u64> = Vec::with_capacity(events.len());
    for event in events {
        metrics.input_tokens = metrics.input_tokens.saturating_add(event.input_tokens);
        metrics.output_tokens = metrics.output_tokens.saturating_add(event.output_tokens);
        metrics.total_tokens = metrics.total_tokens.saturating_add(event.total_tokens());
        metrics.tool_calls = metrics.tool_calls.saturating_add(event.tools.len() as u64);
        metrics.estimated_cost_usd += event.estimated_cost_usd.unwrap_or(0.0);
        if event.status == EventStatus::Error {
            metrics.errors = metrics.errors.saturating_add(1);
        }
        latencies.push(event.latency_ms);
    }
    metrics.latency_p50_ms = percentile(&mut latencies, 0.50);
    metrics.latency_p95_ms = percentile(&mut latencies, 0.95);
    metrics.error_rate = error_rate(metrics.errors, metrics.events);
    metrics
}

fn distinct_sessions<'a>(events: impl Iterator<Item = &'a TelemetryEvent>) -> usize {
    events
        .map(|event| event.session_id.as_str())
        .collect::<HashSet<_>>()
        .len()
}

fn error_rate(errors: u64, events: u64) -> f64 {
    if events == 0 {
        0.0
    } else {
        errors as f64 / events as f64
    }
}

/// Percentil por nearest-rank: o menor valor cujo rank acumulado cobre o
/// percentual pedido.
fn percentile(values: &mut [u64], fraction: f64) -> u64 {
    if values.is_empty() {
        return 0;
    }
    values.sort_unstable();
    let count = values.len();
    let rank = (fraction * count as f64).ceil() as usize;
    let index = rank.saturating_sub(1).min(count - 1);
    values[index]
}

///lista ordenada das chaves presentes em um conjunto de eventos.
pub fn known_models(events: &[TelemetryEvent]) -> Vec<String> {
    let mut models: BTreeSet<String> = BTreeSet::new();
    for event in events {
        models.insert(event.model.clone());
    }
    models.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(model: &str, provider: &str, latency: u64, failed: bool) -> TelemetryEvent {
        let mut event = TelemetryEvent::new("s1", model, provider)
            .with_tokens(10, 5)
            .with_latency_ms(latency);
        event.timestamp =
            chrono::DateTime::from_timestamp(1_767_000_000, 0).unwrap_or_else(chrono::Utc::now);
        if failed {
            event = event.with_error(Some("500"), None);
        }
        event
    }

    #[test]
    fn computes_percentiles() {
        let events = vec![
            event("a", "p", 10, false),
            event("a", "p", 20, false),
            event("a", "p", 30, false),
            event("a", "p", 40, false),
            event("a", "p", 100, true),
        ];
        let report = Aggregator::aggregate(&events);
        assert_eq!(report.totals.latency_p50_ms, 30);
        assert_eq!(report.totals.latency_p95_ms, 100);
        assert_eq!(report.totals.errors, 1);
        assert!((report.totals.error_rate - 0.2).abs() < f64::EPSILON);
        assert_eq!(report.by_model.len(), 1);
    }
}
