//! Goal: a long-term objective the agent keeps working on.

use std::collections::HashSet;
use std::path::Path;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::PlannerError;

/// Lifecycle state of a goal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalStatus {
    /// The goal is being pursued.
    #[default]
    Active,
    /// The goal is paused on purpose.
    Paused,
    /// The goal cannot progress until an external condition changes.
    Blocked,
    /// The objective was reached.
    Complete,
}

impl std::fmt::Display for GoalStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl GoalStatus {
    /// Stable wire name of the state.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Paused => "paused",
            Self::Blocked => "blocked",
            Self::Complete => "complete",
        }
    }

    /// Whether the state can no longer change.
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Complete)
    }

    /// Whether the state transition is allowed.
    pub fn can_transition_to(self, next: GoalStatus) -> bool {
        use GoalStatus::{Active, Blocked, Complete, Paused};
        match (self, next) {
            (current, target) if current == target => true,
            (Active, Paused | Blocked | Complete) => true,
            (Paused, Active | Blocked | Complete) => true,
            (Blocked, Active | Paused | Complete) => true,
            _ => false,
        }
    }
}

/// One condition that must hold for the goal to be complete.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompletionCriterion {
    /// Stable identity of the criterion.
    pub id: Uuid,
    /// Description of the condition.
    pub description: String,
    /// Whether the condition is already satisfied.
    pub met: bool,
    /// Verification recorded by the agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<String>,
    /// Timestamp of the moment the condition was satisfied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub met_at: Option<DateTime<Utc>>,
}

impl CompletionCriterion {
    /// Creates an unmet criterion.
    pub fn new(description: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4(),
            description: description.into(),
            met: false,
            evidence: None,
            met_at: None,
        }
    }
}

/// A measurable indicator of the goal.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GoalMetric {
    /// Name of the metric.
    pub name: String,
    /// Value that means the metric was reached.
    pub target: f64,
    /// Current value of the metric.
    pub current: f64,
    /// Optional unit shown to the user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
}

impl GoalMetric {
    /// Creates a metric with a zero current value.
    pub fn new(name: impl Into<String>, target: f64) -> Self {
        Self {
            name: name.into(),
            target,
            current: 0.0,
            unit: None,
        }
    }

    /// Whether the metric reached its target.
    pub fn is_met(&self) -> bool {
        if self.target <= 0.0 {
            return self.current >= self.target;
        }
        self.current >= self.target
    }

    /// Progress of the metric, in the `0..=100` range.
    pub fn percentage(&self) -> f64 {
        if self.target <= 0.0 {
            return if self.current >= self.target {
                100.0
            } else {
                0.0
            };
        }
        ((self.current / self.target).clamp(0.0, 1.0) * 10_000.0).round() / 100.0
    }
}

/// A long-term objective.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Goal {
    /// Stable identity of the goal.
    pub id: Uuid,
    /// Objective the agent pursues.
    pub objective: String,
    /// Conditions that define completion.
    #[serde(default)]
    pub criteria: Vec<CompletionCriterion>,
    /// Measurable indicators of the objective.
    #[serde(default)]
    pub metrics: Vec<GoalMetric>,
    /// Lifecycle state.
    pub status: GoalStatus,
    /// Progress of the objective, in the `0..=100` range.
    pub progress: f64,
    /// Optional deadline.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline: Option<DateTime<Utc>>,
    /// Reason of the blocked state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_reason: Option<String>,
    /// Parent goal, when this goal is a sub-goal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<Uuid>,
    /// Identities of the sub-goals of this goal.
    #[serde(default)]
    pub subgoal_ids: Vec<Uuid>,
    /// Number of revisions applied to the goal.
    pub revision: u64,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Timestamp of the last mutation.
    pub updated_at: DateTime<Utc>,
}

impl Goal {
    /// Creates an active goal with the given objective.
    pub fn new(objective: impl Into<String>) -> Result<Self, PlannerError> {
        let objective = objective.into();
        if objective.trim().is_empty() {
            return Err(PlannerError::EmptyObjective);
        }
        let now = Utc::now();
        Ok(Self {
            id: Uuid::new_v4(),
            objective,
            criteria: Vec::new(),
            metrics: Vec::new(),
            status: GoalStatus::Active,
            progress: 0.0,
            deadline: None,
            blocked_reason: None,
            parent_id: None,
            subgoal_ids: Vec::new(),
            revision: 0,
            created_at: now,
            updated_at: now,
        })
    }

    /// Appends a completion criterion.
    pub fn add_criterion(
        &mut self,
        description: impl Into<String>,
    ) -> Result<CompletionCriterion, PlannerError> {
        let description = description.into();
        if description.trim().is_empty() {
            return Err(PlannerError::EmptyObjective);
        }
        let criterion = CompletionCriterion::new(description);
        self.criteria.push(criterion.clone());
        self.touch();
        Ok(criterion)
    }

    /// Marks a criterion as satisfied.
    pub fn meet_criterion(&mut self, id: Uuid) -> Result<(), PlannerError> {
        let criterion = self
            .criteria
            .iter_mut()
            .find(|criterion| criterion.id == id)
            .ok_or(PlannerError::GoalNotFound(id))?;
        criterion.met = true;
        criterion.met_at = Some(Utc::now());
        self.revision += 1;
        self.touch();
        Ok(())
    }

    /// Adds a metric.
    pub fn add_metric(
        &mut self,
        name: impl Into<String>,
        target: f64,
        current: f64,
        unit: Option<String>,
    ) -> Result<(), PlannerError> {
        let name = name.into();
        if name.trim().is_empty() {
            return Err(PlannerError::EmptyObjective);
        }
        self.metrics.push(GoalMetric {
            name,
            target,
            current,
            unit,
        });
        self.revision += 1;
        self.touch();
        Ok(())
    }

