use novidia_backend_rust::resources::*;
use std::sync::Arc;

#[test]
fn parse_proc_stat_le_nomes_com_parenteses() {
    let line = "4210 (Web (Content) 1) S 4200 4200 4200 0 -1 4194304 100 0 0 0 250 35 0 0 20 0 14 0 12345 1048576 5120 18446744073709551615 0 0 0 0 0 0 0 0 0 0 0 0 17 0 0 0 0 0 0";
    let parsed = parse_proc_stat(line).unwrap();
    assert_eq!(parsed.pid, 4210);
    assert_eq!(parsed.comm, "Web (Content) 1");
    assert_eq!(parsed.state, "S");
    assert_eq!(parsed.ppid, 4200);
    assert_eq!(parsed.utime, 250);
    assert_eq!(parsed.stime, 35);
    assert_eq!(parsed.threads, 14);
    assert_eq!(parsed.rss_pages, 5120);
    assert!(parse_proc_stat("invalido").is_none());
}

#[test]
fn parsers_convertem_unidades() {
    let mem = parse_mem_info(
        "MemTotal:       16000000 kB\nMemFree:         2000000 kB\nMemAvailable:    8000000 kB\nBuffers:          100000 kB\nCached:          4000000 kB\nSwapTotal:       2000000 kB\nSwapFree:        1500000 kB",
    );
    assert_eq!(mem.total_bytes, 16_000_000 * 1024);
    assert_eq!(mem.used_bytes, 8_000_000 * 1024);
    assert_eq!(mem.swap_used_bytes, 500_000 * 1024);
    assert_eq!(mem.used_pct, 50.0);

    let cpu = parse_cpu_stat("cpu  1000 10 200 5000 50 5 15 0\ncpu0 500 5 100 2500 25 2 8 0");
    assert_eq!(cpu.len(), 2);
    assert_eq!(cpu[0].id, "cpu");
    assert_eq!(cpu[0].user, 1000);
    assert_eq!(cpu[0].system, 200);
    assert_eq!(cpu[0].idle, 5000);
    assert_eq!(cpu[0].iowait, 50);
    assert_eq!(cpu[1].id, "cpu0");
    assert_eq!(cpu[1].user, 500);

    let smaps = parse_smaps_rollup(
        "Rss:              102400 kB\nPss:               51200 kB\nPrivate_Clean:      1200 kB\nPrivate_Dirty:     30000 kB\nShared_Clean:      60000 kB\nShared_Dirty:      11200 kB\nSwap:                256 kB",
    )
    .unwrap();
    assert_eq!(smaps.rss_bytes, 102400 * 1024);
    assert_eq!(smaps.pss_bytes, 51200 * 1024);
    assert_eq!(smaps.private_bytes, 31200 * 1024);
    assert_eq!(smaps.shared_bytes, 71200 * 1024);
    assert_eq!(smaps.swap_bytes, 256 * 1024);

    let status = parse_proc_status("Threads:\t8\nVmRSS:\t   20480 kB\nRssAnon:\t   15000 kB\nRssFile:\t    4000 kB\nRssShmem:\t    1480 kB\nVmSwap:\t     128 kB\n");
    assert_eq!(status.rss_bytes, 20480 * 1024);
    assert_eq!(status.pss_bytes, 20480 * 1024);
    assert_eq!(status.private_bytes, 15000 * 1024);
    assert_eq!(status.shared_bytes, 5480 * 1024);
    assert_eq!(status.swap_bytes, 128 * 1024);
}

