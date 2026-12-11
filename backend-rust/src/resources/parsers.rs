//! Parsers de `/proc` e classificação de processos — port das funções puras
//! de `backend/resources.ts`.

use super::{ComponentId, CpuStatRow, MemoryBreakdown, ParsedMemInfo, ParsedProcStat};
use std::collections::HashMap;

pub fn round1(value: f64) -> f64 {
    // Math.round(value * 10) / 10 (metade para +infinito, como no JS)
    ((value * 10.0) + 0.5).floor() / 10.0
}

fn parse_kv_kb(raw: &str, case_insensitive_unit: bool) -> HashMap<String, i64> {
    let mut values = HashMap::new();
    for line in raw.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let Some(colon) = line.find(':') else { continue };
        let key = &line[..colon];
        if key.is_empty() || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'(' || b == b')') {
            continue;
        }
        let rest = line[colon + 1..].trim_start();
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if digits.is_empty() {
            continue;
        }
        if case_insensitive_unit {
            let after = rest[digits.len()..].trim_start();
            if !after.to_ascii_lowercase().starts_with("kb") {
                continue;
            }
        }
        if let Ok(n) = digits.parse::<i64>() {
            values.insert(key.to_string(), n);
        }
    }
    values
}

pub fn parse_proc_stat(raw: &str) -> Option<ParsedProcStat> {
    let open = raw.find('(')?;
    let close = raw.rfind(')')?;
    if open == 0 || close <= open {
        return None;
    }
    let pid: i64 = raw[..open].trim().parse().ok()?;
    if pid <= 0 {
        return None;
    }
    let comm = raw[open + 1..close].to_string();
    let fields: Vec<&str> = raw[close + 1..].trim().split_whitespace().collect();
    if fields.len() < 22 {
        return None;
    }
    let num = |i: usize| fields[i].parse::<f64>().ok();
    let (ppid, utime, stime) = (num(1)?, num(11)?, num(12)?);
    let threads = num(17).unwrap_or(0.0);
    let rss_pages = num(21).unwrap_or(0.0);
    Some(ParsedProcStat {
        pid,
        comm,
        state: if fields[0].is_empty() { "?".to_string() } else { fields[0].to_string() },
        ppid: ppid as i64,
        utime: utime as i64,
        stime: stime as i64,
        threads: if threads.is_finite() && threads > 0.0 { threads as i64 } else { 1 },
        rss_pages: if rss_pages.is_finite() && rss_pages >= 0.0 { rss_pages as i64 } else { 0 },
    })
}

pub fn parse_mem_info(raw: &str) -> ParsedMemInfo {
    let values = parse_kv_kb(raw, false);
    let get = |k: &str| values.get(k).copied().map(|v| v * 1024).unwrap_or(0);
    let total_bytes = get("MemTotal");
    let free_bytes = get("MemFree");
    let buffers_bytes = get("Buffers");
    let cached_bytes = get("Cached");
    let available_bytes = values
        .get("MemAvailable")
        .map(|v| v * 1024)
        .unwrap_or_else(|| total_bytes.min(free_bytes + buffers_bytes + cached_bytes));
    let used_bytes = (total_bytes - available_bytes).max(0);
    let swap_total_bytes = get("SwapTotal");
    let swap_free_bytes = get("SwapFree");
    let swap_used_bytes = (swap_total_bytes - swap_free_bytes).max(0);
    let used_pct = if total_bytes > 0 {
        round1((used_bytes as f64 / total_bytes as f64) * 100.0)
    } else {
        0.0
    };
    ParsedMemInfo {
        total_bytes,
        used_bytes,
        available_bytes,
        free_bytes,
        cached_bytes,
        buffers_bytes,
        swap_total_bytes,
        swap_used_bytes,
        used_pct,
    }
}

pub fn parse_cpu_stat(raw: &str) -> Vec<CpuStatRow> {
    let mut rows = Vec::new();
    for line in raw.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let Some(rest) = line.strip_prefix("cpu") else { continue };
        // /^cpu\d*\s+(.+)$/
        let mut idx = 0;
        let bytes = rest.as_bytes();
        while idx < bytes.len() && bytes[idx].is_ascii_digit() {
            idx += 1;
        }
        let id = &line[..3 + idx];
        let after = &rest[idx..];
        if !after.starts_with(|c: char| c.is_whitespace()) {
            continue;
        }
        let nums: Vec<f64> = after.trim().split_whitespace().filter_map(|t| t.parse::<f64>().ok()).collect();
        let token_count = after.trim().split_whitespace().count();
        if token_count < 4 || nums.len() < 4 {
            continue;
        }
        let v = |i: usize| nums.get(i).copied().unwrap_or(0.0) as i64;
        rows.push(CpuStatRow {
            id: id.to_string(),
            user: v(0),
            nice: v(1),
            system: v(2),
            idle: v(3),
            iowait: v(4),
            irq: v(5),
            softirq: v(6),
            steal: v(7),
        });
    }
    rows
}

pub fn parse_smaps_rollup(raw: &str) -> Option<MemoryBreakdown> {
    let values = parse_kv_kb(raw, true);
    let get = |k: &str| values.get(k).copied().map(|v| v * 1024);
    if !values.contains_key("Rss") && !values.contains_key("Pss") {
        return None;
    }
    let rss_bytes = get("Rss").unwrap_or(0);
    let pss_bytes = get("Pss").unwrap_or(rss_bytes);
    let private_bytes = get("Private_Clean").unwrap_or(0) + get("Private_Dirty").unwrap_or(0);
    let shared_bytes = get("Shared_Clean").unwrap_or(0) + get("Shared_Dirty").unwrap_or(0);
    let swap_bytes = get("Swap").unwrap_or(0);
    Some(MemoryBreakdown { rss_bytes, pss_bytes, private_bytes, shared_bytes, swap_bytes })
}

