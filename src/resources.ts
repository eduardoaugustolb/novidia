import { readdir, readFile } from "node:fs/promises";
import os from "node:os";

export type ComponentId =
  | "proxy"
  | "playwright"
  | "chromium-browser"
  | "chromium-renderer"
  | "chromium-gpu"
  | "chromium-utility"
  | "chromium-other";

export type RuntimeAccountSnapshot = {
  id: string;
  transport: "playground" | "nvidia-api";
  browser: "open" | "opening" | "closed" | "api";
  open_pages: number;
  warm_pages: number;
  in_flight: number;
};

export type RuntimePoolSnapshot = {
  contexts_open: number;
  contexts_total: number;
  warm_pages: number;
  warm_pool_limit: number;
  in_flight: number;
  queued: number;
  flights: number;
  accounts: RuntimeAccountSnapshot[];
};

export type ParsedProcStat = {
  pid: number;
  comm: string;
  state: string;
  ppid: number;
  utime: number;
  stime: number;
  threads: number;
  rssPages: number;
};

export type ParsedMemInfo = {
  total_bytes: number;
  used_bytes: number;
  available_bytes: number;
  free_bytes: number;
  cached_bytes: number;
  buffers_bytes: number;
  swap_total_bytes: number;
  swap_used_bytes: number;
  used_pct: number;
};

export type CpuStatRow = {
  id: string;
  user: number;
  nice: number;
  system: number;
  idle: number;
  iowait: number;
  irq: number;
  softirq: number;
  steal: number;
};

export type MemoryBreakdown = {
  rss_bytes: number;
  pss_bytes: number;
  private_bytes: number;
  shared_bytes: number;
  swap_bytes: number;
};

export type ProcessEntry = MemoryBreakdown & {
  pid: number;
  ppid: number;
  component: ComponentId;
  role: string;
  comm: string;
  state: string;
  threads: number;
  cpu_pct: number;
  host_cpu_pct: number;
  user_cpu_pct: number;
  sys_cpu_pct: number;
};

export type ComponentBucket = MemoryBreakdown & {
  id: ComponentId;
  label: string;
  processes: number;
  threads: number;
  cpu_pct: number;
  host_cpu_pct: number;
  ram_share_pct: number;
  cpu_share_pct: number;
  peak_pss_bytes: number;
  peak_cpu_pct: number;
};

export type HistorySample = {
  at: number;
  host_cpu_pct: number;
  host_ram_pct: number;
  proxy_cpu_pct: number;
  proxy_host_cpu_pct: number;
  proxy_pss_bytes: number;
  proxy_rss_bytes: number;
  parts_pss: {
    proxy: number;
    chromium_browser: number;
    chromium_renderer: number;
    chromium_other: number;
  };
  parts_cpu: {
    proxy: number;
    chromium_browser: number;
    chromium_renderer: number;
    chromium_other: number;
  };
};

export type ResourceSnapshot = {
  at: number;
  platform: string;
  host: {
    cpu_pct: number;
    user_pct: number;
    system_pct: number;
    iowait_pct: number;
    idle_pct: number;
    cores: number;
    cpu_model: string;
    loadavg: [number, number, number];
    per_core: { id: string; used_pct: number }[];
    ram: ParsedMemInfo;
  };
  summary: MemoryBreakdown & {
    host_ram_pct: number;
    cpu_pct: number;
    host_cpu_pct: number;
    process_count: number;
    thread_count: number;
    renderer_count: number;
    uptime_s: number;
    event_loop_lag_ms: number;
    bun: {
      rss_bytes: number;
      heap_used_bytes: number;
      heap_total_bytes: number;
      external_bytes: number;
      array_buffers_bytes: number;
    };
  };
  components: ComponentBucket[];
  processes: ProcessEntry[];
  pool: RuntimePoolSnapshot;
  peaks: {
    max_pss_bytes: number;
    max_rss_bytes: number;
    max_cpu_pct: number;
    max_host_cpu_pct: number;
    max_host_ram_pct: number;
    max_renderers: number;
    since: number;
  };
  history: HistorySample[];
};