#[test]
fn classify_separa_componentes() {
    let c = |pid, root, comm, cmd| classify_process(pid, root, comm, cmd, 0);
    assert_eq!(c(100, 100, "bun", "bun src/cli.ts serve"), ClassifiedProcess { component: ComponentId::Proxy, role: "Proxy HTTP (Rust)".into() });
    assert_eq!(
        c(101, 100, "node", "node /app/node_modules/playwright-core/cli.js run-driver"),
        ClassifiedProcess { component: ComponentId::Playwright, role: "Driver Playwright".into() }
    );
    assert_eq!(
        c(102, 100, "chrome", "/usr/bin/chromium --headless=new --disable-gpu"),
        ClassifiedProcess { component: ComponentId::ChromiumBrowser, role: "Chromium · Processo principal".into() }
    );
    assert_eq!(
        c(103, 100, "chrome", "/usr/bin/chromium --type=renderer --field-trial-handle=1"),
        ClassifiedProcess { component: ComponentId::ChromiumRenderer, role: "Chromium · Renderer (Aba)".into() }
    );
    assert_eq!(
        c(104, 100, "chrome", "/usr/bin/chromium --type=gpu-process"),
        ClassifiedProcess { component: ComponentId::ChromiumGpu, role: "Chromium · GPU".into() }
    );
    assert_eq!(
        c(105, 100, "chrome", "/usr/bin/chromium --type=utility --utility-sub-type=network.mojom.NetworkService"),
        ClassifiedProcess { component: ComponentId::ChromiumUtility, role: "Chromium · Rede (NetworkService)".into() }
    );
    assert_eq!(
        c(106, 100, "chrome", "/usr/bin/chromium --type=utility --utility-sub-type=storage.mojom.StorageService"),
        ClassifiedProcess { component: ComponentId::ChromiumUtility, role: "Chromium · Armazenamento (StorageService)".into() }
    );
    assert_eq!(
        c(107, 100, "chrome", "/usr/bin/chromium --type=zygote"),
        ClassifiedProcess { component: ComponentId::ChromiumOther, role: "Chromium · Zygote".into() }
    );
    // supervisor tem papel próprio
    let sup = classify_process(999, 100, "bun", "bun supervisor", 999);
    assert_eq!(sup.role, "Supervisor HTTP (Rust)");
}

#[test]
fn monitor_coleta_arvore_real_e_limita_historico() {
    let runtime = Arc::new(|| RuntimePoolSnapshot {
        contexts_open: 1,
        contexts_total: 2,
        warm_pages: 1,
        warm_pool_limit: 2,
        in_flight: 0,
        queued: 0,
        flights: 0,
        accounts: vec![
            RuntimeAccountSnapshot {
                id: "default".into(),
                transport: RuntimeTransport::Playground,
                browser: BrowserState::Open,
                open_pages: 1,
                warm_pages: 1,
                in_flight: 0,
            },
            RuntimeAccountSnapshot {
                id: "equipe-b".into(),
                transport: RuntimeTransport::Playground,
                browser: BrowserState::Closed,
                open_pages: 0,
                warm_pages: 0,
                in_flight: 0,
            },
        ],
    });
    let monitor = ResourceMonitor::new(runtime, 0, 10);
    let first = monitor.sample();
    assert!(first.host.cores >= 1);
    assert!(first.host.ram.total_bytes > 0);
    assert!(first.summary.process_count >= 1);
    assert!(first.summary.pss_bytes > 0);
    let own = std::process::id() as i64;
    assert!(first.processes.iter().any(|p| p.pid == own && p.component == ComponentId::Proxy));
    assert!(first.components.iter().any(|c| c.id == ComponentId::Proxy));
    assert_eq!(first.pool.contexts_open, 1);
    assert_eq!(first.history.len(), 1);

    for _ in 0..12 {
        monitor.sample();
    }
    let after = monitor.snapshot();
    assert_eq!(after.history.len(), 10);
    assert!(after.peaks.max_pss_bytes >= after.summary.pss_bytes);

    let previous_since = after.peaks.since;
    std::thread::sleep(std::time::Duration::from_millis(5));
    monitor.reset_peaks();
    let reset = monitor.snapshot();
    assert!(reset.peaks.since >= previous_since);
    assert_eq!(reset.peaks.max_pss_bytes, reset.summary.pss_bytes);
    monitor.close();
}
