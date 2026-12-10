import { expect, test } from "bun:test";
import {
  classifyProcess, createResourceMonitor, parseCpuStat, parseMemInfo,
  parseProcStat, parseProcStatus, parseSmapsRollup, type RuntimePoolSnapshot,
} from "../backend/resources";

test("parseProcStat lê processos com espaços e parênteses no nome", () => {
  const line = "4210 (Web (Content) 1) S 4200 4200 4200 0 -1 4194304 100 0 0 0 250 35 0 0 20 0 14 0 12345 1048576 5120 18446744073709551615 0 0 0 0 0 0 0 0 0 0 0 0 17 0 0 0 0 0 0";
  const parsed = parseProcStat(line);
  expect(parsed).toEqual({
    pid: 4210,
    comm: "Web (Content) 1",
    state: "S",
    ppid: 4200,
    utime: 250,
    stime: 35,
    threads: 14,
    rssPages: 5120,
  });
  expect(parseProcStat("invalido")).toBeNull();
});

test("parseMemInfo, parseCpuStat, parseSmapsRollup e parseProcStatus convertem unidades corretamente", () => {
  const mem = parseMemInfo([
    "MemTotal:       16000000 kB",
    "MemFree:         2000000 kB",
    "MemAvailable:    8000000 kB",
    "Buffers:          100000 kB",
    "Cached:          4000000 kB",
    "SwapTotal:       2000000 kB",
    "SwapFree:        1500000 kB",
  ].join("\n"));
  expect(mem.total_bytes).toBe(16_000_000 * 1024);
  expect(mem.used_bytes).toBe(8_000_000 * 1024);
  expect(mem.swap_used_bytes).toBe(500_000 * 1024);
  expect(mem.used_pct).toBe(50);

  const cpu = parseCpuStat([
    "cpu  1000 10 200 5000 50 5 15 0",
    "cpu0 500 5 100 2500 25 2 8 0",
  ].join("\n"));
  expect(cpu).toHaveLength(2);
  expect(cpu[0]).toMatchObject({ id: "cpu", user: 1000, system: 200, idle: 5000, iowait: 50 });
  expect(cpu[1]).toMatchObject({ id: "cpu0", user: 500 });

  const smaps = parseSmapsRollup([
    "Rss:              102400 kB",
    "Pss:               51200 kB",
    "Private_Clean:      1200 kB",
    "Private_Dirty:     30000 kB",
    "Shared_Clean:      60000 kB",
    "Shared_Dirty:      11200 kB",
    "Swap:                256 kB",
  ].join("\n"));
  expect(smaps).toEqual({
    rss_bytes: 102400 * 1024,
    pss_bytes: 51200 * 1024,
    private_bytes: 31200 * 1024,
    shared_bytes: 71200 * 1024,
    swap_bytes: 256 * 1024,
  });

  const status = parseProcStatus("Threads:\t8\nVmRSS:\t   20480 kB\nRssAnon:\t   15000 kB\nRssFile:\t    4000 kB\nRssShmem:\t    1480 kB\nVmSwap:\t     128 kB\n");
  expect(status).toEqual({
    rss_bytes: 20480 * 1024,
    pss_bytes: 20480 * 1024,
    private_bytes: 15000 * 1024,
    shared_bytes: 5480 * 1024,
    swap_bytes: 128 * 1024,
    threads: 8,
  });
});

test("classifyProcess separa o proxy, o driver Playwright e os subprocessos do Chromium", () => {
  expect(classifyProcess(100, 100, "bun", "bun src/cli.ts serve")).toEqual({
    component: "proxy",
    role: "Proxy HTTP (Bun)",
  });
  expect(classifyProcess(101, 100, "node", "node /app/node_modules/playwright-core/cli.js run-driver")).toEqual({
    component: "playwright",
    role: "Driver Playwright",
  });
  expect(classifyProcess(102, 100, "chrome", "/usr/bin/chromium --headless=new --disable-gpu")).toEqual({
    component: "chromium-browser",
    role: "Chromium · Processo principal",
  });
  expect(classifyProcess(103, 100, "chrome", "/usr/bin/chromium --type=renderer --field-trial-handle=1")).toEqual({
    component: "chromium-renderer",
    role: "Chromium · Renderer (Aba)",
  });
  expect(classifyProcess(104, 100, "chrome", "/usr/bin/chromium --type=gpu-process")).toEqual({
    component: "chromium-gpu",
    role: "Chromium · GPU",
  });
  expect(classifyProcess(105, 100, "chrome", "/usr/bin/chromium --type=utility --utility-sub-type=network.mojom.NetworkService")).toEqual({
    component: "chromium-utility",
    role: "Chromium · Rede (NetworkService)",
  });
  expect(classifyProcess(106, 100, "chrome", "/usr/bin/chromium --type=utility --utility-sub-type=storage.mojom.StorageService")).toEqual({
    component: "chromium-utility",
    role: "Chromium · Armazenamento (StorageService)",
  });
  expect(classifyProcess(107, 100, "chrome", "/usr/bin/chromium --type=zygote")).toEqual({
    component: "chromium-other",
    role: "Chromium · Zygote",
  });
});

test("createResourceMonitor coleta árvore real, mantém histórico limitado e zera picos", async () => {
  const runtime = (): RuntimePoolSnapshot => ({
    contexts_open: 1,
    contexts_total: 2,
    warm_pages: 1,
    warm_pool_limit: 2,
    in_flight: 0,
    queued: 0,
    flights: 0,
    accounts: [
      { id: "default", transport: "playground", browser: "open", open_pages: 1, warm_pages: 1, in_flight: 0 },
      { id: "equipe-b", transport: "playground", browser: "closed", open_pages: 0, warm_pages: 0, in_flight: 0 },
    ],
  });

  const monitor = createResourceMonitor({ runtime, intervalMs: 0, historyLimit: 10 });
  try {
    const first = await monitor.sample();
    expect(first.host.cores).toBeGreaterThanOrEqual(1);
    expect(first.host.ram.total_bytes).toBeGreaterThan(0);
    expect(first.summary.process_count).toBeGreaterThanOrEqual(1);
    expect(first.summary.pss_bytes).toBeGreaterThan(0);
    expect(first.processes.some(proc => proc.pid === process.pid && proc.component === "proxy")).toBe(true);
    expect(first.components.some(comp => comp.id === "proxy")).toBe(true);
    expect(first.pool.contexts_open).toBe(1);
    expect(first.history).toHaveLength(1);

    for (let i = 0; i < 12; i++) await monitor.sample();
    const after = await monitor.snapshot();
    expect(after.history).toHaveLength(10);
    expect(after.peaks.max_pss_bytes).toBeGreaterThanOrEqual(after.summary.pss_bytes);

    const previousSince = after.peaks.since;
    await Bun.sleep(5);
    monitor.resetPeaks();
    const reset = await monitor.snapshot();
    expect(reset.peaks.since).toBeGreaterThanOrEqual(previousSince);
    expect(reset.peaks.max_pss_bytes).toBe(reset.summary.pss_bytes);
  } finally {
    monitor.close();
  }
});
