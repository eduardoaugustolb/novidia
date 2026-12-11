//! Monitor periódico de recursos — port de `createResourceMonitor` em
//! `backend/resources.ts`.

use super::parsers::{classify_process, parse_cpu_stat, parse_mem_info, parse_proc_stat, parse_proc_status, proc_status_threads, round1};
use super::*;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

const CLK_TCK: f64 = 100.0;
const PAGE_SIZE: i64 = 4096;

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

#[derive(Debug, Clone, Default)]
struct CpuUsage {
    used_pct: f64,
    user_pct: f64,
    system_pct: f64,
    iowait_pct: f64,
    idle_pct: f64,
}

fn cpu_usage_from_rows(prev: Option<&CpuStatRow>, curr: &CpuStatRow) -> CpuUsage {
    let Some(prev) = prev else {
        return CpuUsage { used_pct: 0.0, user_pct: 0.0, system_pct: 0.0, iowait_pct: 0.0, idle_pct: 100.0 };
    };
    let prev_total = prev.user + prev.nice + prev.system + prev.idle + prev.iowait + prev.irq + prev.softirq + prev.steal;
    let curr_total = curr.user + curr.nice + curr.system + curr.idle + curr.iowait + curr.irq + curr.softirq + curr.steal;
    let delta_total = (curr_total - prev_total).max(0);
    if delta_total == 0 {
        return CpuUsage { used_pct: 0.0, user_pct: 0.0, system_pct: 0.0, iowait_pct: 0.0, idle_pct: 100.0 };
    }
    let dt = delta_total as f64;
    let delta_idle = ((curr.idle - prev.idle).max(0) + (curr.iowait - prev.iowait).max(0)) as f64;
    let delta_user = ((curr.user - prev.user).max(0) + (curr.nice - prev.nice).max(0)) as f64;
    let delta_sys = ((curr.system - prev.system).max(0) + (curr.irq - prev.irq).max(0) + (curr.softirq - prev.softirq).max(0) + (curr.steal - prev.steal).max(0)) as f64;
    let delta_iowait = (curr.iowait - prev.iowait).max(0) as f64;
    let clamp_pct = |v: f64| v.min(100.0).max(0.0);
    let used_pct = clamp_pct(round1(((dt - delta_idle) / dt) * 100.0));
    CpuUsage {
        used_pct,
        user_pct: clamp_pct(round1((delta_user / dt) * 100.0)),
        system_pct: clamp_pct(round1((delta_sys / dt) * 100.0)),
        iowait_pct: clamp_pct(round1((delta_iowait / dt) * 100.0)),
        idle_pct: round1((100.0 - used_pct).max(0.0)),
    }
}

struct MonitorState {
    prev_cpu: HashMap<String, CpuStatRow>,
    prev_ticks: HashMap<i64, (i64, i64, i64)>,
    component_peaks: HashMap<ComponentId, (i64, f64)>,
    history: Vec<HistorySample>,
    latest: Option<ResourceSnapshot>,
    latest_at: i64,
    peaks: Peaks,
    prev_fallback: Option<(i64, i64)>,
    prev_fallback_at: i64,
}

pub struct ResourceMonitor {
    runtime: Arc<dyn Fn() -> RuntimePoolSnapshot + Send + Sync>,
    history_limit: usize,
    state: Mutex<MonitorState>,
    sample_lock: Mutex<()>,
    started: Instant,
    lag_ms: Arc<std::sync::atomic::AtomicU64>,
    tasks: Mutex<Vec<tokio::task::JoinHandle<()>>>,
}

