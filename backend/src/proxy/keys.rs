//! Chaves em tempo de execução — port de `backend/proxy/keys.ts`.
//!
//! O processo não relê o ambiente do shell onde foi iniciado, então uma
//! variável exportada depois do boot é invisível para ele.
//! `PLAYGROUND_KEYS_FILE` cobre esse caso: o arquivo é lido a cada
//! sincronização e tem precedência sobre o ambiente do processo.

use super::types::{ContextSource, NvidiaApiSourceInfo};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;

/// Lê `NOME=valor` (com `export` opcional e aspas) de um arquivo de chaves.
pub fn parse_keys_file(text: &str) -> BTreeMap<String, String> {
    let mut result: BTreeMap<String, String> = BTreeMap::new();
    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((name, raw_value)) = parse_assignment(trimmed) else {
            continue;
        };
        if ["__proto__", "constructor", "prototype"].contains(&name.as_str()) {
            continue;
        }
        let mut value = raw_value.trim().to_string();
        let bytes: Vec<char> = value.chars().collect();
        if bytes.len() >= 2
            && (bytes[0] == '"' || bytes[0] == '\'')
            && bytes[bytes.len() - 1] == bytes[0]
        {
            value = bytes[1..bytes.len() - 1].iter().collect();
        } else {
            value = strip_trailing_comment(&value).trim().to_string();
        }
        result.insert(name, value);
    }
    result
}

fn parse_assignment(trimmed: &str) -> Option<(String, String)> {
    parse_assignment_inner(trimmed)
        .or_else(|| trimmed.strip_prefix("export").and_then(|r| parse_assignment_inner(r.trim_start())))
}

fn parse_assignment_inner(rest: &str) -> Option<(String, String)> {
    // /^(?:export\s+)?([A-Za-z_][A-Za-z0-9_]*)\s*=\s*(.*)$/
    let rest = rest;
    let mut chars = rest.char_indices();
    let (first_idx, first) = chars.next()?;
    if !(first.is_ascii_alphabetic() || first == '_') {
        return None;
    }
    let mut name_end = first_idx + first.len_utf8();
    for (idx, ch) in chars {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            name_end = idx + ch.len_utf8();
        } else {
            break;
        }
    }
    let name = &rest[..name_end];
    let after = rest[name_end..].trim_start();
    let value = after.strip_prefix('=')?;
    Some((name.to_string(), value.trim_start().to_string()))
}

fn strip_trailing_comment(value: &str) -> &str {
    // /\s+#.*$/
    let bytes = value.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'#' && i > 0 && (bytes[i - 1] as char).is_whitespace() {
            return value[..=i - 1].trim_end();
        }
        i += 1;
    }
    value
}

pub fn keys_file_path(env: &HashMap<String, String>) -> PathBuf {
    let configured = env.get("PLAYGROUND_KEYS_FILE").map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    let path = configured.unwrap_or_else(|| {
        super::config::playground_state_dir().join("keys.env").to_string_lossy().into_owned()
    });
    expand_tilde(&path)
}

fn expand_tilde(path: &str) -> PathBuf {
    if path == "~" || path.starts_with("~/") {
        if let Some(home) = std::env::var_os("HOME") {
            let mut p = PathBuf::from(home);
            let rest = path[1..].trim_start_matches('/');
            if !rest.is_empty() {
                p.push(rest);
            }
            return p;
        }
    }
    PathBuf::from(path)
}

pub fn read_keys_file(path: &std::path::Path) -> BTreeMap<String, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => parse_keys_file(&text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
        Err(e) => {
            eprintln!("API NVIDIA: falha ao ler {}: {}", path.display(), e);
            BTreeMap::new()
        }
    }
}

pub fn is_nvidia_key_name(name: &str) -> bool {
    // /^NVIDIA_API_KEY(?:_[1-9]\d*)?$/
    let Some(rest) = name.strip_prefix("NVIDIA_API_KEY") else {
        return false;
    };
    if rest.is_empty() {
        return true;
    }
    let Some(num) = rest.strip_prefix('_') else { return false };
    !num.is_empty()
        && num.as_bytes()[0] != b'0'
        && num.bytes().all(|b| b.is_ascii_digit())
}

/// Nomes de chaves configurados (ambiente + arquivo), válidos ou não.
pub fn configured_key_names(merged: &HashMap<String, String>) -> HashSet<String> {
    merged
        .iter()
        .filter(|(name, value)| is_nvidia_key_name(name) && !value.trim().is_empty())
        .map(|(name, _)| name.clone())
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
pub struct KeySyncPlan {
    /// Chaves novas no ambiente, sem índice reservado.
    pub add: Vec<NvidiaApiSourceInfo>,
    /// Chaves que voltaram ao ambiente e ocupam um índice já removido.
    pub resurrect: Vec<(usize, NvidiaApiSourceInfo)>,
    /// Mesmo nome, valor diferente: a chave foi rotacionada.
    pub update: Vec<(usize, NvidiaApiSourceInfo)>,
    /// Índices que saíram do ambiente e param de receber trabalho.
    pub retire: Vec<usize>,
    pub unchanged: i64,
}

/// Compara as chaves do processo com as do ambiente, sem tocar em nada.
pub fn plan_key_sync(
    sources: &[ContextSource],
    removed: &HashSet<usize>,
    fresh: &[NvidiaApiSourceInfo],
    configured: &HashSet<String>,
) -> KeySyncPlan {
    let mut active: HashMap<String, usize> = HashMap::new();
    let mut retired: HashMap<String, usize> = HashMap::new();
    for (index, source) in sources.iter().enumerate() {
        if let ContextSource::NvidiaApi(info) = source {
            if removed.contains(&index) {
                retired.insert(info.account.clone(), index);
            } else {
                active.insert(info.account.clone(), index);
            }
        }
    }
    let mut plan = KeySyncPlan { add: Vec::new(), resurrect: Vec::new(), update: Vec::new(), retire: Vec::new(), unchanged: 0 };
    for source in fresh {
        if let Some(&index) = active.get(&source.account) {
            let current = sources[index].nvidia_api().unwrap();
            if current.fingerprint.is_some()
                && source.fingerprint.is_some()
                && current.fingerprint != source.fingerprint
            {
                plan.update.push((index, source.clone()));
            } else {
                plan.unchanged += 1;
            }
            continue;
        }
        if let Some(&returned) = retired.get(&source.account) {
            plan.resurrect.push((returned, source.clone()));
        } else {
            plan.add.push(source.clone());
        }
    }
    // Só sai do rodízio quem desapareceu do ambiente: uma falha de rede na
    // validação não derruba uma chave que continua configurada.
    for (name, index) in &active {
        if !configured.contains(name) {
            plan.retire.push(*index);
        }
    }
    plan
}

pub struct KeyInventory {
    pub sources: Vec<crate::proxy::transports::nvidia_api::NvidiaApiSource>,
    pub names: std::collections::HashSet<String>,
}

/// Chaves visíveis ao processo agora: ambiente e, se configurado, o arquivo.
pub async fn load_key_inventory(env: &HashMap<String, String>) -> KeyInventory {
    let mut merged = env.clone();
    for (k, v) in read_keys_file(&keys_file_path(env)) {
        merged.insert(k, v);
    }
    let names = configured_key_names(&merged);
    let sources = crate::proxy::transports::nvidia_api::load_nvidia_api_sources(&merged).await;
    KeyInventory { sources, names }
}

pub async fn load_key_sources(env: &HashMap<String, String>) -> Vec<crate::proxy::transports::nvidia_api::NvidiaApiSource> {
    load_key_inventory(env).await.sources
}
