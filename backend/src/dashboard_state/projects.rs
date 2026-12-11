//! Projetos (backend-hub) — port de `listProjects`/`upsertProject`/
//! `removeProject`/`touchProject`.

use super::types::ProjectRecord;
use super::DashboardState;
use std::path::{Component, Path, PathBuf};

/// `resolve()` do Node: absoluto a partir do CWD, com normalização lexical.
pub fn lexical_resolve(raw: &str) -> PathBuf {
    let path = Path::new(raw);
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(path)
    };
    let mut out = PathBuf::new();
    for component in joined.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() {
        out.push("/");
    }
    out
}

fn new_uuid() -> String {
    use rand::Rng;
    let mut bytes = [0u8; 16];
    rand::rng().fill(&mut bytes);
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7], bytes[8], bytes[9],
        bytes[10], bytes[11], bytes[12], bytes[13], bytes[14], bytes[15]
    )
}

fn row_project(row: &rusqlite::Row<'_>) -> rusqlite::Result<ProjectRecord> {
    Ok(ProjectRecord {
        id: row.get(0)?,
        name: row.get(1)?,
        path: row.get(2)?,
        last_opened_at: row.get(3)?,
        created_at: row.get(4)?,
    })
}

impl DashboardState {
    pub fn list_projects(&self) -> Vec<ProjectRecord> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT id, name, path, last_opened_at, created_at
                 FROM projects ORDER BY last_opened_at DESC, created_at DESC",
            )
            .unwrap();
        let rows = stmt.query_map([], row_project).unwrap();
        rows.filter_map(|r| r.ok()).collect()
    }

    pub fn upsert_project(&self, name: Option<&str>, path: &str) -> Result<ProjectRecord, String> {
        let raw_path = path.trim();
        if raw_path.is_empty() {
            return Err("Caminho do projeto obrigatório.".to_string());
        }
        let normalized = lexical_resolve(raw_path);
        let normalized_str = normalized.to_string_lossy().into_owned();
        let now = super::types::now_iso();
        let conn = self.conn.lock().unwrap();
        let existing: Result<ProjectRecord, _> = conn.query_row(
            "SELECT id, name, path, last_opened_at, created_at FROM projects WHERE path = ?1",
            rusqlite::params![normalized_str],
            row_project,
        );
        if let Ok(existing) = existing {
            let next_name = name.map(|n| n.trim()).filter(|n| !n.is_empty()).unwrap_or(&existing.name).to_string();
            let _ = conn.execute(
                "UPDATE projects SET name = ?1, last_opened_at = ?2 WHERE id = ?3",
                rusqlite::params![next_name, now, existing.id],
            );
            return Ok(ProjectRecord { name: next_name, last_opened_at: now.clone(), ..existing });
        }
        let id = new_uuid();
        let basename = normalized.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let project_name = name
            .map(|n| n.trim().to_string())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| if basename.is_empty() { normalized_str.clone() } else { basename });
        let _ = conn.execute(
            "INSERT INTO projects (id, name, path, last_opened_at, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![id, project_name, normalized_str, now, now],
        );
        Ok(ProjectRecord {
            id,
            name: project_name,
            path: normalized_str,
            last_opened_at: now.clone(),
            created_at: now,
        })
    }

    pub fn remove_project(&self, id: &str) -> bool {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM projects WHERE id = ?1", rusqlite::params![id])
            .map(|changes| changes > 0)
            .unwrap_or(false)
    }

    pub fn touch_project(&self, id: &str) -> Option<ProjectRecord> {
        let conn = self.conn.lock().unwrap();
        let existing: Result<ProjectRecord, _> = conn.query_row(
            "SELECT id, name, path, last_opened_at, created_at FROM projects WHERE id = ?1",
            rusqlite::params![id],
            row_project,
        );
        let existing = existing.ok()?;
        let now = super::types::now_iso();
        let _ = conn.execute(
            "UPDATE projects SET last_opened_at = ?1 WHERE id = ?2",
            rusqlite::params![now, id],
        );
        Some(ProjectRecord { last_opened_at: now, ..existing })
    }
}
