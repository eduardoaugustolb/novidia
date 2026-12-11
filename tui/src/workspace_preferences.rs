//! Port de `tui/src/workspace-preferences.ts`.
//!
//! DESVIO DOCUMENTADO (ver PARITY.md): o nome do arquivo usa wyhash final3,
//! enquanto o TS usa `Bun.hash` (algoritmo não reproduzido — testados wyhash,
//! rapidhash, xxHash64 e FNV contra o oráculo Bun sem match). Schema, valores
//! default e escrita atômica são idênticos; cada binário lê os arquivos que
//! ele próprio nomeia.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

use crate::backend_client::resolve_novidia_home;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WorkspacePreferences {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(rename = "planMode", default, skip_serializing_if = "Option::is_none")]
    pub plan_mode: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<String>,
}

const SECRET: [u64; 4] = [
    0xa0761d6478bd642f,
    0xe7037ed1a0b428db,
    0x8ebc6af09c88c6e3,
    0x589965cc75374cc3,
];

fn mum(a: u64, b: u64) -> u64 {
    let r = (a as u128) * (b as u128);
    (r as u64) ^ ((r >> 64) as u64)
}

fn read_u32(p: &[u8], i: usize) -> u64 {
    u32::from_le_bytes([p[i], p[i + 1], p[i + 2], p[i + 3]]) as u64
}

fn read_u64(p: &[u8], i: usize) -> u64 {
    u64::from_le_bytes([
        p[i],
        p[i + 1],
        p[i + 2],
        p[i + 3],
        p[i + 4],
        p[i + 5],
        p[i + 6],
        p[i + 7],
    ])
}

fn read_u24(p: &[u8], len: usize) -> u64 {
    ((p[0] as u64) << 16) | ((p[len >> 1] as u64) << 8) | p[len - 1] as u64
}

/// Wyhash final3 (seed 0) — substituto documentado do `Bun.hash` do TS.
pub fn wyhash_final3(input: &[u8]) -> u64 {
    let len = input.len();
    let mut seed: u64 = mum(SECRET[0], SECRET[1]);
    let (a, b): (u64, u64);
    if len <= 16 {
        if len >= 4 {
            a = (read_u32(input, 0) << 32) | read_u32(input, (len >> 3) << 2);
            b = (read_u32(input, len - 4) << 32) | read_u32(input, len - 4 - ((len >> 3) << 2));
        } else if len > 0 {
            a = read_u24(input, len);
            b = 0;
        } else {
            a = 0;
            b = 0;
        }
    } else {
        let mut i = len;
        let mut off = 0usize;
        if i > 48 {
            let mut see1 = seed;
            let mut see2 = seed;
            while i > 48 {
                seed = mum(
                    read_u64(input, off) ^ SECRET[1],
                    read_u64(input, off + 8) ^ seed,
                );
                see1 = mum(
                    read_u64(input, off + 16) ^ SECRET[2],
                    read_u64(input, off + 24) ^ see1,
                );
                see2 = mum(
                    read_u64(input, off + 32) ^ SECRET[3],
                    read_u64(input, off + 40) ^ see2,
                );
                off += 48;
                i -= 48;
            }
            seed ^= see1 ^ see2;
        }
        while i > 16 {
            seed = mum(
                read_u64(input, off) ^ SECRET[1],
                read_u64(input, off + 8) ^ seed,
            );
            i -= 16;
            off += 16;
        }
        a = read_u64(input, off + i - 16);
        b = read_u64(input, off + i - 8);
    }
    mum(SECRET[1] ^ len as u64, mum(a ^ SECRET[1], b ^ seed))
}

pub fn workspace_preferences_path(workspace: &str) -> PathBuf {
    let resolved = crate::backend_client::resolve_path(workspace);
    let hash = wyhash_final3(resolved.as_bytes());
    let home = resolve_novidia_home(None);
    home.join("cli/workspaces").join(format!("{:x}.json", hash))
}

pub fn read_workspace_preferences(workspace: &str) -> WorkspacePreferences {
    let path = workspace_preferences_path(workspace);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return WorkspacePreferences::default();
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return WorkspacePreferences::default();
    };
    WorkspacePreferences {
        model: value
            .get("model")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()),
        plan_mode: value.get("planMode").and_then(|v| v.as_bool()),
        goal: value
            .get("goal")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .map(|s| s.to_string()),
    }
}

pub fn write_workspace_preferences(
    workspace: &str,
    prefs: &WorkspacePreferences,
) -> std::io::Result<()> {
    let path = workspace_preferences_path(workspace);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
        }
    }
    let body = serde_json::to_string(prefs).unwrap_or_else(|_| "{}".to_string());
    let unique = format!(
        "{}.tmp",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    );
    let tmp_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp_path = path.with_file_name(format!("{}.{}", tmp_name, unique));
    let result = (|| {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts.open(&tmp_path)?;
        use std::io::Write;
        file.write_all(body.as_bytes())?;
        drop(file);
        std::fs::rename(&tmp_path, &path)?;
        Ok::<(), std::io::Error>(())
    })();
    let _ = std::fs::remove_file(&tmp_path);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wyhash_known_vectors() {
        // Vetores do wyhash final3 (seed 0).
        assert_eq!(wyhash_final3(b""), 0x146a6b2ea9984c76);
        assert_eq!(wyhash_final3(b"hello"), 0x0ec2e2094795ab8);
    }

    #[test]
    fn roundtrip_preferences() {
        let dir = std::env::temp_dir().join(format!("novidia-prefs-test-{}", std::process::id()));
        let ws = dir.to_string_lossy().into_owned();
        std::env::set_var("NOVIDIA_HOME", &dir);
        let prefs = WorkspacePreferences {
            model: Some("z-ai/glm-5.3-flash".into()),
            plan_mode: Some(true),
            goal: Some("ship it".into()),
        };
        write_workspace_preferences(&ws, &prefs).unwrap();
        let back = read_workspace_preferences(&ws);
        assert_eq!(back.model.as_deref(), Some("z-ai/glm-5.3-flash"));
        assert_eq!(back.plan_mode, Some(true));
        assert_eq!(back.goal.as_deref(), Some("ship it"));
        let text = std::fs::read_to_string(workspace_preferences_path(&ws)).unwrap();
        assert!(!text.ends_with('\n'));
        std::env::remove_var("NOVIDIA_HOME");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
