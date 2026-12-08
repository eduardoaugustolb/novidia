//! Plan: an ordered sequence of steps with dependencies, notes and revisions.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::PlannerError;
use crate::todo::{TodoItem, TodoList, TodoStatus};

/// One step of a plan.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlanStep {
    /// Stable identity of the step.
    pub id: Uuid,
    /// Short imperative line describing the step.
    pub title: String,
    /// Optional longer description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Lifecycle state of the step.
    pub status: TodoStatus,
    /// Steps that must be finished before this one can start.
    #[serde(default)]
    pub dependencies: Vec<Uuid>,
    /// Notes attached to the step.
    #[serde(default)]
    pub notes: Vec<String>,
    /// Number of revisions applied to the step.
    pub revision: u32,
}

impl PlanStep {
    /// Creates a pending step with the given title.
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4(),
            title: title.into(),
            description: None,
            status: TodoStatus::Pending,
            dependencies: Vec::new(),
            notes: Vec::new(),
            revision: 0,
        }
    }
}

/// One recorded revision of a plan.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlanRevision {
    /// Sequential revision number, starting at one.
    pub number: u32,
    /// Description of what changed.
    pub note: String,
    /// Timestamp of the revision.
    pub created_at: DateTime<Utc>,
}

/// An ordered plan.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    /// Stable identity of the plan.
    pub id: Uuid,
    /// Title of the plan.
    pub title: String,
    /// Steps in execution order.
    #[serde(default)]
    pub steps: Vec<PlanStep>,
    /// Notes attached to the plan itself.
    #[serde(default)]
    pub notes: Vec<String>,
    /// Recorded revisions, oldest first.
    #[serde(default)]
    pub revisions: Vec<PlanRevision>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Timestamp of the last mutation.
    pub updated_at: DateTime<Utc>,
}

