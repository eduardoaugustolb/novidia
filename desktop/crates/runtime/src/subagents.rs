use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use novidia_host::HostError;
use novidia_subagent::SubagentManager;
use serde_json::{Value, json};
use uuid::Uuid;

struct TurnSubagents {
    id: Uuid,
    manager: SubagentManager,
}

#[derive(Clone, Default)]
pub(crate) struct SessionSubagents(Arc<Mutex<HashMap<String, Vec<TurnSubagents>>>>);

impl SessionSubagents {
    pub(crate) fn register(&self, session_id: &str, manager: SubagentManager) {
        if let Ok(mut sessions) = self.0.lock() {
            let turns = sessions.entry(session_id.to_owned()).or_default();
            turns.retain(|turn| !turn.manager.list_children(session_id).is_empty());
            turns.push(TurnSubagents {
                id: Uuid::new_v4(),
                manager,
            });
        }
    }

    pub(crate) fn forget(&self, session_id: &str) {
        if let Ok(mut sessions) = self.0.lock() {
            sessions.remove(session_id);
        }
    }

    pub(crate) fn list(&self, session_id: &str) -> Result<Value, HostError> {
        let sessions = self
            .0
            .lock()
            .map_err(|error| HostError::Internal(error.to_string()))?;
        let children: Vec<_> = sessions
            .get(session_id)
            .into_iter()
            .flatten()
            .flat_map(|turn| {
                turn.manager
                    .list_children(session_id)
                    .into_iter()
                    .map(|child| {
                        json!({
                            "id": format!("{}:{}", turn.id, child.id),
                            "name": child.name,
                            "label": child.label,
                            "status": child.status,
                        })
                    })
            })
            .collect();
        Ok(json!(children))
    }

    fn resolve(&self, session_id: &str, id: &str) -> Result<(SubagentManager, String), HostError> {
        let (turn_id, child_id) = id
            .split_once(':')
            .and_then(|(turn, child)| Some((Uuid::parse_str(turn).ok()?, child)))
            .ok_or_else(|| HostError::NotFound(id.to_owned()))?;
        let sessions = self
            .0
            .lock()
            .map_err(|error| HostError::Internal(error.to_string()))?;
        let turn = sessions
            .get(session_id)
            .into_iter()
            .flatten()
            .find(|turn| turn.id == turn_id)
            .ok_or_else(|| HostError::NotFound(id.to_owned()))?;
        if !turn
            .manager
            .list_children(session_id)
            .iter()
            .any(|child| child.id == child_id)
        {
            return Err(HostError::NotFound(id.to_owned()));
        }
        Ok((turn.manager.clone(), child_id.to_owned()))
    }

    pub(crate) fn activity(&self, session_id: &str, id: &str) -> Result<Value, HostError> {
        let (manager, child_id) = self.resolve(session_id, id)?;
        let child = manager
            .child(&child_id)
            .ok_or_else(|| HostError::NotFound(id.to_owned()))?;
        let activity = manager
            .activity(&child_id)
            .map_err(|error| HostError::Internal(error.to_string()))?;
        Ok(json!({ "status": child.status, "activity": activity }))
    }

    pub(crate) async fn interrupt(&self, session_id: &str, id: &str) -> Result<(), HostError> {
        let (manager, child_id) = self.resolve(session_id, id)?;
        manager
            .interrupt(&child_id)
            .await
            .map_err(|error| HostError::Internal(error.to_string()))
    }
}