impl ResourceMonitor {
    pub fn new(
        runtime: Arc<dyn Fn() -> RuntimePoolSnapshot + Send + Sync>,
        interval_ms: i64,
        history_limit: usize,
    ) -> Arc<Self> {
        let monitor = Arc::new(ResourceMonitor {
            runtime,
            history_limit: history_limit.max(10),
            state: Mutex::new(MonitorState {
                prev_cpu: HashMap::new(),
                prev_ticks: HashMap::new(),
                component_peaks: HashMap::new(),
                history: Vec::new(),
                latest: None,
                latest_at: 0,
                peaks: Peaks {
                    max_pss_bytes: 0,
                    max_rss_bytes: 0,
                    max_cpu_pct: 0.0,
                    max_host_cpu_pct: 0.0,
                    max_host_ram_pct: 0.0,
                    max_renderers: 0,
                    since: now_ms(),
                },
                prev_fallback: None,
                prev_fallback_at: 0,
            }),
            sample_lock: Mutex::new(()),
            started: Instant::now(),
            lag_ms: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            tasks: Mutex::new(Vec::new()),
        });
        monitor.start_lag_task();
        if interval_ms > 0 {
            monitor.start_interval_task(interval_ms as u64, monitor.clone());
        }
        monitor
    }

    fn start_lag_task(&self) {
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        let lag = self.lag_ms.clone();
        let handle = tokio::spawn(async move {
            let mut last = Instant::now();
            let mut lag_value = 0.0f64;
            loop {
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                let now = Instant::now();
                let drift = (now.duration_since(last).as_secs_f64() * 1000.0 - 500.0).max(0.0);
                last = now;
                lag_value = if lag_value == 0.0 { drift } else { lag_value * 0.7 + drift * 0.3 };
                let rounded = round1(lag_value);
                lag.store(rounded.to_bits(), std::sync::atomic::Ordering::Relaxed);
            }
        });
        self.tasks.lock().unwrap().push(handle);
    }

