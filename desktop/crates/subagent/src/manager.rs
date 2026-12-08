//! Manager de subagentes: registro de filhos, profundidade e catálogo.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::error::{SubagentDepthError, SubagentError};
use crate::provider::{SubagentExecution, SubagentProvider, SubagentStartRequest};
use crate::types::{
    ChildHandle, SubagentCatalogEntry, SubagentOptions, SubagentResult, SubagentStatus,
};

/// Profundidade máxima padrão: apenas filhos diretos podem ser delegados.
pub const DEFAULT_MAX_DEPTH: usize = 1;

#[derive(Clone)]
struct ChildEntry {
    id: String,
    order: u64,
    parent_id: String,
    label: String,
    name: String,
    provider: String,
    depth: usize,
    status: SubagentStatus,
    created_at_ms: u64,
    finished_at_ms: Option<u64>,
    duration_ms: Option<u64>,
    execution: Arc<dyn SubagentExecution>,
    result: Option<SubagentResult>,
}

struct Inner {
    providers: RwLock<HashMap<String, Arc<dyn SubagentProvider>>>,
    default_provider: RwLock<Option<String>>,
    children: RwLock<HashMap<String, ChildEntry>>,
    max_depth: usize,
    counter: AtomicU64,
}

/// Registro e ciclo de vida dos subagentes.
///
/// O manager é clonável e compartilhável: as tools do modelo, o agente pai e
/// o runtime usam a mesma instância.
#[derive(Clone)]
pub struct SubagentManager {
    inner: Arc<Inner>,
}

impl Default for SubagentManager {
    fn default() -> Self {
        Self::new()
    }
}

impl SubagentManager {
    /// Cria o manager com a profundidade máxima padrão (`1`).
    pub fn new() -> Self {
        Self::with_max_depth(DEFAULT_MAX_DEPTH)
    }

    /// Cria o manager com uma profundidade máxima explícita.
    ///
    /// `0` desabilita a delegação; `1` permite apenas filhos diretos.
    pub fn with_max_depth(max_depth: usize) -> Self {
        Self {
            inner: Arc::new(Inner {
                providers: RwLock::new(HashMap::new()),
                default_provider: RwLock::new(None),
                children: RwLock::new(HashMap::new()),
                max_depth,
                counter: AtomicU64::new(0),
            }),
        }
    }

    /// Profundidade máxima configurada.
    pub fn max_depth(&self) -> usize {
        self.inner.max_depth
    }

    /// Registra um provider sob o nome que ele declara.
    ///
    /// O primeiro provider registrado também vira o provider padrão.
    pub fn register_provider(
        &self,
        provider: Arc<dyn SubagentProvider>,
    ) -> Result<(), SubagentError> {
        let name = provider.name().to_owned();
        {
            let mut providers = self
                .inner
                .providers
                .write()
                .map_err(|_| SubagentError::Poisoned)?;
            providers.insert(name.clone(), provider);
        }
        let mut default = self
            .inner
            .default_provider
            .write()
            .map_err(|_| SubagentError::Poisoned)?;
        if default.is_none() {
            *default = Some(name);
        }
        Ok(())
    }

    /// Nomes dos providers registrados.
    pub fn provider_names(&self) -> Vec<String> {
        let Ok(providers) = self.inner.providers.read() else {
            return Vec::new();
        };
        let mut names: Vec<String> = providers.keys().cloned().collect();
        names.sort();
        names
    }

    /// Executa uma tarefa em um subagente novo e aguarda o resultado.
    ///
    /// O pai recebe apenas o resultado final; o histórico interno do filho
    /// permanece isolado na sessão do filho.
    pub async fn run_task(
        &self,
        parent_id: &str,
        task: &str,
        options: SubagentOptions,
    ) -> Result<SubagentResult, SubagentError> {
        let (handle, execution) = self
            .start_child(parent_id, Some(task.to_owned()), options)
            .await?;
        let result = execution.wait_turn().await?;
        let result = SubagentResult {
            child_id: handle.child_id,
            label: handle.label,
            ..result
        };
        self.record_result(&result);
        Ok(result)
    }