const COMPONENT_LABELS: Record<ComponentId, string> = {
  proxy: "Proxy HTTP (Bun)",
  playwright: "Driver Playwright",
  "chromium-browser": "Chromium (Principal)",
  "chromium-renderer": "Chromium (Renderers / Abas)",
  "chromium-gpu": "Chromium (GPU)",
  "chromium-utility": "Chromium (Rede / Armazenamento)",
  "chromium-other": "Chromium (Zygote / Outros)",
};

const CLK_TCK = 100;
const PAGE_SIZE = 4096;

const round1 = (value: number) => Math.round(value * 10) / 10;

export function parseProcStat(raw: string): ParsedProcStat | null {
  const open = raw.indexOf("(");
  const close = raw.lastIndexOf(")");
  if (open <= 0 || close <= open) return null;
  const pid = Number(raw.slice(0, open).trim());
  const comm = raw.slice(open + 1, close);
  const fields = raw.slice(close + 1).trim().split(/\s+/);
  if (!Number.isInteger(pid) || pid <= 0 || fields.length < 22) return null;
  const state = fields[0] || "?";
  const ppid = Number(fields[1]);
  const utime = Number(fields[11]);
  const stime = Number(fields[12]);
  const threads = Number(fields[17]);
  const rssPages = Number(fields[21]);
  if (!Number.isFinite(ppid) || !Number.isFinite(utime) || !Number.isFinite(stime)) return null;
  return {
    pid,
    comm,
    state,
    ppid,
    utime,
    stime,
    threads: Number.isFinite(threads) && threads > 0 ? threads : 1,
    rssPages: Number.isFinite(rssPages) && rssPages >= 0 ? rssPages : 0,
  };
}

export function parseMemInfo(raw: string): ParsedMemInfo {
  const values = new Map<string, number>();
  for (const line of raw.split(/\r?\n/)) {
    const match = line.match(/^([A-Za-z0-9_()]+):\s+(\d+)/);
    if (match) values.set(match[1], Number(match[2]) * 1024);
  }
  const total_bytes = values.get("MemTotal") ?? 0;
  const free_bytes = values.get("MemFree") ?? 0;
  const buffers_bytes = values.get("Buffers") ?? 0;
  const cached_bytes = values.get("Cached") ?? 0;
  const available_bytes = values.get("MemAvailable") ?? Math.min(total_bytes, free_bytes + buffers_bytes + cached_bytes);
  const used_bytes = Math.max(0, total_bytes - available_bytes);
  const swap_total_bytes = values.get("SwapTotal") ?? 0;
  const swap_free_bytes = values.get("SwapFree") ?? 0;
  const swap_used_bytes = Math.max(0, swap_total_bytes - swap_free_bytes);
  const used_pct = total_bytes > 0 ? round1((used_bytes / total_bytes) * 100) : 0;
  return {
    total_bytes,
    used_bytes,
    available_bytes,
    free_bytes,
    cached_bytes,
    buffers_bytes,
    swap_total_bytes,
    swap_used_bytes,
    used_pct,
  };
}

export function parseCpuStat(raw: string): CpuStatRow[] {
  const rows: CpuStatRow[] = [];
  for (const line of raw.split(/\r?\n/)) {
    const match = line.match(/^(cpu\d*)\s+(.+)$/);
    if (!match) continue;
    const nums = match[2].trim().split(/\s+/).map(Number);
    if (nums.length < 4 || nums.some(value => !Number.isFinite(value))) continue;
    rows.push({
      id: match[1],
      user: nums[0] ?? 0,
      nice: nums[1] ?? 0,
      system: nums[2] ?? 0,
      idle: nums[3] ?? 0,
      iowait: nums[4] ?? 0,
      irq: nums[5] ?? 0,
      softirq: nums[6] ?? 0,
      steal: nums[7] ?? 0,
    });
  }
  return rows;
}

