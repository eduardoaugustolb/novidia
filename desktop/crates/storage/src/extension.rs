use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum ExtensionEvent {
    BeforeModelRequest { request: Value },
    AfterModelResponse { response: Value },
    BeforeToolCall { tool: String, arguments: Value },
    AfterToolCall { tool: String, result: Value },
    Custom { name: String, payload: Value },
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExtensionOutcome {
    pub modified: bool,
    pub payload: Option<Value>,
    pub stop_propagation: bool,
}

pub trait Extension: Send + Sync {
    fn name(&self) -> &str;
    fn priority(&self) -> i32 {
        0
    }
    fn handle(&self, event: &ExtensionEvent) -> Result<ExtensionOutcome, ExtensionError>;
}

#[derive(Debug, Error)]
pub enum ExtensionError {
    #[error("extension '{0}' failed: {1}")]
    HandlerFailed(String, String),
    #[error("extension '{0}' is not registered")]
    NotFound(String),
    #[error("extension id {0} is already registered")]
    Duplicate(u64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RegistrationId(pub u64);

struct Registration {
    id: RegistrationId,
    extension: Arc<dyn Extension>,
    enabled: bool,
}

#[derive(Default)]
pub struct ExtensionRegistry {
    registrations: Vec<Registration>,
    next_id: u64,
}

impl ExtensionRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(
        &mut self,
        extension: Arc<dyn Extension>,
    ) -> Result<RegistrationId, ExtensionError> {
        self.next_id += 1;
        let id = RegistrationId(self.next_id);
        if self
            .registrations
            .iter()
            .any(|registration| registration.id == id)
        {
            return Err(ExtensionError::Duplicate(id.0));
        }
        self.registrations.push(Registration {
            id,
            extension,
            enabled: true,
        });
        Ok(id)
    }

    pub fn enable(&mut self, id: RegistrationId) -> Result<(), ExtensionError> {
        self.registration_mut(id)?.enabled = true;
        Ok(())
    }

    pub fn disable(&mut self, id: RegistrationId) -> Result<(), ExtensionError> {
        self.registration_mut(id)?.enabled = false;
        Ok(())
    }

    pub fn is_enabled(&self, id: RegistrationId) -> Result<bool, ExtensionError> {
        Ok(self.registration(id)?.enabled)
    }

    pub fn unregister(&mut self, id: RegistrationId) -> Result<(), ExtensionError> {
        let index = self
            .registrations
            .iter()
            .position(|registration| registration.id == id)
            .ok_or_else(|| ExtensionError::NotFound(id.0.to_string()))?;
        self.registrations.remove(index);
        Ok(())
    }

    pub fn dispatch(
        &self,
        event: &ExtensionEvent,
    ) -> Result<Vec<ExtensionOutcome>, ExtensionError> {
        let mut ordered: Vec<&Registration> = self
            .registrations
            .iter()
            .filter(|registration| registration.enabled)
            .collect();
        ordered.sort_by(|left, right| {
            right
                .extension
                .priority()
                .cmp(&left.extension.priority())
                .then_with(|| left.extension.name().cmp(right.extension.name()))
        });
        let mut outcomes = Vec::new();
        for registration in ordered {
            let outcome = registration.extension.handle(event).map_err(|error| {
                ExtensionError::HandlerFailed(
                    registration.extension.name().to_owned(),
                    error.to_string(),
                )
            })?;
            outcomes.push(outcome.clone());
            if outcome.stop_propagation {
                break;
            }
        }
        Ok(outcomes)
    }

    pub fn names(&self) -> Vec<&str> {
        self.registrations
            .iter()
            .map(|registration| registration.extension.name())
            .collect()
    }

    fn registration(&self, id: RegistrationId) -> Result<&Registration, ExtensionError> {
        self.registrations
            .iter()
            .find(|registration| registration.id == id)
            .ok_or_else(|| ExtensionError::NotFound(id.0.to_string()))
    }

    fn registration_mut(
        &mut self,
        id: RegistrationId,
    ) -> Result<&mut Registration, ExtensionError> {
        self.registrations
            .iter_mut()
            .find(|registration| registration.id == id)
            .ok_or_else(|| ExtensionError::NotFound(id.0.to_string()))
    }
}
