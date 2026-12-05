//! Projeções de estado observáveis.
//!
//! No harness original, os controladores remotos publicam projeções do
//! estado vivo: o roster de jobs que uma sessão enxerga, o catálogo de
//! subagentes e o estado de uma sessão. Uma projeção é uma cópia
//! observável,derivada do estado real; ela nunca é a fonte da verdade e
//! nunca alimenta o cursor de consumo do modelo.
//!
//! Aqui as projeções são mantidas em um [`ProjectionRegistry`]: cada
//! namespace guarda um conjunto de valores indexados por chave, e um
//! snapshot devolve o conjunto inteiro como um objeto JSON. As projeções
//! tipadas mínimas de sessão e job vivem neste crate para mantê-lo
//! independente de `novidia-session` e `novidia-jobs`: elas descrevem o
//! estado observável, não o modelo interno desses crates.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Namespace reservado às projeções de sessão.
pub const SESSION_NAMESPACE: &str = "session";
/// Namespace reservado às projeções de job.
pub const JOB_NAMESPACE: &str = "job";

/// Registro de projeções por namespace.
#[derive(Clone, Debug, Default)]
pub struct ProjectionRegistry {
    namespaces: BTreeMap<String, BTreeMap<String, Value>>,
}

impl ProjectionRegistry {
    /// Cria um registro vazio.
    pub fn new() -> Self {
        Self {
            namespaces: BTreeMap::new(),
        }
    }

    /// Publica (ou substitui) o valor de uma chave de um namespace.
    pub fn set(&mut self, namespace: impl Into<String>, key: impl Into<String>, value: Value) {
        self.namespaces
            .entry(namespace.into())
            .or_default()
            .insert(key.into(), value);
    }

    /// Snapshot observável de um namespace.
    ///
    /// Devolve `None` quando o namespace nunca foi publicado; um namespace
    /// publicado e vazio devolve um objeto vazio.
    pub fn snapshot(&self, namespace: &str) -> Option<Value> {
        let values = self.namespaces.get(namespace)?;
        let mut object = Map::new();
        for (key, value) in values {
            object.insert(key.clone(), value.clone());
        }
        Some(Value::Object(object))
    }

    /// Valor de uma chave de um namespace.
    pub fn get(&self, namespace: &str, key: &str) -> Option<&Value> {
        self.namespaces.get(namespace)?.get(key)
    }

    /// Remove uma chave de um namespace.
    pub fn remove(&mut self, namespace: &str, key: &str) -> Option<Value> {
        self.namespaces.get_mut(namespace)?.remove(key)
    }

    /// Remove um namespace inteiro.
    pub fn clear(&mut self, namespace: &str) {
        self.namespaces.remove(namespace);
    }

    /// Namespaces publicados, em ordem alfabética.
    pub fn namespaces(&self) -> Vec<String> {
        self.namespaces.keys().cloned().collect()
    }

    /// Chaves publicadas em um namespace, em ordem alfabética.
    pub fn keys(&self, namespace: &str) -> Vec<String> {
        self.namespaces
            .get(namespace)
            .map(|values| values.keys().cloned().collect())
            .unwrap_or_default()
    }

    /// Publica uma projeção de sessão.
    pub fn set_session(&mut self, projection: &SessionProjection) {
        self.set(
            SESSION_NAMESPACE,
            projection.id.clone(),
            projection.to_value(),
        );
    }

    /// Publica uma projeção de job.
    pub fn set_job(&mut self, projection: &JobProjection) {
        self.set(JOB_NAMESPACE, projection.id.clone(), projection.to_value());
    }
}

/// A projeção observável de uma sessão.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionProjection {
    /// Identificador da sessão.
    pub id: String,
    /// Título legível da sessão.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Estado corrente da sessão (`idle`, `running`, ...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    /// Momento da última mudança observável.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    /// Campos extras publicados pelo dono da projeção.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub attributes: BTreeMap<String, Value>,
}

impl SessionProjection {
    /// Cria uma projeção mínima de sessão.
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: None,
            state: None,
            updated_at: None,
            attributes: BTreeMap::new(),
        }
    }

    /// Define o estado observável da sessão.
    pub fn with_state(mut self, state: impl Into<String>) -> Self {
        self.state = Some(state.into());
        self
    }

    /// Define o título legível da sessão.
    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// Converte a projeção em JSON.
    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }

    /// Reconstrói a projeção a partir do JSON publicado.
    pub fn from_value(value: &Value) -> Result<Self, ProjectionError> {
        serde_json::from_value(value.clone()).map_err(|error| ProjectionError::Invalid {
            what: "session projection",
            message: error.to_string(),
        })
    }
}

/// A projeção observável de um job em background.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobProjection {
    /// Identificador do job.
    pub id: String,
    /// Sessão dona do job, quando houver.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// Estado do job (`running`, `stopping`, `finished`, ...).
    pub status: String,
    /// Total de bytes retidos na saída do job.
    #[serde(default)]
    pub output_total: u64,
    /// Campos extras publicados pelo dono da projeção.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub attributes: BTreeMap<String, Value>,
}

impl JobProjection {
    /// Cria uma projeção mínima de job.
    pub fn new(id: impl Into<String>, status: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            session_id: None,
            status: status.into(),
            output_total: 0,
            attributes: BTreeMap::new(),
        }
    }

    /// Define a sessão dona do job.
    pub fn with_session_id(mut self, session_id: impl Into<String>) -> Self {
        self.session_id = Some(session_id.into());
        self
    }

    /// Converte a projeção em JSON.
    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }

    /// Reconstrói a projeção a partir do JSON publicado.
    pub fn from_value(value: &Value) -> Result<Self, ProjectionError> {
        serde_json::from_value(value.clone()).map_err(|error| ProjectionError::Invalid {
            what: "job projection",
            message: error.to_string(),
        })
    }
}

/// Uma falha ao ler ou escrever uma projeção.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ProjectionError {
    /// O JSON publicado não descreve a projeção esperada.
    #[error("invalid {what}: {message}")]
    Invalid {
        /// Qual projeção foi rejeitada.
        what: &'static str,
        /// Motivo da rejeição.
        message: String,
    },
}