pub fn parse_proc_status(raw: &str) -> MemoryBreakdown {
    let values = parse_kv_kb(raw, false);
    let get = |k: &str| values.get(k).copied().unwrap_or(0) * 1024;
    let rss_bytes = get("VmRSS");
    MemoryBreakdown {
        rss_bytes,
        pss_bytes: rss_bytes,
        private_bytes: get("RssAnon"),
        shared_bytes: get("RssFile") + get("RssShmem"),
        swap_bytes: get("VmSwap"),
    }
}

pub fn proc_status_threads(raw: &str) -> i64 {
    let values = parse_kv_kb(raw, false);
    values.get("Threads").copied().unwrap_or(1)
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClassifiedProcess {
    pub component: ComponentId,
    pub role: String,
}

fn match_type_flag(cmdline: &str, _flag: &str) -> Option<String> {
    // /--type=([^\s\0]+)/
    let needle = "--type=";
    let start = cmdline.find(needle)? + needle.len();
    let rest = &cmdline[start..];
    let end = rest.find(|c: char| c.is_whitespace() || c == '\0').unwrap_or(rest.len());
    if end == 0 {
        None
    } else {
        Some(rest[..end].to_string())
    }
}

fn match_utility_sub(cmdline: &str) -> Option<String> {
    let needle = "--utility-sub-type=";
    let start = cmdline.find(needle)? + needle.len();
    let rest = &cmdline[start..];
    let end = rest.find(|c: char| c.is_whitespace() || c == '\0').unwrap_or(rest.len());
    if end == 0 {
        None
    } else {
        Some(rest[..end].to_string())
    }
}

fn cmd_looks_chromium(normalized_cmd: &str) -> bool {
    if normalized_cmd.contains("headless_shell") {
        return true;
    }
    // /(?:^|[/\s])(?:google-)?chrom(?:e|ium)/
    let bytes = normalized_cmd.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if normalized_cmd[i..].starts_with("chrom") {
            let boundary_ok = i == 0 || bytes[i - 1] == b'/' || (bytes[i - 1] as char).is_whitespace();
            let after = &normalized_cmd[i + 5..];
            let suffix_ok = after.starts_with('e') || after.starts_with("ium");
            if boundary_ok && suffix_ok {
                return true;
            }
        }
        if normalized_cmd[i..].starts_with("google-chrom") {
            let boundary_ok = i == 0 || bytes[i - 1] == b'/' || (bytes[i - 1] as char).is_whitespace();
            let after = &normalized_cmd[i + 12..];
            let suffix_ok = after.starts_with('e') || after.starts_with("ium");
            if boundary_ok && suffix_ok {
                return true;
            }
        }
        i += normalized_cmd[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
    }
    false
}

pub fn classify_process(
    pid: i64,
    root_pid: i64,
    comm: &str,
    cmdline: &str,
    supervisor_pid: i64,
) -> ClassifiedProcess {
    let classified = |component: ComponentId, role: &str| ClassifiedProcess { component, role: role.to_string() };
    if supervisor_pid != 0 && pid == supervisor_pid {
        return classified(ComponentId::Proxy, "Supervisor HTTP (Rust)");
    }
    if pid == root_pid {
        return classified(
            ComponentId::Proxy,
            if supervisor_pid != 0 { "Core HTTP (Rust)" } else { "Proxy HTTP (Rust)" },
        );
    }

    let normalized_comm = comm.to_lowercase();
    let normalized_cmd = cmdline.to_lowercase();
    let type_match = match_type_flag(cmdline, "--type=");
    let sub_type_match = match_utility_sub(cmdline);
    let is_chromium = type_match.is_some()
        || normalized_comm.contains("chrom")
        || normalized_comm.contains("headless_shell")
        || cmd_looks_chromium(&normalized_cmd);

    if is_chromium {
        let Some(ty) = type_match else {
            return classified(ComponentId::ChromiumBrowser, "Chromium · Processo principal");
        };
        return match ty.as_str() {
            "renderer" => classified(ComponentId::ChromiumRenderer, "Chromium · Renderer (Aba)"),
            "gpu-process" => classified(ComponentId::ChromiumGpu, "Chromium · GPU"),
            "utility" => {
                let sub = sub_type_match.unwrap_or_default();
                if sub.contains("NetworkService") {
                    classified(ComponentId::ChromiumUtility, "Chromium · Rede (NetworkService)")
                } else if sub.contains("StorageService") {
                    classified(ComponentId::ChromiumUtility, "Chromium · Armazenamento (StorageService)")
                } else if sub.contains("audio") {
                    classified(ComponentId::ChromiumUtility, "Chromium · Áudio")
                } else {
                    classified(ComponentId::ChromiumUtility, "Chromium · Utility")
                }
            }
            "zygote" => classified(ComponentId::ChromiumOther, "Chromium · Zygote"),
            other => classified(ComponentId::ChromiumOther, &format!("Chromium · {other}")),
        };
    }

    if normalized_cmd.contains("playwright") || normalized_comm == "node" {
        return classified(ComponentId::Playwright, "Driver Playwright");
    }

    classified(
        ComponentId::ChromiumOther,
        if comm.is_empty() { "Subprocesso" } else { comm },
    )
}