    /// Cria um subagente continuável e devolve o handle de controle.
    ///
    /// O filho fica registrado no catálogo do pai e aceita mensagens
    /// posteriores via [`SubagentManager::send_message`].
    pub async fn spawn_child(
        &self,
        parent_id: &str,
        options: SubagentOptions,
    ) -> Result<ChildHandle, SubagentError> {
        let (handle, _) = self
            .start_child(parent_id, options.task.clone(), options)
            .await?;
        Ok(handle)
    }

    /// Lista os filhos diretos de um pai, na ordem de criação.
    pub fn list_children(&self, parent_id: &str) -> Vec<SubagentCatalogEntry> {
        let Ok(children) = self.inner.children.read() else {
            return Vec::new();
        };
        let mut entries: Vec<SubagentCatalogEntry> = children
            .values()
            .filter(|entry| entry.parent_id == parent_id)
            .map(|entry| SubagentCatalogEntry {
                id: entry.id.clone(),
                label: entry.label.clone(),
                name: entry.name.clone(),
                status: entry.status,
                provider: entry.provider.clone(),
                depth: entry.depth,
                created_at_ms: entry.created_at_ms,
                finished_at_ms: entry.finished_at_ms,
                duration_ms: entry.duration_ms,
            })
            .collect();
        entries.sort_by_key(|entry| entry.created_at_ms);
        entries
    }

    /// Catálogo completo dos filhos conhecidos pelo manager.
    pub fn list_all(&self) -> Vec<SubagentCatalogEntry> {
        let Ok(children) = self.inner.children.read() else {
            return Vec::new();
        };
        let mut entries: Vec<ChildEntry> = children.values().cloned().collect();
        entries.sort_by_key(|entry| entry.order);
        entries
            .into_iter()
            .map(|entry| SubagentCatalogEntry {
                id: entry.id.clone(),
                label: entry.label.clone(),
                name: entry.name.clone(),
                status: entry.status,
                provider: entry.provider.clone(),
                depth: entry.depth,
                created_at_ms: entry.created_at_ms,
                finished_at_ms: entry.finished_at_ms,
                duration_ms: entry.duration_ms,
            })
            .collect()
    }

    /// Linha de catálogo de um filho, quando ele existe.
    pub fn child(&self, child_id: &str) -> Option<SubagentCatalogEntry> {
        self.list_all()
            .into_iter()
            .find(|entry| entry.id == child_id)
    }

    /// Envia uma mensagem de continuação para um filho em execução.
    pub async fn send_message(&self, child_id: &str, text: &str) -> Result<(), SubagentError> {
        let execution = self.execution(child_id)?;
        execution.send_message(text).await
    }

    /// Interrompe o turno corrente de um filho.
    pub async fn interrupt(&self, child_id: &str) -> Result<(), SubagentError> {
        let execution = self.execution(child_id)?;
        execution.interrupt().await?;
        if let Ok(mut children) = self.inner.children.write()
            && let Some(entry) = children.get_mut(child_id)
        {
            entry.status = SubagentStatus::Interrupted;
        }
        Ok(())
    }

    /// Aguarda o resultado do próximo turno de um filho.
    pub async fn wait(&self, child_id: &str) -> Result<SubagentResult, SubagentError> {
        if let Some(result) = self.stored_result(child_id)? {
            return Ok(result);
        }
        let execution = self.execution(child_id)?;
        let result = execution.wait_turn().await?;
        self.record_result(&result);
        Ok(result)
    }

