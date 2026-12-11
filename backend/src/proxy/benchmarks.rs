//! Snapshot de benchmarks — port de `backend/proxy/benchmarks.ts`.

use serde::Serialize;

#[derive(Debug, Clone, PartialEq)]
pub struct RequestTimingRow {
    pub id: i64,
    pub at: String,
    pub day: String,
    pub source: String,
    pub model: String,
    pub account: Option<String>,
    pub transport: String,
    pub page_mode: Option<String>,
    pub ok: i64,
    pub failure_kind: Option<String>,
    pub http_status: Option<i64>,
    pub queue_ms: Option<f64>,
    pub page_prep_ms: Option<f64>,
    pub submit_ms: Option<f64>,
    pub dispatch_ms: Option<f64>,
    pub upstream_wait_ms: Option<f64>,
    pub stream_ms: Option<f64>,
    pub first_byte_ms: Option<f64>,
    pub total_ms: f64,
    pub output_tokens: i64,
    pub tokens_per_sec: Option<f64>,
}

impl RequestTimingRow {
    pub fn stage_value(&self, key: &str) -> Option<f64> {
        match key {
            "queue_ms" => self.queue_ms,
            "page_prep_ms" => self.page_prep_ms,
            "submit_ms" => self.submit_ms,
            "dispatch_ms" => self.dispatch_ms,
            "upstream_wait_ms" => self.upstream_wait_ms,
            "stream_ms" => self.stream_ms,
            "first_byte_ms" => self.first_byte_ms,
            "total_ms" => Some(self.total_ms),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct BenchmarkFilter {
    pub model: Option<String>,
    pub transport: Option<String>,
    pub account: Option<String>,
    pub source: Option<String>,
    pub page_mode: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StageStats {
    pub key: &'static str,
    pub label: &'static str,
    pub count: usize,
    pub avg_ms: Option<i64>,
    pub p50_ms: Option<i64>,
    pub p95_ms: Option<i64>,
    pub min_ms: Option<i64>,
    pub max_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BenchmarkGroupStats {
    pub key: String,
    pub samples: usize,
    pub ok: usize,
    pub errors: usize,
    pub success_rate: Option<f64>,
    pub avg_queue_ms: Option<i64>,
    pub avg_page_prep_ms: Option<i64>,
    pub avg_submit_ms: Option<i64>,
    pub avg_dispatch_ms: Option<i64>,
    pub avg_upstream_wait_ms: Option<i64>,
    pub avg_stream_ms: Option<i64>,
    pub avg_first_byte_ms: Option<i64>,
    pub avg_total_ms: Option<i64>,
    pub p50_total_ms: Option<i64>,
    pub p95_total_ms: Option<i64>,
    pub avg_tokens_per_sec: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct BenchmarkSummary {
    pub samples: usize,
    pub ok_count: usize,
    pub error_count: usize,
    pub success_rate: Option<f64>,
    pub avg_total_ms: Option<i64>,
    pub p50_total_ms: Option<i64>,
    pub p95_total_ms: Option<i64>,
    pub avg_ttft_ms: Option<i64>,
    pub avg_tokens_per_sec: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BenchmarkRecent {
    pub id: i64,
    pub at: String,
    pub source: String,
    pub model: String,
    pub account: Option<String>,
    pub transport: String,
    pub page_mode: Option<String>,
    pub ok: bool,
    pub failure_kind: Option<String>,
    pub http_status: Option<i64>,
    pub queue_ms: Option<f64>,
    pub page_prep_ms: Option<f64>,
    pub submit_ms: Option<f64>,
    pub dispatch_ms: Option<f64>,
    pub upstream_wait_ms: Option<f64>,
    pub stream_ms: Option<f64>,
    pub first_byte_ms: Option<f64>,
    pub total_ms: f64,
    pub output_tokens: i64,
    pub tokens_per_sec: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct BenchmarkFilters {
    pub models: Vec<String>,
    pub transports: Vec<String>,
    pub accounts: Vec<String>,
    pub sources: Vec<String>,
    pub page_modes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BenchmarkSnapshot {
    pub summary: BenchmarkSummary,
    pub stages: Vec<StageStats>,
    pub by_page_mode: Vec<BenchmarkGroupStats>,
    pub by_transport: Vec<BenchmarkGroupStats>,
    pub by_model: Vec<BenchmarkGroupStats>,
    pub by_account: Vec<BenchmarkGroupStats>,
    pub recent: Vec<BenchmarkRecent>,
    pub filters: BenchmarkFilters,
}

const STAGE_META: &[(&str, &str)] = &[
    ("queue_ms", "Fila do proxy"),
    ("page_prep_ms", "Preparo / Navegação"),
    ("submit_ms", "Preenchimento e Send"),
    ("dispatch_ms", "Send → POST (hCaptcha)"),
    ("upstream_wait_ms", "Espera NVIDIA / API"),
    ("stream_ms", "Stream SSE"),
    ("first_byte_ms", "TTFT (1º evento)"),
    ("total_ms", "Duração total"),
];

fn valid_numbers(values: &[Option<f64>]) -> Vec<f64> {
    values.iter().filter_map(|v| *v).filter(|v| v.is_finite() && *v >= 0.0).collect()
}

fn js_round(x: f64) -> i64 {
    // Math.round: metade para +infinito.
    (x + 0.5).floor() as i64
}

fn average(values: &[f64]) -> Option<i64> {
    if values.is_empty() {
        return None;
    }
    Some(js_round(values.iter().sum::<f64>() / values.len() as f64))
}

fn percentile(values: &[f64], ratio: f64) -> Option<i64> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let idx = (((sorted.len() as f64 * ratio).ceil() as i64) - 1).clamp(0, sorted.len() as i64 - 1);
    Some(js_round(sorted[idx as usize]))
}

fn to_fixed_1(x: f64) -> f64 {
    // Number(x.toFixed(1))
    (x * 10.0).round() / 10.0
}

fn summarize_group(key: String, rows: &[&RequestTimingRow]) -> BenchmarkGroupStats {
    let ok_rows: Vec<&RequestTimingRow> = rows.iter().filter(|r| r.ok == 1).copied().collect();
    let totals = valid_numbers(&ok_rows.iter().map(|r| Some(r.total_ms)).collect::<Vec<_>>());
    let tps_list: Vec<f64> = ok_rows
        .iter()
        .filter_map(|r| r.tokens_per_sec)
        .filter(|v| v.is_finite() && *v > 0.0)
        .collect();
    let avg_total_source = if !totals.is_empty() {
        totals.clone()
    } else {
        valid_numbers(&rows.iter().map(|r| Some(r.total_ms)).collect::<Vec<_>>())
    };
    BenchmarkGroupStats {
        key,
        samples: rows.len(),
        ok: ok_rows.len(),
        errors: rows.len() - ok_rows.len(),
        success_rate: if rows.is_empty() {
            None
        } else {
            Some(to_fixed_1(ok_rows.len() as f64 / rows.len() as f64 * 100.0))
        },
        avg_queue_ms: average(&valid_numbers(&rows.iter().map(|r| r.queue_ms).collect::<Vec<_>>())),
        avg_page_prep_ms: average(&valid_numbers(&rows.iter().map(|r| r.page_prep_ms).collect::<Vec<_>>())),
        avg_submit_ms: average(&valid_numbers(&rows.iter().map(|r| r.submit_ms).collect::<Vec<_>>())),
        avg_dispatch_ms: average(&valid_numbers(&rows.iter().map(|r| r.dispatch_ms).collect::<Vec<_>>())),
        avg_upstream_wait_ms: average(&valid_numbers(&rows.iter().map(|r| r.upstream_wait_ms).collect::<Vec<_>>())),
        avg_stream_ms: average(&valid_numbers(&ok_rows.iter().map(|r| r.stream_ms).collect::<Vec<_>>())),
        avg_first_byte_ms: average(&valid_numbers(&ok_rows.iter().map(|r| r.first_byte_ms).collect::<Vec<_>>())),
        avg_total_ms: average(&avg_total_source),
        p50_total_ms: percentile(&totals, 0.5),
        p95_total_ms: percentile(&totals, 0.95),
        avg_tokens_per_sec: if tps_list.is_empty() {
            None
        } else {
            Some(to_fixed_1(tps_list.iter().sum::<f64>() / tps_list.len() as f64))
        },
    }
}

fn group_by<F: Fn(&RequestTimingRow) -> String>(rows: &[&RequestTimingRow], pick: F) -> Vec<BenchmarkGroupStats> {
    let mut order: Vec<String> = Vec::new();
    let mut buckets: Vec<Vec<&RequestTimingRow>> = Vec::new();
    for row in rows {
        let key = pick(row);
        if let Some(pos) = order.iter().position(|k| *k == key) {
            buckets[pos].push(row);
        } else {
            order.push(key);
            buckets.push(vec![row]);
        }
    }
    let mut groups: Vec<BenchmarkGroupStats> = order
        .into_iter()
        .zip(buckets)
        .map(|(key, items)| summarize_group(key, &items))
        .collect();
    groups.sort_by(|a, b| b.samples.cmp(&a.samples).then_with(|| a.key.cmp(&b.key)));
    groups
}

pub fn build_benchmark_snapshot(all_rows: &[RequestTimingRow], filter: &BenchmarkFilter) -> BenchmarkSnapshot {
    let mut models_set: Vec<String> = Vec::new();
    let mut transports_set: Vec<String> = Vec::new();
    let mut accounts_set: Vec<String> = Vec::new();
    let mut sources_set: Vec<String> = Vec::new();
    let mut page_modes_set: Vec<String> = Vec::new();
    for row in all_rows {
        if !models_set.contains(&row.model) { models_set.push(row.model.clone()); }
        if !transports_set.contains(&row.transport) { transports_set.push(row.transport.clone()); }
        if let Some(a) = &row.account {
            if !accounts_set.contains(a) { accounts_set.push(a.clone()); }
        }
        if !sources_set.contains(&row.source) { sources_set.push(row.source.clone()); }
        if let Some(p) = &row.page_mode {
            if !page_modes_set.contains(p) { page_modes_set.push(p.clone()); }
        }
    }

    let filtered: Vec<&RequestTimingRow> = all_rows
        .iter()
        .filter(|row| {
            if let Some(m) = &filter.model {
                if row.model != *m { return false; }
            }
            if let Some(t) = &filter.transport {
                if row.transport != *t { return false; }
            }
            if let Some(a) = &filter.account {
                if row.account.as_deref() != Some(a.as_str()) { return false; }
            }
            if let Some(s) = &filter.source {
                if row.source != *s { return false; }
            }
            if let Some(p) = &filter.page_mode {
                if row.page_mode.as_deref() != Some(p.as_str()) { return false; }
            }
            true
        })
        .collect();

    let ok_rows: Vec<&RequestTimingRow> = filtered.iter().filter(|r| r.ok == 1).copied().collect();
    let ok_totals = valid_numbers(&ok_rows.iter().map(|r| Some(r.total_ms)).collect::<Vec<_>>());
    let ok_ttfts = valid_numbers(&ok_rows.iter().map(|r| r.first_byte_ms).collect::<Vec<_>>());
    let ok_tps: Vec<f64> = ok_rows
        .iter()
        .filter_map(|r| r.tokens_per_sec)
        .filter(|v| v.is_finite() && *v > 0.0)
        .collect();

    let stages: Vec<StageStats> = STAGE_META
        .iter()
        .map(|(key, label)| {
            let source_rows: &[&RequestTimingRow] = if matches!(key, &"stream_ms" | &"first_byte_ms" | &"total_ms") && !ok_rows.is_empty() {
                &ok_rows
            } else {
                &filtered
            };
            let vals = valid_numbers(&source_rows.iter().map(|row| row.stage_value(key)).collect::<Vec<_>>());
            StageStats {
                key,
                label,
                count: vals.len(),
                avg_ms: average(&vals),
                p50_ms: percentile(&vals, 0.5),
                p95_ms: percentile(&vals, 0.95),
                min_ms: if vals.is_empty() {
                    None
                } else {
                    Some(js_round(vals.iter().cloned().fold(f64::INFINITY, f64::min)))
                },
                max_ms: if vals.is_empty() {
                    None
                } else {
                    Some(js_round(vals.iter().cloned().fold(f64::NEG_INFINITY, f64::max)))
                },
            }
        })
        .collect();

    let recent: Vec<BenchmarkRecent> = filtered
        .iter()
        .take(120)
        .map(|row| BenchmarkRecent {
            id: row.id,
            at: row.at.clone(),
            source: row.source.clone(),
            model: row.model.clone(),
            account: row.account.clone(),
            transport: row.transport.clone(),
            page_mode: row.page_mode.clone(),
            ok: row.ok == 1,
            failure_kind: row.failure_kind.clone(),
            http_status: row.http_status,
            queue_ms: row.queue_ms,
            page_prep_ms: row.page_prep_ms,
            submit_ms: row.submit_ms,
            dispatch_ms: row.dispatch_ms,
            upstream_wait_ms: row.upstream_wait_ms,
            stream_ms: row.stream_ms,
            first_byte_ms: row.first_byte_ms,
            total_ms: row.total_ms,
            output_tokens: row.output_tokens,
            tokens_per_sec: row.tokens_per_sec,
        })
        .collect();

    let sorted = |v: &mut Vec<String>| v.sort();

    BenchmarkSnapshot {
        summary: BenchmarkSummary {
            samples: filtered.len(),
            ok_count: ok_rows.len(),
            error_count: filtered.len() - ok_rows.len(),
            success_rate: if filtered.is_empty() {
                None
            } else {
                Some(to_fixed_1(ok_rows.len() as f64 / filtered.len() as f64 * 100.0))
            },
            avg_total_ms: average(&ok_totals),
            p50_total_ms: percentile(&ok_totals, 0.5),
            p95_total_ms: percentile(&ok_totals, 0.95),
            avg_ttft_ms: average(&ok_ttfts),
            avg_tokens_per_sec: if ok_tps.is_empty() {
                None
            } else {
                Some(to_fixed_1(ok_tps.iter().sum::<f64>() / ok_tps.len() as f64))
            },
        },
        stages,
        by_page_mode: group_by(&filtered, |row| {
            row.page_mode.clone().unwrap_or_else(|| {
                if row.transport == "nvidia-api" { "api".to_string() } else { "desconhecido".to_string() }
            })
        }),
        by_transport: group_by(&filtered, |row| row.transport.clone()),
        by_model: group_by(&filtered, |row| row.model.clone()),
        by_account: group_by(&filtered, |row| row.account.clone().unwrap_or_else(|| "—".to_string())),
        recent,
        filters: {
            sorted(&mut models_set);
            sorted(&mut transports_set);
            sorted(&mut accounts_set);
            sorted(&mut sources_set);
            sorted(&mut page_modes_set);
            BenchmarkFilters {
                models: models_set,
                transports: transports_set,
                accounts: accounts_set,
                sources: sources_set,
                page_modes: page_modes_set,
            }
        },
    }
}