    fn start_interval_task(&self, interval_ms: u64, monitor: Arc<Self>) {
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        let handle = tokio::spawn(async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_millis(interval_ms)).await;
                let monitor2 = monitor.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    let _ = monitor2.sample();
                })
                .await;
            }
        });
        self.tasks.lock().unwrap().push(handle);
    }

    fn lag(&self) -> f64 {
        f64::from_bits(self.lag_ms.load(std::sync::atomic::Ordering::Relaxed))
    }

    pub fn sample(&self) -> ResourceSnapshot {
        let _guard = self.sample_lock.lock().unwrap();
        let at = now_ms();
        let next = if cfg!(target_os = "linux") {
            self.collect_linux(at)
        } else {
            self.collect_fallback(at)
        };
        let mut st = self.state.lock().unwrap();
        st.latest = Some(next.clone());
        st.latest_at = at;
        next
    }

    pub fn snapshot(&self) -> ResourceSnapshot {
        let fresh = {
            let st = self.state.lock().unwrap();
            st.latest.is_some() && now_ms() - st.latest_at <= 800
        };
        if !fresh {
            return self.sample();
        }
        let mut snap = self.state.lock().unwrap().latest.clone().expect("latest presente");
        snap.pool = (self.runtime)();
        snap
    }

    pub fn reset_peaks(&self) {
        let now = now_ms();
        let mut st = self.state.lock().unwrap();
        st.component_peaks.clear();
        if let Some(latest) = st.latest.clone() {
            for comp in &latest.components {
                st.component_peaks.insert(comp.id, (comp.pss_bytes, comp.cpu_pct));
            }
            st.peaks = Peaks {
                max_pss_bytes: latest.summary.pss_bytes,
                max_rss_bytes: latest.summary.rss_bytes,
                max_cpu_pct: latest.summary.cpu_pct,
                max_host_cpu_pct: latest.host.cpu_pct,
                max_host_ram_pct: latest.host.ram.used_pct,
                max_renderers: latest.summary.renderer_count,
                since: now,
            };
            let peaks = st.peaks.clone();
            if let Some(latest) = st.latest.as_mut() {
                for comp in &mut latest.components {
                    comp.peak_pss_bytes = comp.pss_bytes;
                    comp.peak_cpu_pct = comp.cpu_pct;
                }
                latest.peaks = peaks;
            }
        } else {
            st.peaks = Peaks {
                max_pss_bytes: 0,
                max_rss_bytes: 0,
                max_cpu_pct: 0.0,
                max_host_cpu_pct: 0.0,
                max_host_ram_pct: 0.0,
                max_renderers: 0,
                since: now,
            };
        }
    }

    pub fn close(&self) {
        for handle in self.tasks.lock().unwrap().drain(..) {
            handle.abort();
        }
    }

    fn cores_and_model(&self) -> (i64, String) {
        let cores = std::thread::available_parallelism().map(|n| n.get() as i64).unwrap_or(1).max(1);
        let mut model = "CPU".to_string();
        if let Ok(raw) = std::fs::read_to_string("/proc/cpuinfo") {
            for line in raw.lines() {
                if let Some(rest) = line.strip_prefix("model name") {
                    if let Some(v) = rest.split(':').nth(1) {
                        let v = v.trim();
                        if !v.is_empty() {
                            model = v.to_string();
                        }
                        break;
                    }
                }
            }
        }
        (cores, model)
    }

    fn loadavg(&self) -> [f64; 3] {
        if let Ok(raw) = std::fs::read_to_string("/proc/loadavg") {
            let parts: Vec<f64> = raw.split_whitespace().take(3).filter_map(|p| p.parse().ok()).collect();
            if parts.len() == 3 {
                return [round1(parts[0]), round1(parts[1]), round1(parts[2])];
            }
        }
        [0.0, 0.0, 0.0]
    }

    fn read_optional(path: &str) -> Option<String> {
        std::fs::read_to_string(path).ok()
    }

    fn collect_linux(&self, at: i64) -> ResourceSnapshot {
        let (cores, cpu_model) = self.cores_and_model();
        let loadavg = self.loadavg();
        let own_pid = std::process::id() as i64;

        let mut by_pid: HashMap<i64, ParsedProcStat> = HashMap::new();
        let mut children: HashMap<i64, Vec<i64>> = HashMap::new();
        if let Ok(entries) = std::fs::read_dir("/proc") {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.is_empty() || !name.bytes().all(|b| b.is_ascii_digit()) {
                    continue;
                }
                let Some(raw) = Self::read_optional(&format!("/proc/{name}/stat")) else { continue };
                let Some(stat) = parse_proc_stat(&raw) else { continue };
                by_pid.insert(stat.pid, stat.clone());
                children.entry(stat.ppid).or_default().push(stat.pid);
            }
        }

        let supervisor_pid: i64 = std::env::var("PLAYGROUND_SUPERVISOR_PID").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(0);
        let mut tree_pids: Vec<i64> = Vec::new();
        let mut seen: std::collections::HashSet<i64> = std::collections::HashSet::new();
        let mut queue: Vec<i64> = vec![own_pid];
        while let Some(pid) = queue.first().copied() {
            queue.remove(0);
            if seen.contains(&pid) {
                continue;
            }
            seen.insert(pid);
            if by_pid.contains_key(&pid) {
                tree_pids.push(pid);
            }
            if let Some(kids) = children.get(&pid) {
                for child in kids.clone() {
                    if !seen.contains(&child) {
                        queue.push(child);
                    }
                }
            }
        }
        if supervisor_pid > 0 && by_pid.contains_key(&supervisor_pid) && !seen.contains(&supervisor_pid) {
            seen.insert(supervisor_pid);
            tree_pids.push(supervisor_pid);
        }

        let mut processes: Vec<ProcessEntry> = Vec::new();
        {
            let mut st = self.state.lock().unwrap();
            for old in st.prev_ticks.keys().filter(|pid| !seen.contains(pid)).copied().collect::<Vec<_>>() {
                st.prev_ticks.remove(&old);
            }
            for pid in &tree_pids {
                let Some(stat) = by_pid.get(pid) else { continue };
                let cmdline = Self::read_optional(&format!("/proc/{pid}/cmdline"))
                    .map(|raw| raw.replace('\0', " ").trim().to_string())
                    .unwrap_or_default();
                let classified = classify_process(*pid, own_pid, &stat.comm, &cmdline, supervisor_pid);
                let smaps = Self::read_optional(&format!("/proc/{pid}/smaps_rollup"))
                    .and_then(|raw| super::parsers::parse_smaps_rollup(&raw));
                let status_raw = Self::read_optional(&format!("/proc/{pid}/status"));
                let status_mem = status_raw.as_ref().map(|raw| (parse_proc_status(raw), proc_status_threads(raw)));
                let fallback_rss = stat.rss_pages * PAGE_SIZE;
                let mut mem = smaps
                    .or_else(|| status_mem.as_ref().map(|(m, _)| *m))
                    .unwrap_or(MemoryBreakdown {
                        rss_bytes: fallback_rss,
                        pss_bytes: fallback_rss,
                        private_bytes: fallback_rss,
                        shared_bytes: 0,
                        swap_bytes: 0,
                    });
                if mem.rss_bytes == 0 && fallback_rss > 0 {
                    mem.rss_bytes = fallback_rss;
                }
                if mem.pss_bytes == 0 && mem.rss_bytes > 0 {
                    mem.pss_bytes = mem.rss_bytes;
                }
                let prev = st.prev_ticks.get(pid).copied();
                st.prev_ticks.insert(*pid, (stat.utime, stat.stime, at));
                let (mut user_cpu_pct, mut sys_cpu_pct) = (0.0, 0.0);
                if let Some((p_utime, p_stime, p_at)) = prev {
                    if at > p_at {
                        let elapsed_s = (at - p_at) as f64 / 1000.0;
                        let d_user = ((stat.utime - p_utime).max(0) as f64) / CLK_TCK;
                        let d_sys = ((stat.stime - p_stime).max(0) as f64) / CLK_TCK;
                        user_cpu_pct = round1((d_user / elapsed_s) * 100.0);
                        sys_cpu_pct = round1((d_sys / elapsed_s) * 100.0);
                    }
                }
                let cpu_pct = round1(user_cpu_pct + sys_cpu_pct);
                let host_cpu_pct = round1((cpu_pct / cores as f64).min(100.0));
                processes.push(ProcessEntry {
                    pid: *pid,
                    ppid: stat.ppid,
                    component: classified.component,
                    role: classified.role,
                    comm: stat.comm.clone(),
                    state: stat.state.clone(),
                    threads: status_mem.as_ref().map(|(_, t)| *t).unwrap_or(stat.threads),
                    cpu_pct,
                    host_cpu_pct,
                    user_cpu_pct,
                    sys_cpu_pct,
                    rss_bytes: mem.rss_bytes,
                    pss_bytes: mem.pss_bytes,
                    private_bytes: mem.private_bytes,
                    shared_bytes: mem.shared_bytes,
                    swap_bytes: mem.swap_bytes,
                });
            }
        }
        processes.sort_by(|a, b| {
            b.pss_bytes.cmp(&a.pss_bytes).then(b.cpu_pct.partial_cmp(&a.cpu_pct).unwrap_or(std::cmp::Ordering::Equal)).then(a.pid.cmp(&b.pid))
        });

        let ram = match Self::read_optional("/proc/meminfo") {
            Some(raw) => parse_mem_info(&raw),
            None => self.meminfo_fallback(),
        };
        let cpu_rows = Self::read_optional("/proc/stat").map(|raw| parse_cpu_stat(&raw)).unwrap_or_default();
        let (host_cpu, per_core) = {
            let mut st = self.state.lock().unwrap();
            let total_row = cpu_rows.iter().find(|r| r.id == "cpu");
            let host_cpu = total_row
                .map(|row| cpu_usage_from_rows(st.prev_cpu.get("cpu"), row))
                .unwrap_or_default();
            let per_core: Vec<PerCore> = cpu_rows
                .iter()
                .filter(|r| r.id != "cpu")
                .map(|row| PerCore { id: row.id.clone(), used_pct: cpu_usage_from_rows(st.prev_cpu.get(&row.id), row).used_pct })
                .collect();
            for row in &cpu_rows {
                st.prev_cpu.insert(row.id.clone(), row.clone());
            }
            (host_cpu, per_core)
        };

        self.build_snapshot(at, cores, cpu_model, loadavg, host_cpu, per_core, ram, processes)
    }

    fn meminfo_fallback(&self) -> ParsedMemInfo {
        #[cfg(unix)]
        unsafe {
            let mut info: libc::sysinfo = std::mem::zeroed();
            if libc::sysinfo(&mut info) == 0 {
                let total = info.totalram as i64 * info.mem_unit as i64;
                let free = info.freeram as i64 * info.mem_unit as i64;
                let used = (total - free).max(0);
                return ParsedMemInfo {
                    total_bytes: total,
                    used_bytes: used,
                    available_bytes: free,
                    free_bytes: free,
                    cached_bytes: 0,
                    buffers_bytes: 0,
                    swap_total_bytes: 0,
                    swap_used_bytes: 0,
                    used_pct: if total > 0 { round1((used as f64 / total as f64) * 100.0) } else { 0.0 },
                };
            }
        }
        ParsedMemInfo {
            total_bytes: 0,
            used_bytes: 0,
            available_bytes: 0,
            free_bytes: 0,
            cached_bytes: 0,
            buffers_bytes: 0,
            swap_total_bytes: 0,
            swap_used_bytes: 0,
            used_pct: 0.0,
        }
    }

    fn collect_fallback(&self, at: i64) -> ResourceSnapshot {
        let (cores, cpu_model) = self.cores_and_model();
        let loadavg = self.loadavg();
        let ram = self.meminfo_fallback();
        let own_pid = std::process::id() as i64;
        // Tempos de CPU do próprio processo via /proc/self/stat quando houver.
        let mut user_cpu_pct = 0.0;
        let mut sys_cpu_pct = 0.0;
        let mut rss = ram.free_bytes;
        if let Some(raw) = Self::read_optional(&format!("/proc/{own_pid}/stat")) {
            if let Some(stat) = parse_proc_stat(&raw) {
                let mut st = self.state.lock().unwrap();
                if let Some((p_utime, p_stime)) = st.prev_fallback {
                    let elapsed_us = ((at - st.prev_fallback_at) * 1000).max(1) as f64;
                    let d_user_us = ((stat.utime - p_utime).max(0) as f64) / CLK_TCK * 1_000_000.0;
                    let d_sys_us = ((stat.stime - p_stime).max(0) as f64) / CLK_TCK * 1_000_000.0;
                    user_cpu_pct = round1((d_user_us / elapsed_us) * 100.0);
                    sys_cpu_pct = round1((d_sys_us / elapsed_us) * 100.0);
                }
                st.prev_fallback = Some((stat.utime, stat.stime));
                st.prev_fallback_at = at;
                rss = stat.rss_pages * PAGE_SIZE;
                drop(st);
            }
        }
        let cpu_pct = round1(user_cpu_pct + sys_cpu_pct);
        let processes = vec![ProcessEntry {
            pid: own_pid,
            ppid: 0,
            component: ComponentId::Proxy,
            role: "Proxy HTTP (Rust)".to_string(),
            comm: "novidia-backend-rust".to_string(),
            state: "R".to_string(),
            threads: 1,
            cpu_pct,
            host_cpu_pct: round1((cpu_pct / cores as f64).min(100.0)),
            user_cpu_pct,
            sys_cpu_pct,
            rss_bytes: rss,
            pss_bytes: rss,
            private_bytes: rss,
            shared_bytes: 0,
            swap_bytes: 0,
        }];
        let host_cpu = CpuUsage {
            used_pct: (cpu_pct / cores as f64).min(100.0),
            user_pct: round1(user_cpu_pct / cores as f64),
            system_pct: round1(sys_cpu_pct / cores as f64),
            iowait_pct: 0.0,
            idle_pct: 100.0,
        };
        let per_core = (0..cores).map(|i| PerCore { id: format!("cpu{i}"), used_pct: 0.0 }).collect();
        self.build_snapshot(at, cores, cpu_model, loadavg, host_cpu, per_core, ram, processes)
    }

    fn self_rss_bytes(&self) -> i64 {
        let own = std::process::id();
        if let Some(raw) = Self::read_optional(&format!("/proc/{own}/status")) {
            return parse_proc_status(&raw).rss_bytes;
        }
        0
    }

    #[allow(clippy::too_many_arguments)]
    fn build_snapshot(
        &self,
        at: i64,
        cores: i64,
        cpu_model: String,
        loadavg: [f64; 3],
        host_cpu: CpuUsage,
        per_core: Vec<PerCore>,
        ram: ParsedMemInfo,
        processes: Vec<ProcessEntry>,
    ) -> ResourceSnapshot {
        let mut pss_bytes = 0i64;
        let mut rss_bytes = 0i64;
        let mut private_bytes = 0i64;
        let mut shared_bytes = 0i64;
        let mut swap_bytes = 0i64;
        let mut cpu_sum = 0.0f64;
        let mut thread_count = 0i64;
        let mut renderer_count = 0i64;

        #[derive(Default)]
        struct Bucket {
            processes: i64,
            threads: i64,
            cpu_pct: f64,
            pss_bytes: i64,
            rss_bytes: i64,
            private_bytes: i64,
            shared_bytes: i64,
            swap_bytes: i64,
        }
        let mut grouped: Vec<(ComponentId, Bucket)> = Vec::new();

        for proc_entry in &processes {
            pss_bytes += proc_entry.pss_bytes;
            rss_bytes += proc_entry.rss_bytes;
            private_bytes += proc_entry.private_bytes;
            shared_bytes += proc_entry.shared_bytes;
            swap_bytes += proc_entry.swap_bytes;
            cpu_sum += proc_entry.cpu_pct;
            thread_count += proc_entry.threads;
            if proc_entry.component == ComponentId::ChromiumRenderer {
                renderer_count += 1;
            }
            let entry = grouped.iter_mut().find(|(id, _)| *id == proc_entry.component);
            let bucket = match entry {
                Some((_, b)) => b,
                None => {
                    grouped.push((proc_entry.component, Bucket::default()));
                    &mut grouped.last_mut().unwrap().1
                }
            };
            bucket.processes += 1;
            bucket.threads += proc_entry.threads;
            bucket.cpu_pct += proc_entry.cpu_pct;
            bucket.pss_bytes += proc_entry.pss_bytes;
            bucket.rss_bytes += proc_entry.rss_bytes;
            bucket.private_bytes += proc_entry.private_bytes;
            bucket.shared_bytes += proc_entry.shared_bytes;
            bucket.swap_bytes += proc_entry.swap_bytes;
        }

        let cpu_pct = round1(cpu_sum);
        let host_cpu_pct = round1((cpu_pct / cores as f64).min(100.0));
        let host_ram_pct = if ram.total_bytes > 0 {
            round1((pss_bytes as f64 / ram.total_bytes as f64) * 100.0)
        } else {
            0.0
        };

        let mut st = self.state.lock().unwrap();
        let mut components: Vec<ComponentBucket> = grouped
            .iter()
            .map(|(id, bucket)| {
                let bucket_cpu = round1(bucket.cpu_pct);
                let prev_peak = st.component_peaks.get(id).copied().unwrap_or((0, 0.0));
                let peak_pss = prev_peak.0.max(bucket.pss_bytes);
                let peak_cpu = prev_peak.1.max(bucket_cpu);
                st.component_peaks.insert(*id, (peak_pss, peak_cpu));
                ComponentBucket {
                    id: *id,
                    label: id.label(),
                    processes: bucket.processes,
                    threads: bucket.threads,
                    cpu_pct: bucket_cpu,
                    host_cpu_pct: round1((bucket_cpu / cores as f64).min(100.0)),
                    pss_bytes: bucket.pss_bytes,
                    rss_bytes: bucket.rss_bytes,
                    private_bytes: bucket.private_bytes,
                    shared_bytes: bucket.shared_bytes,
                    swap_bytes: bucket.swap_bytes,
                    ram_share_pct: if pss_bytes > 0 {
                        round1((bucket.pss_bytes as f64 / pss_bytes as f64) * 100.0)
                    } else {
                        0.0
                    },
                    cpu_share_pct: if cpu_pct > 0.0 {
                        round1((bucket_cpu / cpu_pct) * 100.0)
                    } else {
                        0.0
                    },
                    peak_pss_bytes: peak_pss,
                    peak_cpu_pct: peak_cpu,
                }
            })
            .collect();
        components.sort_by(|a, b| {
            b.pss_bytes.cmp(&a.pss_bytes).then(b.cpu_pct.partial_cmp(&a.cpu_pct).unwrap_or(std::cmp::Ordering::Equal))
        });

        st.peaks.max_pss_bytes = st.peaks.max_pss_bytes.max(pss_bytes);
        st.peaks.max_rss_bytes = st.peaks.max_rss_bytes.max(rss_bytes);
        st.peaks.max_cpu_pct = st.peaks.max_cpu_pct.max(cpu_pct);
        st.peaks.max_host_cpu_pct = st.peaks.max_host_cpu_pct.max(host_cpu.used_pct);
        st.peaks.max_host_ram_pct = st.peaks.max_host_ram_pct.max(ram.used_pct);
        st.peaks.max_renderers = st.peaks.max_renderers.max(renderer_count);

        let pss_of = |id: ComponentId| grouped.iter().find(|(c, _)| *c == id).map(|(_, b)| b.pss_bytes).unwrap_or(0);
        let cpu_of = |id: ComponentId| {
            round1(grouped.iter().find(|(c, _)| *c == id).map(|(_, b)| b.cpu_pct).unwrap_or(0.0))
        };
        st.history.push(HistorySample {
            at,
            host_cpu_pct: host_cpu.used_pct,
            host_ram_pct: ram.used_pct,
            proxy_cpu_pct: cpu_pct,
            proxy_host_cpu_pct: host_cpu_pct,
            proxy_pss_bytes: pss_bytes,
            proxy_rss_bytes: rss_bytes,
            parts_pss: PartsBreakdown {
                proxy: pss_of(ComponentId::Proxy) + pss_of(ComponentId::Playwright),
                chromium_browser: pss_of(ComponentId::ChromiumBrowser),
                chromium_renderer: pss_of(ComponentId::ChromiumRenderer),
                chromium_other: pss_of(ComponentId::ChromiumGpu) + pss_of(ComponentId::ChromiumUtility) + pss_of(ComponentId::ChromiumOther),
            },
            parts_cpu: PartsCpu {
                proxy: round1(cpu_of(ComponentId::Proxy) + cpu_of(ComponentId::Playwright)),
                chromium_browser: cpu_of(ComponentId::ChromiumBrowser),
                chromium_renderer: cpu_of(ComponentId::ChromiumRenderer),
                chromium_other: round1(
                    cpu_of(ComponentId::ChromiumGpu) + cpu_of(ComponentId::ChromiumUtility) + cpu_of(ComponentId::ChromiumOther),
                ),
            },
        });
        if st.history.len() > self.history_limit {
            st.history.remove(0);
        }
        let peaks = st.peaks.clone();
        let history = st.history.clone();
        drop(st);

        ResourceSnapshot {
            at,
            platform: std::env::consts::OS.to_string(),
            host: HostSnapshot {
                cpu_pct: host_cpu.used_pct,
                user_pct: host_cpu.user_pct,
                system_pct: host_cpu.system_pct,
                iowait_pct: host_cpu.iowait_pct,
                idle_pct: host_cpu.idle_pct,
                cores,
                cpu_model,
                loadavg,
                per_core,
                ram,
            },
            summary: Summary {
                pss_bytes,
                rss_bytes,
                private_bytes,
                shared_bytes,
                swap_bytes,
                host_ram_pct,
                cpu_pct,
                host_cpu_pct,
                process_count: processes.len() as i64,
                thread_count,
                renderer_count,
                uptime_s: self.started.elapsed().as_secs() as i64,
                event_loop_lag_ms: self.lag(),
                bun: BunMemory {
                    rss_bytes: self.self_rss_bytes(),
                    heap_used_bytes: 0,
                    heap_total_bytes: 0,
                    external_bytes: 0,
                    array_buffers_bytes: 0,
                },
            },
            components,
            processes,
            pool: (self.runtime)(),
            peaks,
            history,
        }
    }
}

impl Drop for ResourceMonitor {
    fn drop(&mut self) {
        for handle in self.tasks.lock().unwrap().drain(..) {
            handle.abort();
        }
    }
}