    /// Updates the current value of a metric.
    pub fn update_metric(&mut self, name: &str, current: f64) -> Result<(), PlannerError> {
        let metric = self
            .metrics
            .iter_mut()
            .find(|metric| metric.name == name)
            .ok_or_else(|| PlannerError::InvalidArguments {
                tool: "set_goal".to_owned(),
                reason: format!("métrica desconhecida: {name}"),
            })?;
        metric.current = current;
        self.revision += 1;
        self.touch();
        Ok(())
    }

    /// Changes the lifecycle state, enforcing the allowed transitions.
    pub fn set_status(
        &mut self,
        status: GoalStatus,
        blocked_reason: Option<String>,
    ) -> Result<(), PlannerError> {
        if !self.status.can_transition_to(status) {
            return Err(PlannerError::InvalidGoalTransition {
                from: self.status,
                to: status,
            });
        }
        if status == GoalStatus::Complete && !self.is_satisfied() {
            return Err(PlannerError::InvalidArguments {
                tool: "set_goal".to_owned(),
                reason: "a meta tem critérios ou métricas pendentes".to_owned(),
            });
        }
        if status == GoalStatus::Blocked {
            let reason = blocked_reason.ok_or_else(|| PlannerError::InvalidArguments {
                tool: "set_goal".to_owned(),
                reason: "meta bloqueada exige um motivo".to_owned(),
            })?;
            if reason.trim().is_empty() {
                return Err(PlannerError::InvalidArguments {
                    tool: "set_goal".to_owned(),
                    reason: "meta bloqueada exige um motivo não vazio".to_owned(),
                });
            }
            self.blocked_reason = Some(reason);
        } else {
            self.blocked_reason = None;
        }
        self.status = status;
        if status == GoalStatus::Complete {
            self.progress = 100.0;
        }
        self.revision += 1;
        self.touch();
        Ok(())
    }

    /// Sets the explicit progress, rejecting values outside `0..=100`.
    pub fn set_progress(&mut self, progress: f64) -> Result<(), PlannerError> {
        if !(0.0..=100.0).contains(&progress) {
            return Err(PlannerError::InvalidProgress(progress));
        }
        self.progress = ((progress * 100.0).round()) / 100.0;
        self.revision += 1;
        self.touch();
        Ok(())
    }

    /// Recomputes the progress from the criteria and the metrics.
    pub fn recalculate_progress(&mut self) -> f64 {
        let mut total = 0.0;
        let mut reached = 0.0;
        if !self.criteria.is_empty() {
            for criterion in &self.criteria {
                total += 1.0;
                if criterion.met {
                    reached += 1.0;
                }
            }
        }
        for metric in &self.metrics {
            total += 1.0;
            reached += metric.percentage() / 100.0;
        }
        let computed = if total > 0.0 {
            (reached / total).clamp(0.0, 1.0) * 100.0
        } else {
            self.progress
        };
        self.progress = (computed * 100.0).round() / 100.0;
        self.revision += 1;
        self.touch();
        self.progress
    }

    /// Whether every criterion is satisfied and every metric reached its target.
    pub fn is_satisfied(&self) -> bool {
        self.criteria.iter().all(|criterion| criterion.met)
            && self.metrics.iter().all(GoalMetric::is_met)
    }

    /// Encodes the goal as YAML.
    pub fn to_yaml_string(&self) -> Result<String, PlannerError> {
        Ok(serde_yaml::to_string(self)?)
    }

    /// Encodes the goal as JSON.
    pub fn to_json_string(&self) -> Result<String, PlannerError> {
        Ok(serde_json::to_string_pretty(self)?)
    }

    /// Writes the goal as YAML.
    pub fn save_yaml(&self, path: impl AsRef<Path>) -> Result<(), PlannerError> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, self.to_yaml_string()?)?;
        Ok(())
    }

    /// Writes the goal as JSON.
    pub fn save_json(&self, path: impl AsRef<Path>) -> Result<(), PlannerError> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, self.to_json_string()?)?;
        Ok(())
    }

    /// Reads a goal from YAML.
    pub fn load_yaml(path: impl AsRef<Path>) -> Result<Self, PlannerError> {
        let content = std::fs::read_to_string(path.as_ref())?;
        Ok(serde_yaml::from_str(&content)?)
    }

    /// Reads a goal from JSON.
    pub fn load_json(path: impl AsRef<Path>) -> Result<Self, PlannerError> {
        let content = std::fs::read_to_string(path.as_ref())?;
        Ok(serde_json::from_str(&content)?)
    }

    fn touch(&mut self) {
        self.updated_at = Utc::now();
    }
}

/// Rejects a parent assignment that would create a cycle in the goal tree.
///
/// The check walks the ancestors of `parent` inside `goals`.
pub fn validate_goal_hierarchy(
    goals: &[Goal],
    goal_id: Uuid,
    parent_id: Option<Uuid>,
) -> Result<(), PlannerError> {
    let Some(parent_id) = parent_id else {
        return Ok(());
    };
    if parent_id == goal_id {
        return Err(PlannerError::CyclicGoalHierarchy(goal_id));
    }
    if !goals.iter().any(|goal| goal.id == parent_id) {
        return Err(PlannerError::GoalNotFound(parent_id));
    }

    let mut visited = HashSet::new();
    let mut current = Some(parent_id);
    while let Some(id) = current {
        if id == goal_id {
            return Err(PlannerError::CyclicGoalHierarchy(goal_id));
        }
        if !visited.insert(id) {
            break;
        }
        current = goals
            .iter()
            .find(|goal| goal.id == id)
            .and_then(|goal| goal.parent_id);
    }
    Ok(())
}