export function parseSmapsRollup(raw: string): MemoryBreakdown | null {
  const values = new Map<string, number>();
  for (const line of raw.split(/\r?\n/)) {
    const match = line.match(/^([A-Za-z0-9_]+):\s+(\d+)\s*kB/i);
    if (match) values.set(match[1], Number(match[2]) * 1024);
  }
  if (!values.has("Rss") && !values.has("Pss")) return null;
  const rss_bytes = values.get("Rss") ?? 0;
  const pss_bytes = values.get("Pss") ?? rss_bytes;
  const private_bytes = (values.get("Private_Clean") ?? 0) + (values.get("Private_Dirty") ?? 0);
  const shared_bytes = (values.get("Shared_Clean") ?? 0) + (values.get("Shared_Dirty") ?? 0);
  const swap_bytes = values.get("Swap") ?? 0;
  return { rss_bytes, pss_bytes, private_bytes, shared_bytes, swap_bytes };
}

export function parseProcStatus(raw: string): MemoryBreakdown & { threads: number } {
  const values = new Map<string, number>();
  for (const line of raw.split(/\r?\n/)) {
    const match = line.match(/^([A-Za-z0-9_]+):\s+(\d+)/);
    if (match) values.set(match[1], Number(match[2]));
  }
  const rss_bytes = (values.get("VmRSS") ?? 0) * 1024;
  const private_bytes = (values.get("RssAnon") ?? 0) * 1024;
  const shared_bytes = ((values.get("RssFile") ?? 0) + (values.get("RssShmem") ?? 0)) * 1024;
  const swap_bytes = (values.get("VmSwap") ?? 0) * 1024;
  const threads = values.get("Threads") ?? 1;
  return { rss_bytes, pss_bytes: rss_bytes, private_bytes, shared_bytes, swap_bytes, threads };
}

export function classifyProcess(
  pid: number,
  rootPid: number,
  comm: string,
  cmdline: string,
  supervisorPid = 0,
): { component: ComponentId; role: string } {
  if (supervisorPid && pid === supervisorPid) return { component: "proxy", role: "Supervisor HTTP (Bun)" };
  if (pid === rootPid) return { component: "proxy", role: supervisorPid ? "Core HTTP (Bun)" : "Proxy HTTP (Bun)" };

  const normalizedComm = comm.toLowerCase();
  const normalizedCmd = cmdline.toLowerCase();
  const typeMatch = cmdline.match(/--type=([^\s\0]+)/);
  const subTypeMatch = cmdline.match(/--utility-sub-type=([^\s\0]+)/);
  const isChromium = Boolean(typeMatch)
    || /chrom|headless_shell/.test(normalizedComm)
    || /(?:^|[/\s])(?:google-)?chrom(?:e|ium)|headless_shell/.test(normalizedCmd);

  if (isChromium) {
    const type = typeMatch?.[1];
    if (!type) return { component: "chromium-browser", role: "Chromium · Processo principal" };
    if (type === "renderer") return { component: "chromium-renderer", role: "Chromium · Renderer (Aba)" };
    if (type === "gpu-process") return { component: "chromium-gpu", role: "Chromium · GPU" };
    if (type === "utility") {
      const sub = subTypeMatch?.[1] ?? "";
      if (sub.includes("NetworkService")) return { component: "chromium-utility", role: "Chromium · Rede (NetworkService)" };
      if (sub.includes("StorageService")) return { component: "chromium-utility", role: "Chromium · Armazenamento (StorageService)" };
      if (sub.includes("audio")) return { component: "chromium-utility", role: "Chromium · Áudio" };
      return { component: "chromium-utility", role: "Chromium · Utility" };
    }
    if (type === "zygote") return { component: "chromium-other", role: "Chromium · Zygote" };
    return { component: "chromium-other", role: "Chromium · " + type };
  }

  if (normalizedCmd.includes("playwright") || normalizedComm === "node") {
    return { component: "playwright", role: "Driver Playwright" };
  }

  return { component: "chromium-other", role: comm || "Subprocesso" };
}

async function readOptional(path: string) {
  try {
    return await readFile(path, "utf8");
  } catch {
    return null;
  }
}

