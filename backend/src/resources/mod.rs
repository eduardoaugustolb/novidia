//! Monitor de recursos do host/processos — port de `backend/resources.ts`.

pub mod monitor;
pub mod parsers;

pub use monitor::ResourceMonitor;
pub use parsers::{classify_process, parse_cpu_stat, parse_mem_info, parse_proc_stat, parse_proc_status, parse_smaps_rollup, ClassifiedProcess};

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ComponentId {
    Proxy,
    Playwright,
    #[serde(rename = "chromium-browser")]
    ChromiumBrowser,
    #[serde(rename = "chromium-renderer")]
    ChromiumRenderer,
    #[serde(rename = "chromium-gpu")]
    ChromiumGpu,
    #[serde(rename = "chromium-utility")]
    ChromiumUtility,
    #[serde(rename = "chromium-other")]
    ChromiumOther,
}

impl ComponentId {
    pub fn as_str(&self) -> &'static str {
        match self {
            ComponentId::Proxy => "proxy",
            ComponentId::Playwright => "playwright",
            ComponentId::ChromiumBrowser => "chromium-browser",
            ComponentId::ChromiumRenderer => "chromium-renderer",
            ComponentId::ChromiumGpu => "chromium-gpu",
            ComponentId::ChromiumUtility => "chromium-utility",
            ComponentId::ChromiumOther => "chromium-other",
        }
    }
    pub fn label(&self) -> &'static str {
        match self {
            ComponentId::Proxy => "Proxy HTTP (Rust)",
            ComponentId::Playwright => "Driver Playwright",
            ComponentId::ChromiumBrowser => "Chromium (Principal)",
            ComponentId::ChromiumRenderer => "Chromium (Renderers / Abas)",
            ComponentId::ChromiumGpu => "Chromium (GPU)",
            ComponentId::ChromiumUtility => "Chromium (Rede / Armazenamento)",
            ComponentId::ChromiumOther => "Chromium (Zygote / Outros)",
        }
    }
    pub fn all() -> [ComponentId; 7] {
        [
            ComponentId::Proxy,
            ComponentId::Playwright,
            ComponentId::ChromiumBrowser,
            ComponentId::ChromiumRenderer,
            ComponentId::ChromiumGpu,
            ComponentId::ChromiumUtility,
            ComponentId::ChromiumOther,
        ]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RuntimeTransport {
    Playground,
    #[serde(rename = "nvidia-api")]
    NvidiaApi,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum BrowserState {
    Open,
    Opening,
    Closed,
    Api,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RuntimeAccountSnapshot {
    pub id: String,
    pub transport: RuntimeTransport,
    pub browser: BrowserState,
    pub open_pages: i64,
    pub warm_pages: i64,
    pub in_flight: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RuntimePoolSnapshot {
    pub contexts_open: i64,
    pub contexts_total: i64,
    pub warm_pages: i64,
    pub warm_pool_limit: i64,
    pub in_flight: i64,
    pub queued: i64,
    pub flights: i64,
    pub accounts: Vec<RuntimeAccountSnapshot>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedProcStat {
    pub pid: i64,
    pub comm: String,
    pub state: String,
    pub ppid: i64,
    pub utime: i64,
    pub stime: i64,
    pub threads: i64,
    pub rss_pages: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ParsedMemInfo {
    pub total_bytes: i64,
    pub used_bytes: i64,
    pub available_bytes: i64,
    pub free_bytes: i64,
    pub cached_bytes: i64,
    pub buffers_bytes: i64,
    pub swap_total_bytes: i64,
    pub swap_used_bytes: i64,
    pub used_pct: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct CpuStatRow {
    pub id: String,
    pub user: i64,
    pub nice: i64,
    pub system: i64,
    pub idle: i64,
    pub iowait: i64,
    pub irq: i64,
    pub softirq: i64,
    pub steal: i64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
pub struct MemoryBreakdown {
    pub rss_bytes: i64,
    pub pss_bytes: i64,
    pub private_bytes: i64,
    pub shared_bytes: i64,
    pub swap_bytes: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProcessEntry {
    pub pid: i64,
    pub ppid: i64,
    pub component: ComponentId,
    pub role: String,
    pub comm: String,
    pub state: String,
    pub threads: i64,
    pub cpu_pct: f64,
    pub host_cpu_pct: f64,
    pub user_cpu_pct: f64,
    pub sys_cpu_pct: f64,
    pub rss_bytes: i64,
    pub pss_bytes: i64,
    pub private_bytes: i64,
    pub shared_bytes: i64,
    pub swap_bytes: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ComponentBucket {
    pub id: ComponentId,
    pub label: &'static str,
    pub processes: i64,
    pub threads: i64,
    pub cpu_pct: f64,
    pub host_cpu_pct: f64,
    pub pss_bytes: i64,
    pub rss_bytes: i64,
    pub private_bytes: i64,
    pub shared_bytes: i64,
    pub swap_bytes: i64,
    pub ram_share_pct: f64,
    pub cpu_share_pct: f64,
    pub peak_pss_bytes: i64,
    pub peak_cpu_pct: f64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
pub struct PartsBreakdown {
    pub proxy: i64,
    pub chromium_browser: i64,
    pub chromium_renderer: i64,
    pub chromium_other: i64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
pub struct PartsCpu {
    pub proxy: f64,
    pub chromium_browser: f64,
    pub chromium_renderer: f64,
    pub chromium_other: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HistorySample {
    pub at: i64,
    pub host_cpu_pct: f64,
    pub host_ram_pct: f64,
    pub proxy_cpu_pct: f64,
    pub proxy_host_cpu_pct: f64,
    pub proxy_pss_bytes: i64,
    pub proxy_rss_bytes: i64,
    pub parts_pss: PartsBreakdown,
    pub parts_cpu: PartsCpu,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PerCore {
    pub id: String,
    pub used_pct: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HostSnapshot {
    pub cpu_pct: f64,
    pub user_pct: f64,
    pub system_pct: f64,
    pub iowait_pct: f64,
    pub idle_pct: f64,
    pub cores: i64,
    pub cpu_model: String,
    pub loadavg: [f64; 3],
    pub per_core: Vec<PerCore>,
    pub ram: ParsedMemInfo,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BunMemory {
    pub rss_bytes: i64,
    pub heap_used_bytes: i64,
    pub heap_total_bytes: i64,
    pub external_bytes: i64,
    pub array_buffers_bytes: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Summary {
    pub pss_bytes: i64,
    pub rss_bytes: i64,
    pub private_bytes: i64,
    pub shared_bytes: i64,
    pub swap_bytes: i64,
    pub host_ram_pct: f64,
    pub cpu_pct: f64,
    pub host_cpu_pct: f64,
    pub process_count: i64,
    pub thread_count: i64,
    pub renderer_count: i64,
    pub uptime_s: i64,
    pub event_loop_lag_ms: f64,
    pub bun: BunMemory,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Peaks {
    pub max_pss_bytes: i64,
    pub max_rss_bytes: i64,
    pub max_cpu_pct: f64,
    pub max_host_cpu_pct: f64,
    pub max_host_ram_pct: f64,
    pub max_renderers: i64,
    pub since: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ResourceSnapshot {
    pub at: i64,
    pub platform: String,
    pub host: HostSnapshot,
    pub summary: Summary,
    pub components: Vec<ComponentBucket>,
    pub processes: Vec<ProcessEntry>,
    pub pool: RuntimePoolSnapshot,
    pub peaks: Peaks,
    pub history: Vec<HistorySample>,
}
