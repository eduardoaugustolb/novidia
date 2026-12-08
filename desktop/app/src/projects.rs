//! Registro persistente de projetos (workdirs) para o app desktop portátil.
//!
//! Os projetos são gravados em `~/.novidia/projects.json` (independente do
//! diretório de lançamento do AppImage), preservando o último projeto ativo,
//! o histórico recente e permitindo trocar o `workdir` em tempo de execução.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};

use crate::api::models::ProjectItem;

/// Um projeto cadastrado com nome exibido e caminho absoluto do `workdir`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectEntry {
    pub id: String,
    pub name: String,
    pub path: PathBuf,
    pub last_opened_at: i64,
}

/// Estado persistido dos projetos em `~/.novidia/projects.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectRegistry {
    pub active_project_id: Option<String>,
    #[serde(default)]
    pub projects: Vec<ProjectEntry>,
}

impl ProjectRegistry {
    /// Caminho padrão do arquivo de projetos (`~/.novidia/projects.json`).
    pub fn default_path() -> PathBuf {
        let base = home_dir().unwrap_or_else(|| PathBuf::from("."));
        base.join(".novidia").join("projects.json")
    }

    /// Carrega o registro a partir do caminho padrão; em caso de ausência ou erro,
    /// devolve um registro vazio sem falhar a inicialização.
    pub fn load_default() -> Self {
        Self::load_from(&Self::default_path())
    }

    /// Carrega o registro de um caminho específico.
    pub fn load_from(path: &Path) -> Self {
        let Ok(raw) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    /// Salva o registro de forma atômica no caminho padrão.
    pub fn save_default(&self) -> Result<(), String> {
        self.save_to(&Self::default_path())
    }

    /// Salva o registro de forma atômica em um caminho específico.
    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|err| format!("não foi possível criar `{}`: {err}", parent.display()))?;
        }
        let mut json = serde_json::to_string_pretty(self)
            .map_err(|err| format!("falha ao serializar projetos: {err}"))?;
        json.push('\n');
        let tmp = path.with_extension(format!("json.tmp.{}", std::process::id()));
        std::fs::write(&tmp, json)
            .map_err(|err| format!("falha ao gravar `{}`: {err}", tmp.display()))?;
        if let Err(err) = std::fs::rename(&tmp, path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("falha ao atualizar `{}`: {err}", path.display()));
        }
        Ok(())
    }

    /// Retorna o projeto ativo atualmente selecionado (se existir no registro e no disco).
    pub fn active_project(&self) -> Option<&ProjectEntry> {
        let active_id = self.active_project_id.as_deref()?;
        self.projects
            .iter()
            .find(|p| p.id == active_id && p.path.is_dir())
    }

    /// Resolve o `workdir` inicial do app portátil:
    /// 1. `NOVIDIA_WORKSPACE` se definido e válido;
    /// 2. Projeto ativo salvo em `projects.json` (se o diretório ainda existir);
    /// 3. `current_dir()` se for um diretório utilizável (não `/tmp/.mount_*` do AppImage);
    /// 4. `HOME` do usuário.
    pub fn active_workspace(&self) -> PathBuf {
        if let Ok(env_ws) = std::env::var("NOVIDIA_WORKSPACE") {
            let candidate = PathBuf::from(env_ws.trim());
            if candidate.is_dir() {
                return std::fs::canonicalize(&candidate).unwrap_or(candidate);
            }
        }
        if let Some(project) = self.active_project() {
            return project.path.clone();
        }
        if let Ok(cwd) = std::env::current_dir()
            && is_usable_default_cwd(&cwd)
        {
            return cwd;
        }
        home_dir().unwrap_or_else(|| PathBuf::from("."))
    }

    /// Adiciona ou seleciona um diretório como projeto ativo, movendo-o para o topo.
    pub fn select_or_add(&mut self, raw_path: &Path) -> Result<ProjectEntry, String> {
        let expanded = expand_tilde(raw_path);
        if !expanded.exists() {
            return Err(format!("O diretório `{}` não existe.", expanded.display()));
        }
        if !expanded.is_dir() {
            return Err(format!("`{}` não é um diretório.", expanded.display()));
        }
        let canonical = std::fs::canonicalize(&expanded)
            .map_err(|err| format!("não foi possível acessar `{}`: {err}", expanded.display()))?;

        let now = unix_now();
        if let Some(pos) = self.projects.iter().position(|p| p.path == canonical) {
            let mut entry = self.projects.remove(pos);
            entry.last_opened_at = now;
            self.active_project_id = Some(entry.id.clone());
            self.projects.insert(0, entry.clone());
            return Ok(entry);
        }

        let name = canonical
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| canonical.display().to_string());
        let id = next_project_id();
        let entry = ProjectEntry {
            id: id.clone(),
            name,
            path: canonical,
            last_opened_at: now,
        };
        self.active_project_id = Some(id);
        self.projects.insert(0, entry.clone());
        Ok(entry)
    }

    /// Remove um projeto da lista; se era o ativo, ativa o próximo disponível (se houver).
    pub fn remove(&mut self, id: &str) {
        self.projects.retain(|p| p.id != id);
        if self.active_project_id.as_deref() == Some(id) {
            self.active_project_id = self.projects.first().map(|p| p.id.clone());
        }
    }

    /// Sincroniza a lista local com os projetos retornados pelo backend (`/api/projects`),
    /// preservando a ordem remota e mantendo o projeto ativo atual quando ainda válido.
    pub fn sync_from_remote(&mut self, remote: &[ProjectItem]) {
        if remote.is_empty() {
            return;
        }
        let active_path = self.active_project().map(|p| normalize_workspace_path(&p.path.to_string_lossy()));
        let mut merged = Vec::with_capacity(remote.len() + self.projects.len());
        let mut seen_paths = std::collections::HashSet::new();
        for (idx, item) in remote.iter().enumerate() {
            let path = PathBuf::from(&item.path);
            let norm = normalize_workspace_path(&item.path);
            if !seen_paths.insert(norm) {
                continue;
            }
            let local_ts = self
                .projects
                .iter()
                .find(|p| normalize_workspace_path(&p.path.to_string_lossy()) == normalize_workspace_path(&item.path))
                .map(|p| p.last_opened_at)
                .unwrap_or_else(|| unix_now().saturating_sub(idx as i64));
            merged.push(ProjectEntry {
                id: item.id.clone(),
                name: item.name.clone(),
                path,
                last_opened_at: local_ts,
            });
        }
        for local in &self.projects {
            let norm = normalize_workspace_path(&local.path.to_string_lossy());
            if seen_paths.insert(norm) {
                merged.push(local.clone());
            }
        }
        self.projects = merged;
        if let Some(active_norm) = active_path
            && let Some(found) = self
                .projects
                .iter()
                .find(|p| normalize_workspace_path(&p.path.to_string_lossy()) == active_norm)
        {
            self.active_project_id = Some(found.id.clone());
        } else if self.active_project().is_none() {
            self.active_project_id = self.projects.first().map(|p| p.id.clone());
        }
    }
}