function cpuUsageFromRows(prev: CpuStatRow | undefined, curr: CpuStatRow) {
  if (!prev) {
    return { used_pct: 0, user_pct: 0, system_pct: 0, iowait_pct: 0, idle_pct: 100 };
  }
  const prevTotal = prev.user + prev.nice + prev.system + prev.idle + prev.iowait + prev.irq + prev.softirq + prev.steal;
  const currTotal = curr.user + curr.nice + curr.system + curr.idle + curr.iowait + curr.irq + curr.softirq + curr.steal;
  const deltaTotal = Math.max(0, currTotal - prevTotal);
  if (!deltaTotal) {
    return { used_pct: 0, user_pct: 0, system_pct: 0, iowait_pct: 0, idle_pct: 100 };
  }
  const deltaIdle = Math.max(0, curr.idle - prev.idle) + Math.max(0, curr.iowait - prev.iowait);
  const deltaUser = Math.max(0, curr.user - prev.user) + Math.max(0, curr.nice - prev.nice);
  const deltaSys = Math.max(0, curr.system - prev.system) + Math.max(0, curr.irq - prev.irq) + Math.max(0, curr.softirq - prev.softirq) + Math.max(0, curr.steal - prev.steal);
  const deltaIowait = Math.max(0, curr.iowait - prev.iowait);
  const used_pct = Math.min(100, Math.max(0, round1(((deltaTotal - deltaIdle) / deltaTotal) * 100)));
  const user_pct = Math.min(100, Math.max(0, round1((deltaUser / deltaTotal) * 100)));
  const system_pct = Math.min(100, Math.max(0, round1((deltaSys / deltaTotal) * 100)));
  const iowait_pct = Math.min(100, Math.max(0, round1((deltaIowait / deltaTotal) * 100)));
  const idle_pct = Math.max(0, round1(100 - used_pct));
  return { used_pct, user_pct, system_pct, iowait_pct, idle_pct };
}

