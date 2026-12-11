use novidia_backend_rust::proxy::benchmarks::*;

fn row(id: i64, ok: i64, total: f64, tps: Option<f64>) -> RequestTimingRow {
    RequestTimingRow {
        id,
        at: format!("2026-01-0{id}"),
        day: "2026-01-01".into(),
        source: "playground".into(),
        model: "moonshotai/kimi-k3.1-pro".into(),
        account: Some("default".into()),
        transport: "playground".into(),
        page_mode: if id == 2 { Some("warm".into()) } else { Some("cold".into()) },
        ok,
        failure_kind: if ok == 1 { None } else { Some("stall".into()) },
        http_status: Some(if ok == 1 { 200 } else { 504 }),
        queue_ms: Some(if id == 2 { 10.0 } else { 5.0 }),
        page_prep_ms: if id == 2 { Some(20.0) } else { None },
        submit_ms: if id == 2 { Some(30.0) } else { None },
        dispatch_ms: if id == 2 { Some(40.0) } else { None },
        upstream_wait_ms: if id == 2 { Some(50.0) } else { None },
        stream_ms: if id == 2 { Some(60.0) } else { None },
        first_byte_ms: if id == 2 { Some(70.0) } else { None },
        total_ms: total,
        output_tokens: if ok == 1 { 100 } else { 0 },
        tokens_per_sec: tps,
    }
}

#[test]
fn snapshot_bate_com_o_ts() {
    let rows = vec![row(2, 1, 1000.0, Some(100.0)), row(1, 0, 2000.0, None)];
    let snap = build_benchmark_snapshot(&rows, &BenchmarkFilter::default());
    assert_eq!(snap.summary.samples, 2);
    assert_eq!(snap.summary.ok_count, 1);
    assert_eq!(snap.summary.error_count, 1);
    assert_eq!(snap.summary.success_rate, Some(50.0));
    assert_eq!(snap.summary.avg_total_ms, Some(1000));
    assert_eq!(snap.summary.p50_total_ms, Some(1000));
    assert_eq!(snap.summary.avg_ttft_ms, Some(70));
    assert_eq!(snap.summary.avg_tokens_per_sec, Some(100.0));

    assert_eq!(snap.stages.len(), 8);
    assert_eq!(snap.stages[0].key, "queue_ms");
    assert_eq!(snap.stages[0].label, "Fila do proxy");
    assert_eq!(snap.stages[0].count, 2);
    assert_eq!(snap.stages[0].avg_ms, Some(8));
    assert_eq!(snap.stages[0].p50_ms, Some(5));
    assert_eq!(snap.stages[7].avg_ms, Some(1000));

    assert_eq!(snap.by_page_mode.len(), 2);
    assert_eq!(snap.by_page_mode[0].key, "cold");
    assert_eq!(snap.by_page_mode[0].success_rate, Some(0.0));
    assert_eq!(snap.by_page_mode[0].avg_total_ms, Some(2000));
    assert_eq!(snap.by_page_mode[1].key, "warm");
    assert_eq!(snap.by_model[0].avg_tokens_per_sec, Some(100.0));
    assert_eq!(snap.filters.models, vec!["moonshotai/kimi-k3.1-pro".to_string()]);
    assert_eq!(snap.recent.len(), 2);
    assert_eq!(snap.recent[0].id, 2);
    assert!(snap.recent[0].ok);
    assert!(!snap.recent[1].ok);
}

#[test]
fn filtro_sem_resultado_zera() {
    let rows = vec![row(2, 1, 1000.0, Some(100.0))];
    let snap = build_benchmark_snapshot(&rows, &BenchmarkFilter { model: Some("other".into()), ..Default::default() });
    assert_eq!(snap.summary.samples, 0);
    assert_eq!(snap.summary.success_rate, None);
    assert_eq!(snap.summary.avg_total_ms, None);
    assert!(snap.by_model.is_empty());
}