    async fn start_child(
        &self,
        parent_id: &str,
        task: Option<String>,
        options: SubagentOptions,
    ) -> Result<(ChildHandle, Arc<dyn SubagentExecution>), SubagentError> {
        let depth = self.resolve_depth(parent_id, &options)?;
        let provider = self.resolve_provider(options.provider.as_deref())?;
        let provider_name = provider.name().to_owned();
        let order = self.inner.counter.fetch_add(1, Ordering::SeqCst) + 1;
        let child_id = format!("subagent-{order}");
        let name = self.next_name(parent_id);
        let label = options
            .label
            .clone()
            .filter(|label| !label.trim().is_empty())
            .unwrap_or_else(|| name.clone());

        let request = SubagentStartRequest {
            child_id: child_id.clone(),
            parent_id: parent_id.to_owned(),
            task,
            label: label.clone(),
            depth,
            model: options.model.clone(),
        };

        let execution = provider.start(request).await?;
        let execution: Arc<dyn SubagentExecution> = Arc::from(execution);

        let entry = ChildEntry {
            id: child_id.clone(),
            order,
            parent_id: parent_id.to_owned(),
            label: label.clone(),
            name: name.clone(),
            provider: provider_name,
            depth,
            status: SubagentStatus::Running,
            created_at_ms: now_ms(),
            finished_at_ms: None,
            duration_ms: None,
            execution: Arc::clone(&execution),
            result: None,
        };
        {
            let mut children = self
                .inner
                .children
                .write()
                .map_err(|_| SubagentError::Poisoned)?;
            children.insert(child_id.clone(), entry);
        }

        Ok((
            ChildHandle {
                child_id,
                label,
                name,
                parent_id: parent_id.to_owned(),
                depth,
            },
            execution,
        ))
    }

    fn resolve_depth(
        &self,
        parent_id: &str,
        options: &SubagentOptions,
    ) -> Result<usize, SubagentError> {
        let parent_depth = match options.parent_depth {
            Some(depth) => depth,
            None => self
                .inner
                .children
                .read()
                .ok()
                .and_then(|children| children.get(parent_id).map(|entry| entry.depth))
                .unwrap_or(0),
        };
        let depth = parent_depth.saturating_add(1);
        if depth > self.inner.max_depth {
            return Err(SubagentDepthError {
                attempted_depth: depth,
                max_depth: self.inner.max_depth,
            }
            .into());
        }
        Ok(depth)
    }

    fn resolve_provider(
        &self,
        name: Option<&str>,
    ) -> Result<Arc<dyn SubagentProvider>, SubagentError> {
        let providers = self
            .inner
            .providers
            .read()
            .map_err(|_| SubagentError::Poisoned)?;
        if let Some(name) = name {
            return providers
                .get(name)
                .cloned()
                .ok_or_else(|| SubagentError::ProviderNotFound(name.to_owned()));
        }
        let default = self
            .inner
            .default_provider
            .read()
            .map_err(|_| SubagentError::Poisoned)?
            .clone();
        match default {
            Some(name) => providers
                .get(&name)
                .cloned()
                .ok_or(SubagentError::ProviderNotFound(name)),
            None => Err(SubagentError::ProviderNotFound("default".to_owned())),
        }
    }

    fn next_name(&self, parent_id: &str) -> String {
        let taken: Vec<String> = self
            .inner
            .children
            .read()
            .map(|children| {
                children
                    .values()
                    .filter(|entry| entry.parent_id == parent_id)
                    .map(|entry| entry.name.clone())
                    .collect()
            })
            .unwrap_or_default();
        let mut index = 1usize;
        loop {
            let candidate = format!("agent-{index}");
            if !taken.contains(&candidate) {
                return candidate;
            }
            index += 1;
        }
    }

    fn execution(&self, child_id: &str) -> Result<Arc<dyn SubagentExecution>, SubagentError> {
        let children = self
            .inner
            .children
            .read()
            .map_err(|_| SubagentError::Poisoned)?;
        children
            .get(child_id)
            .map(|entry| Arc::clone(&entry.execution))
            .ok_or_else(|| SubagentError::NotFound(child_id.to_owned()))
    }

    fn stored_result(&self, child_id: &str) -> Result<Option<SubagentResult>, SubagentError> {
        let children = self
            .inner
            .children
            .read()
            .map_err(|_| SubagentError::Poisoned)?;
        Ok(children
            .get(child_id)
            .and_then(|entry| entry.result.clone()))
    }

    fn record_result(&self, result: &SubagentResult) {
        let Ok(mut children) = self.inner.children.write() else {
            return;
        };
        let Some(entry) = children.get_mut(&result.child_id) else {
            return;
        };
        entry.status = result.status;
        entry.duration_ms = Some(result.duration_ms);
        entry.finished_at_ms = Some(now_ms());
        entry.result = Some(result.clone());
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}