export function createResourceMonitor(options: {
  runtime: () => RuntimePoolSnapshot;
  intervalMs?: number;
  historyLimit?: number;
}) {
  const intervalMs = options.intervalMs ?? 2_000;
  const historyLimit = Math.max(10, options.historyLimit ?? 90);
  const prevCpu = new Map<string, CpuStatRow>();
  const prevTicks = new Map<number, { utime: number; stime: number; at: number }>();
  const componentPeaks = new Map<ComponentId, { max_pss_bytes: number; max_cpu_pct: number }>();
  const history: HistorySample[] = [];
  let latest: ResourceSnapshot | undefined;
  let latestAt = 0;
  let sampling: Promise<ResourceSnapshot> | undefined;
  let prevFallbackCpu = process.cpuUsage();
  let prevFallbackAt = Date.now();
  let lagMs = 0;
  let lastLagTick = performance.now();

  let peaks = {
    max_pss_bytes: 0,
    max_rss_bytes: 0,
    max_cpu_pct: 0,
    max_host_cpu_pct: 0,
    max_host_ram_pct: 0,
    max_renderers: 0,
    since: Date.now(),
  };

  const lagTimer = setInterval(() => {
    const now = performance.now();
    const drift = Math.max(0, now - lastLagTick - 500);
    lastLagTick = now;
    lagMs = round1(lagMs === 0 ? drift : lagMs * 0.7 + drift * 0.3);
  }, 500);
  (lagTimer as any).unref?.();

  async function collectLinux(at: number): Promise<ResourceSnapshot> {
    const cpusInfo = os.cpus();
    const cores = Math.max(1, cpusInfo.length);
    const cpu_model = cpusInfo[0]?.model?.trim() || "CPU";
    const rawLoad = os.loadavg();
    const loadavg: [number, number, number] = [round1(rawLoad[0] ?? 0), round1(rawLoad[1] ?? 0), round1(rawLoad[2] ?? 0)];

    const [procEntries, memRaw, cpuRaw] = await Promise.all([
      readdir("/proc").catch(() => [] as string[]),
      readOptional("/proc/meminfo"),
      readOptional("/proc/stat"),
    ]);

    const pids = procEntries.filter(name => /^\d+$/.test(name)).map(Number);
    const statsList = await Promise.all(pids.map(async pid => {
      const raw = await readOptional(`/proc/${pid}/stat`);
      return raw ? parseProcStat(raw) : null;
    }));

    const byPid = new Map<number, ParsedProcStat>();
    const children = new Map<number, number[]>();
    for (const entry of statsList) {
      if (!entry) continue;
      byPid.set(entry.pid, entry);
      const list = children.get(entry.ppid);
      if (list) list.push(entry.pid);
      else children.set(entry.ppid, [entry.pid]);
    }

    const supervisorPid = Number(process.env.PLAYGROUND_SUPERVISOR_PID || 0);
    const treePids: number[] = [];
    const seen = new Set<number>();
    const queue = [process.pid];
    while (queue.length) {
      const pid = queue.shift()!;
      if (seen.has(pid)) continue;
      seen.add(pid);
      if (byPid.has(pid)) treePids.push(pid);
      for (const child of children.get(pid) ?? []) {
        if (!seen.has(child)) queue.push(child);
      }
    }
    if (Number.isInteger(supervisorPid) && supervisorPid > 0 && byPid.has(supervisorPid) && !seen.has(supervisorPid)) {
      seen.add(supervisorPid);
      treePids.push(supervisorPid);
    }

    for (const oldPid of [...prevTicks.keys()]) {
      if (!seen.has(oldPid)) prevTicks.delete(oldPid);
    }

    const processes: ProcessEntry[] = [];
    await Promise.all(treePids.map(async pid => {
      const stat = byPid.get(pid);
      if (!stat) return;
      const [cmdRaw, smapsRaw, statusRaw] = await Promise.all([
        readOptional(`/proc/${pid}/cmdline`),
        readOptional(`/proc/${pid}/smaps_rollup`),
        readOptional(`/proc/${pid}/status`),
      ]);
      const cmdline = (cmdRaw ?? "").replace(/\0+/g, " ").trim();
      const { component, role } = classifyProcess(pid, process.pid, stat.comm, cmdline, supervisorPid);

      const smaps = smapsRaw ? parseSmapsRollup(smapsRaw) : null;
      const statusMem = statusRaw ? parseProcStatus(statusRaw) : null;
      const fallbackRss = stat.rssPages * PAGE_SIZE;
      const mem: MemoryBreakdown = smaps ?? statusMem ?? {
        rss_bytes: fallbackRss,
        pss_bytes: fallbackRss,
        private_bytes: fallbackRss,
        shared_bytes: 0,
        swap_bytes: 0,
      };
      if (mem.rss_bytes === 0 && fallbackRss > 0) mem.rss_bytes = fallbackRss;
      if (mem.pss_bytes === 0 && mem.rss_bytes > 0) mem.pss_bytes = mem.rss_bytes;

      const prev = prevTicks.get(pid);
      prevTicks.set(pid, { utime: stat.utime, stime: stat.stime, at });
      let user_cpu_pct = 0;
      let sys_cpu_pct = 0;
      if (prev && at > prev.at) {
        const elapsedS = (at - prev.at) / 1000;
        const dUser = Math.max(0, stat.utime - prev.utime) / CLK_TCK;
        const dSys = Math.max(0, stat.stime - prev.stime) / CLK_TCK;
        user_cpu_pct = round1((dUser / elapsedS) * 100);
        sys_cpu_pct = round1((dSys / elapsedS) * 100);
      }
      const cpu_pct = round1(user_cpu_pct + sys_cpu_pct);
      const host_cpu_pct = round1(Math.min(100, cpu_pct / cores));

      processes.push({
        pid,
        ppid: stat.ppid,
        component,
        role,
        comm: stat.comm,
        state: stat.state,
        threads: statusMem?.threads ?? stat.threads,
        cpu_pct,
        host_cpu_pct,
        user_cpu_pct,
        sys_cpu_pct,
        ...mem,
      });
    }));

    processes.sort((a, b) => b.pss_bytes - a.pss_bytes || b.cpu_pct - a.cpu_pct || a.pid - b.pid);

    const ram: ParsedMemInfo = memRaw
      ? parseMemInfo(memRaw)
      : (() => {
          const total = os.totalmem();
          const free = os.freemem();
          const used = Math.max(0, total - free);
          return {
            total_bytes: total,
            used_bytes: used,
            available_bytes: free,
            free_bytes: free,
            cached_bytes: 0,
            buffers_bytes: 0,
            swap_total_bytes: 0,
            swap_used_bytes: 0,
            used_pct: total > 0 ? round1((used / total) * 100) : 0,
          };
        })();

    const cpuRows = cpuRaw ? parseCpuStat(cpuRaw) : [];
    const totalRow = cpuRows.find(row => row.id === "cpu");
    const hostCpu = totalRow ? cpuUsageFromRows(prevCpu.get("cpu"), totalRow) : {
      used_pct: 0, user_pct: 0, system_pct: 0, iowait_pct: 0, idle_pct: 100,
    };
    const per_core = cpuRows
      .filter(row => row.id !== "cpu")
      .map(row => ({ id: row.id, used_pct: cpuUsageFromRows(prevCpu.get(row.id), row).used_pct }));
    for (const row of cpuRows) prevCpu.set(row.id, row);

    return buildSnapshot({ at, cores, cpu_model, loadavg, hostCpu, per_core, ram, processes });
  }

  function collectFallback(at: number): ResourceSnapshot {
    const cpusInfo = os.cpus();
    const cores = Math.max(1, cpusInfo.length);
    const cpu_model = cpusInfo[0]?.model?.trim() || "CPU";
    const rawLoad = os.loadavg();
    const loadavg: [number, number, number] = [round1(rawLoad[0] ?? 0), round1(rawLoad[1] ?? 0), round1(rawLoad[2] ?? 0)];
    const total = os.totalmem();
    const free = os.freemem();
    const used = Math.max(0, total - free);
    const ram: ParsedMemInfo = {
      total_bytes: total,
      used_bytes: used,
      available_bytes: free,
      free_bytes: free,
      cached_bytes: 0,
      buffers_bytes: 0,
      swap_total_bytes: 0,
      swap_used_bytes: 0,
      used_pct: total > 0 ? round1((used / total) * 100) : 0,
    };

    const currCpu = process.cpuUsage(prevFallbackCpu);
    prevFallbackCpu = process.cpuUsage();
    const elapsedUs = Math.max(1, (at - prevFallbackAt) * 1000);
    prevFallbackAt = at;
    const user_cpu_pct = round1((currCpu.user / elapsedUs) * 100);
    const sys_cpu_pct = round1((currCpu.system / elapsedUs) * 100);
    const cpu_pct = round1(user_cpu_pct + sys_cpu_pct);
    const mem = process.memoryUsage();
    const processes: ProcessEntry[] = [{
      pid: process.pid,
      ppid: process.ppid,
      component: "proxy",
      role: "Proxy HTTP (Bun)",
      comm: "bun",
      state: "R",
      threads: 1,
      cpu_pct,
      host_cpu_pct: round1(Math.min(100, cpu_pct / cores)),
      user_cpu_pct,
      sys_cpu_pct,
      rss_bytes: mem.rss,
      pss_bytes: mem.rss,
      private_bytes: mem.rss,
      shared_bytes: 0,
      swap_bytes: 0,
    }];

    return buildSnapshot({
      at,
      cores,
      cpu_model,
      loadavg,
      hostCpu: { used_pct: Math.min(100, round1(cpu_pct / cores)), user_pct: round1(user_cpu_pct / cores), system_pct: round1(sys_cpu_pct / cores), iowait_pct: 0, idle_pct: 100 },
      per_core: cpusInfo.map((_, index) => ({ id: "cpu" + index, used_pct: 0 })),
      ram,
      processes,
    });
  }

  function buildSnapshot(input: {
    at: number;
    cores: number;
    cpu_model: string;
    loadavg: [number, number, number];
    hostCpu: { used_pct: number; user_pct: number; system_pct: number; iowait_pct: number; idle_pct: number };
    per_core: { id: string; used_pct: number }[];
    ram: ParsedMemInfo;
    processes: ProcessEntry[];
  }): ResourceSnapshot {
    const { at, cores, cpu_model, loadavg, hostCpu, per_core, ram, processes } = input;
    const mem = process.memoryUsage();
    let pss_bytes = 0;
    let rss_bytes = 0;
    let private_bytes = 0;
    let shared_bytes = 0;
    let swap_bytes = 0;
    let cpu_pct = 0;
    let thread_count = 0;
    let renderer_count = 0;

    const grouped = new Map<ComponentId, {
      processes: number; threads: number; cpu_pct: number; pss_bytes: number;
      rss_bytes: number; private_bytes: number; shared_bytes: number; swap_bytes: number;
    }>();

    for (const proc of processes) {
      pss_bytes += proc.pss_bytes;
      rss_bytes += proc.rss_bytes;
      private_bytes += proc.private_bytes;
      shared_bytes += proc.shared_bytes;
      swap_bytes += proc.swap_bytes;
      cpu_pct += proc.cpu_pct;
      thread_count += proc.threads;
      if (proc.component === "chromium-renderer") renderer_count++;

      const bucket = grouped.get(proc.component) ?? {
        processes: 0, threads: 0, cpu_pct: 0, pss_bytes: 0,
        rss_bytes: 0, private_bytes: 0, shared_bytes: 0, swap_bytes: 0,
      };
      bucket.processes++;
      bucket.threads += proc.threads;
      bucket.cpu_pct += proc.cpu_pct;
      bucket.pss_bytes += proc.pss_bytes;
      bucket.rss_bytes += proc.rss_bytes;
      bucket.private_bytes += proc.private_bytes;
      bucket.shared_bytes += proc.shared_bytes;
      bucket.swap_bytes += proc.swap_bytes;
      grouped.set(proc.component, bucket);
    }

    cpu_pct = round1(cpu_pct);
    const host_cpu_pct = round1(Math.min(100, cpu_pct / cores));
    const host_ram_pct = ram.total_bytes > 0 ? round1((pss_bytes / ram.total_bytes) * 100) : 0;

    const components: ComponentBucket[] = [...grouped.entries()].map(([id, bucket]) => {
      const bucketCpu = round1(bucket.cpu_pct);
      const prevPeak = componentPeaks.get(id) ?? { max_pss_bytes: 0, max_cpu_pct: 0 };
      const peak_pss_bytes = Math.max(prevPeak.max_pss_bytes, bucket.pss_bytes);
      const peak_cpu_pct = Math.max(prevPeak.max_cpu_pct, bucketCpu);
      componentPeaks.set(id, { max_pss_bytes: peak_pss_bytes, max_cpu_pct: peak_cpu_pct });
      return {
        id,
        label: COMPONENT_LABELS[id],
        processes: bucket.processes,
        threads: bucket.threads,
        cpu_pct: bucketCpu,
        host_cpu_pct: round1(Math.min(100, bucketCpu / cores)),
        pss_bytes: bucket.pss_bytes,
        rss_bytes: bucket.rss_bytes,
        private_bytes: bucket.private_bytes,
        shared_bytes: bucket.shared_bytes,
        swap_bytes: bucket.swap_bytes,
        ram_share_pct: pss_bytes > 0 ? round1((bucket.pss_bytes / pss_bytes) * 100) : 0,
        cpu_share_pct: cpu_pct > 0 ? round1((bucketCpu / cpu_pct) * 100) : 0,
        peak_pss_bytes,
        peak_cpu_pct,
      };
    }).sort((a, b) => b.pss_bytes - a.pss_bytes || b.cpu_pct - a.cpu_pct);

    peaks = {
      max_pss_bytes: Math.max(peaks.max_pss_bytes, pss_bytes),
      max_rss_bytes: Math.max(peaks.max_rss_bytes, rss_bytes),
      max_cpu_pct: Math.max(peaks.max_cpu_pct, cpu_pct),
      max_host_cpu_pct: Math.max(peaks.max_host_cpu_pct, hostCpu.used_pct),
      max_host_ram_pct: Math.max(peaks.max_host_ram_pct, ram.used_pct),
      max_renderers: Math.max(peaks.max_renderers, renderer_count),
      since: peaks.since,
    };

    const pssOf = (id: ComponentId) => grouped.get(id)?.pss_bytes ?? 0;
    const cpuOf = (id: ComponentId) => round1(grouped.get(id)?.cpu_pct ?? 0);

    history.push({
      at,
      host_cpu_pct: hostCpu.used_pct,
      host_ram_pct: ram.used_pct,
      proxy_cpu_pct: cpu_pct,
      proxy_host_cpu_pct: host_cpu_pct,
      proxy_pss_bytes: pss_bytes,
      proxy_rss_bytes: rss_bytes,
      parts_pss: {
        proxy: pssOf("proxy") + pssOf("playwright"),
        chromium_browser: pssOf("chromium-browser"),
        chromium_renderer: pssOf("chromium-renderer"),
        chromium_other: pssOf("chromium-gpu") + pssOf("chromium-utility") + pssOf("chromium-other"),
      },
      parts_cpu: {
        proxy: round1(cpuOf("proxy") + cpuOf("playwright")),
        chromium_browser: cpuOf("chromium-browser"),
        chromium_renderer: cpuOf("chromium-renderer"),
        chromium_other: round1(cpuOf("chromium-gpu") + cpuOf("chromium-utility") + cpuOf("chromium-other")),
      },
    });
    if (history.length > historyLimit) history.shift();

    return {
      at,
      platform: process.platform,
      host: {
        cpu_pct: hostCpu.used_pct,
        user_pct: hostCpu.user_pct,
        system_pct: hostCpu.system_pct,
        iowait_pct: hostCpu.iowait_pct,
        idle_pct: hostCpu.idle_pct,
        cores,
        cpu_model,
        loadavg,
        per_core,
        ram,
      },
      summary: {
        pss_bytes,
        rss_bytes,
        private_bytes,
        shared_bytes,
        swap_bytes,
        host_ram_pct,
        cpu_pct,
        host_cpu_pct,
        process_count: processes.length,
        thread_count,
        renderer_count,
        uptime_s: Math.round(process.uptime()),
        event_loop_lag_ms: lagMs,
        bun: {
          rss_bytes: mem.rss,
          heap_used_bytes: mem.heapUsed,
          heap_total_bytes: mem.heapTotal,
          external_bytes: mem.external,
          array_buffers_bytes: mem.arrayBuffers,
        },
      },
      components,
      processes,
      pool: options.runtime(),
      peaks: { ...peaks },
      history: [...history],
    };
  }

  async function sample(): Promise<ResourceSnapshot> {
    if (sampling) return sampling;
    sampling = (async () => {
      const at = Date.now();
      const next = process.platform === "linux" ? await collectLinux(at) : collectFallback(at);
      latest = next;
      latestAt = at;
      return next;
    })().finally(() => {
      sampling = undefined;
    });
    return sampling;
  }

  const timer = intervalMs > 0
    ? setInterval(() => { void sample().catch(() => {}); }, intervalMs)
    : undefined;
  (timer as any)?.unref?.();

  return {
    async snapshot(): Promise<ResourceSnapshot> {
      if (!latest || Date.now() - latestAt > 800) return await sample();
      return {
        ...latest,
        pool: options.runtime(),
      };
    },
    sample,
    resetPeaks() {
      const now = Date.now();
      componentPeaks.clear();
      if (latest) {
        for (const comp of latest.components) {
          componentPeaks.set(comp.id, { max_pss_bytes: comp.pss_bytes, max_cpu_pct: comp.cpu_pct });
        }
        peaks = {
          max_pss_bytes: latest.summary.pss_bytes,
          max_rss_bytes: latest.summary.rss_bytes,
          max_cpu_pct: latest.summary.cpu_pct,
          max_host_cpu_pct: latest.host.cpu_pct,
          max_host_ram_pct: latest.host.ram.used_pct,
          max_renderers: latest.summary.renderer_count,
          since: now,
        };
        latest = {
          ...latest,
          components: latest.components.map(comp => ({
            ...comp,
            peak_pss_bytes: comp.pss_bytes,
            peak_cpu_pct: comp.cpu_pct,
          })),
          peaks: { ...peaks },
        };
      } else {
        peaks = {
          max_pss_bytes: 0,
          max_rss_bytes: 0,
          max_cpu_pct: 0,
          max_host_cpu_pct: 0,
          max_host_ram_pct: 0,
          max_renderers: 0,
          since: now,
        };
      }
    },
    close() {
      if (timer) clearInterval(timer);
      clearInterval(lagTimer);
    },
  };
}