impl Plan {
    /// Creates an empty plan with the given title.
    pub fn new(title: impl Into<String>) -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4(),
            title: title.into(),
            steps: Vec::new(),
            notes: Vec::new(),
            revisions: Vec::new(),
            created_at: now,
            updated_at: now,
        }
    }

    /// Appends a step, validating the title and the dependencies.
    ///
    /// Dependencies refer to steps already present in the plan.
    pub fn add_step(
        &mut self,
        title: impl Into<String>,
        description: Option<String>,
        dependencies: Vec<Uuid>,
    ) -> Result<PlanStep, PlannerError> {
        let title = title.into();
        if title.trim().is_empty() {
            return Err(PlannerError::EmptyTitle);
        }
        for dependency in &dependencies {
            if !self.steps.iter().any(|step| step.id == *dependency) {
                return Err(PlannerError::UnknownDependency {
                    item: Uuid::nil(),
                    dependency: *dependency,
                });
            }
        }

        let mut step = PlanStep::new(title);
        step.description = description;
        step.dependencies = dependencies;
        self.steps.push(step.clone());
        self.touch();
        Ok(step)
    }

    /// Returns the step with the given identity.
    pub fn step(&self, id: Uuid) -> Result<&PlanStep, PlannerError> {
        self.steps
            .iter()
            .find(|step| step.id == id)
            .ok_or(PlannerError::PlanStepNotFound(id))
    }

    /// Returns the mutable step with the given identity.
    pub fn step_mut(&mut self, id: Uuid) -> Result<&mut PlanStep, PlannerError> {
        self.steps
            .iter_mut()
            .find(|step| step.id == id)
            .ok_or(PlannerError::PlanStepNotFound(id))
    }

    /// Changes the state of a step, enforcing the todo lifecycle rules.
    pub fn set_step_status(
        &mut self,
        id: Uuid,
        status: TodoStatus,
    ) -> Result<PlanStep, PlannerError> {
        let step = self.step_mut(id)?;
        if !step.status.can_transition_to(status) {
            return Err(PlannerError::InvalidTransition {
                from: step.status,
                to: status,
            });
        }
        step.status = status;
        step.revision += 1;
        step.notes
            .push(format!("estado alterado para {}", status.as_str()));
        let updated = step.clone();
        self.touch();
        Ok(updated)
    }

    /// Adds a dependency between two steps, rejecting unknown steps and cycles.
    pub fn add_step_dependency(&mut self, id: Uuid, dependency: Uuid) -> Result<(), PlannerError> {
        if id == dependency {
            return Err(PlannerError::CyclicDependency(id));
        }
        self.step(id)?;
        self.step(dependency)?;
        if self.step(id)?.dependencies.contains(&dependency) {
            return Ok(());
        }
        if self.reaches(dependency, id) {
            return Err(PlannerError::CyclicDependency(id));
        }
        let step = self.step_mut(id)?;
        step.dependencies.push(dependency);
        step.revision += 1;
        self.touch();
        Ok(())
    }

    /// Removes a dependency edge between two steps.
    pub fn remove_step_dependency(
        &mut self,
        id: Uuid,
        dependency: Uuid,
    ) -> Result<(), PlannerError> {
        let step = self.step_mut(id)?;
        step.dependencies.retain(|current| *current != dependency);
        step.revision += 1;
        self.touch();
        Ok(())
    }

    /// Appends a note to a step.
    pub fn add_step_note(&mut self, id: Uuid, note: impl Into<String>) -> Result<(), PlannerError> {
        let step = self.step_mut(id)?;
        step.notes.push(note.into());
        step.revision += 1;
        self.touch();
        Ok(())
    }

    /// Appends a note to the plan.
    pub fn add_note(&mut self, note: impl Into<String>) {
        self.notes.push(note.into());
        self.touch();
    }

    /// Records a revision of the plan and returns it.
    pub fn revise(&mut self, note: impl Into<String>) -> PlanRevision {
        let number = self.revisions.len() as u32 + 1;
        let revision = PlanRevision {
            number,
            note: note.into(),
            created_at: Utc::now(),
        };
        self.revisions.push(revision.clone());
        self.touch();
        revision
    }

    /// Reorders the steps; the given identities must cover every step exactly once.
    pub fn reorder_steps(&mut self, order: &[Uuid]) -> Result<(), PlannerError> {
        if order.len() != self.steps.len() {
            return Err(PlannerError::IncompleteReorder);
        }
        let mut seen = HashSet::new();
        for id in order {
            if !seen.insert(*id) {
                return Err(PlannerError::DuplicateItem(*id));
            }
            if !self.steps.iter().any(|step| step.id == *id) {
                return Err(PlannerError::PlanStepNotFound(*id));
            }
        }
        let mut by_id: HashMap<Uuid, PlanStep> = HashMap::new();
        for step in self.steps.drain(..) {
            by_id.insert(step.id, step);
        }
        let mut reordered = Vec::with_capacity(order.len());
        for id in order {
            let step = by_id
                .remove(id)
                .ok_or(PlannerError::PlanStepNotFound(*id))?;
            reordered.push(step);
        }
        self.steps = reordered;
        self.touch();
        Ok(())
    }

    /// Percentage of finished steps.
    pub fn percentage(&self) -> f64 {
        if self.steps.is_empty() {
            return 0.0;
        }
        let done = self
            .steps
            .iter()
            .filter(|step| step.status == TodoStatus::Done)
            .count();
        ((done as f64 / self.steps.len() as f64) * 10_000.0).round() / 100.0
    }

    /// Converts the plan into an equivalent todo list.
    pub fn to_todo_list(&self) -> TodoList {
        TodoList::from_plan(self)
    }

    /// Builds a plan from a todo list, preserving order, states and dependencies.
    pub fn from_todo_list(list: &TodoList) -> Self {
        let mut plan = Self::new("Plano");
        let mut mapping = HashMap::new();
        for item in &list.items {
            let mut step = PlanStep::new(item.title.clone());
            step.description = item.description.clone();
            step.status = item.status;
            mapping.insert(item.id, step.id);
            plan.steps.push(step);
        }
        for (index, item) in list.items.iter().enumerate() {
            plan.steps[index].dependencies = item
                .dependencies
                .iter()
                .filter_map(|dependency| mapping.get(dependency).copied())
                .collect();
        }
        plan.updated_at = Utc::now();
        plan
    }

    /// Encodes the plan as YAML.
    pub fn to_yaml_string(&self) -> Result<String, PlannerError> {
        Ok(serde_yaml::to_string(self)?)
    }

    /// Encodes the plan as JSON.
    pub fn to_json_string(&self) -> Result<String, PlannerError> {
        Ok(serde_json::to_string_pretty(self)?)
    }

    /// Writes the plan as YAML.
    pub fn save_yaml(&self, path: impl AsRef<Path>) -> Result<(), PlannerError> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, self.to_yaml_string()?)?;
        Ok(())
    }

    /// Writes the plan as JSON.
    pub fn save_json(&self, path: impl AsRef<Path>) -> Result<(), PlannerError> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, self.to_json_string()?)?;
        Ok(())
    }

    /// Reads a plan from YAML.
    pub fn load_yaml(path: impl AsRef<Path>) -> Result<Self, PlannerError> {
        let content = std::fs::read_to_string(path.as_ref())?;
        Ok(serde_yaml::from_str(&content)?)
    }

    /// Reads a plan from JSON.
    pub fn load_json(path: impl AsRef<Path>) -> Result<Self, PlannerError> {
        let content = std::fs::read_to_string(path.as_ref())?;
        Ok(serde_json::from_str(&content)?)
    }

    /// Whether `from` reaches `target` by following dependency edges.
    fn reaches(&self, from: Uuid, target: Uuid) -> bool {
        let mut visited = HashSet::new();
        let mut stack = vec![from];
        while let Some(current) = stack.pop() {
            if current == target {
                return true;
            }
            if !visited.insert(current) {
                continue;
            }
            if let Ok(step) = self.step(current) {
                stack.extend(step.dependencies.iter().copied());
            }
        }
        false
    }

    fn touch(&mut self) {
        self.updated_at = Utc::now();
    }
}

/// Converts a single todo item into a plan step, without dependencies.
pub fn todo_item_to_step(item: &TodoItem) -> PlanStep {
    let mut step = PlanStep::new(item.title.clone());
    step.description = item.description.clone();
    step.status = item.status;
    step
}