/// Normaliza um caminho de workspace para comparação estável entre sessões e projetos.
pub fn normalize_workspace_path(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return PathBuf::new();
    }
    let path = expand_tilde(Path::new(trimmed));
    std::fs::canonicalize(&path).unwrap_or(path)
}

/// Detecta o branch git atual de `path` (`git rev-parse --abbrev-ref HEAD`).
pub fn detect_git_branch(path: &Path) -> Option<String> {
    if !path.is_dir() {
        return None;
    }
    let output = Command::new("git")
        .arg("-C")
        .arg(path)
        .args(["rev-parse", "--abbrev-ref", "HEAD"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let branch = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if branch.is_empty() || branch == "HEAD" {
        None
    } else {
        Some(branch)
    }
}

/// Abre um seletor nativo de pastas do sistema (`zenity` ou `kdialog`) se disponível.
/// Retorna `Ok(None)` se o usuário cancelar, ou `Err` se nenhum seletor estiver instalado.
pub fn pick_directory_dialog(initial: Option<&Path>) -> Result<Option<PathBuf>, String> {
    let start = initial
        .filter(|p| p.is_dir())
        .map(PathBuf::from)
        .or_else(home_dir)
        .unwrap_or_else(|| PathBuf::from("."));
    let start_str = start.to_string_lossy().into_owned();

    if let Ok(output) = Command::new("zenity")
        .args([
            "--file-selection",
            "--directory",
            "--title=Selecionar pasta do projeto",
            &format!("--filename={start_str}/"),
        ])
        .output()
    {
        if output.status.success() {
            let picked = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            return Ok((!picked.is_empty()).then(|| PathBuf::from(picked)));
        }
        return Ok(None);
    }

    if let Ok(output) = Command::new("kdialog")
        .args([
            "--getexistingdirectory",
            &start_str,
            "--title",
            "Selecionar pasta do projeto",
        ])
        .output()
    {
        if output.status.success() {
            let picked = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            return Ok((!picked.is_empty()).then(|| PathBuf::from(picked)));
        }
        return Ok(None);
    }

    Err("Nenhum seletor gráfico (zenity/kdialog) disponível; digite o caminho da pasta.".to_owned())
}

/// Formata um caminho para exibição compacta na UI (substituindo `HOME` por `~`).
pub fn format_workspace_path(path: &Path) -> String {
    if let Some(home) = home_dir()
        && let Ok(rel) = path.strip_prefix(&home)
    {
        if rel.as_os_str().is_empty() {
            return "~".to_owned();
        }
        return format!("~/{}", rel.display());
    }
    path.display().to_string()
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn expand_tilde(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    if let Some(rest) = raw.strip_prefix("~/")
        && let Some(home) = home_dir()
    {
        return home.join(rest);
    }
    if raw == "~"
        && let Some(home) = home_dir()
    {
        return home;
    }
    path.to_path_buf()
}

fn is_usable_default_cwd(cwd: &Path) -> bool {
    let s = cwd.to_string_lossy();
    if s == "/" || s.starts_with("/tmp/.mount_") {
        return false;
    }
    cwd.is_dir()
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn next_project_id() -> String {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("proj-{nanos}-{seq}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "novidia-projects-test-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir test root");
        dir
    }

    #[test]
    fn registry_persists_active_project_and_reorders() {
        let dir = test_temp_dir("persist");
        let proj_a = dir.join("alpha");
        let proj_b = dir.join("beta");
        std::fs::create_dir_all(&proj_a).expect("mkdir a");
        std::fs::create_dir_all(&proj_b).expect("mkdir b");
        let store_path = dir.join("projects.json");

        let mut reg = ProjectRegistry::default();
        let entry_a = reg.select_or_add(&proj_a).expect("add a");
        let entry_b = reg.select_or_add(&proj_b).expect("add b");
        reg.save_to(&store_path).expect("save");

        let loaded = ProjectRegistry::load_from(&store_path);
        assert_eq!(loaded.active_project_id.as_deref(), Some(entry_b.id.as_str()));
        assert_eq!(loaded.projects.len(), 2);
        assert_eq!(loaded.projects[0].id, entry_b.id);
        assert_eq!(loaded.projects[1].id, entry_a.id);
        assert_eq!(loaded.active_workspace(), std::fs::canonicalize(&proj_b).unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn select_or_add_rejects_missing_or_file_path() {
        let dir = test_temp_dir("reject");
        let file = dir.join("file.txt");
        std::fs::write(&file, "x").expect("write");

        let mut reg = ProjectRegistry::default();
        assert!(reg.select_or_add(&dir.join("missing")).is_err());
        assert!(reg.select_or_add(&file).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sync_from_remote_merges_and_preserves_active_workspace() {
        let dir = test_temp_dir("sync");
        let proj_a = dir.join("alpha");
        let proj_b = dir.join("beta");
        std::fs::create_dir_all(&proj_a).expect("mkdir a");
        std::fs::create_dir_all(&proj_b).expect("mkdir b");

        let mut reg = ProjectRegistry::default();
        reg.select_or_add(&proj_a).expect("add a");

        let remote = vec![
            ProjectItem {
                id: "remote-b".to_string(),
                name: "beta".to_string(),
                path: proj_b.display().to_string(),
                last_opened_at: "2026-12-07T02:00:00Z".to_string(),
                created_at: "2026-12-07T00:00:00Z".to_string(),
            },
            ProjectItem {
                id: "remote-a".to_string(),
                name: "alpha".to_string(),
                path: proj_a.display().to_string(),
                last_opened_at: "2026-12-07T01:00:00Z".to_string(),
                created_at: "2026-12-07T00:00:00Z".to_string(),
            },
        ];

        reg.sync_from_remote(&remote);
        assert_eq!(reg.projects.len(), 2);
        assert_eq!(reg.active_project_id.as_deref(), Some("remote-a"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
