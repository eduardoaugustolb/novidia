//! Todo list: the checklist an agent maintains while it works.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::PlannerError;

/// Lifecycle state of a todo item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TodoStatus {
    /// Not started yet.
    #[default]
    Pending,
    /// Currently being worked on.
    InProgress,
    /// Waiting for an external condition.
    Blocked,
    /// Finished successfully.
    Done,
    /// Abandoned; terminal.
    Cancelled,
}

impl std::fmt::Display for TodoStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl TodoStatus {
    /// Stable wire name of the state.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::InProgress => "in_progress",
            Self::Blocked => "blocked",
            Self::Done => "done",
            Self::Cancelled => "cancelled",
        }
    }

    /// Whether the state can no longer change.
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Cancelled)
    }

    /// Whether the state transition is allowed by the lifecycle.
    ///
    /// `done` may be reopened as `in_progress`; `cancelled` is terminal.
    pub fn can_transition_to(self, next: TodoStatus) -> bool {
        use TodoStatus::{Blocked, Cancelled, Done, InProgress, Pending};
        match (self, next) {
            (current, target) if current == target => true,
            (Pending, InProgress | Blocked | Cancelled) => true,
            (InProgress, Pending | Blocked | Done | Cancelled) => true,
            (Blocked, Pending | InProgress | Cancelled) => true,
            (Done, InProgress) => true,
            _ => false,
        }
    }
}

/// Relative importance of a todo item.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Priority {
    /// Can be done later.
    Low,
    /// Default importance.
    #[default]
    Normal,
    /// Should be done before normal items.
    High,
    /// Blocks everything else.
    Critical,
}

impl Priority {
    /// Stable wire name of the priority.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Normal => "normal",
            Self::High => "high",
            Self::Critical => "critical",
        }
    }
}

/// One task of the checklist.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TodoItem {
    /// Stable identity of the item.
    pub id: Uuid,
    /// Short imperative line describing the task.
    pub title: String,
    /// Optional longer description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Lifecycle state.
    pub status: TodoStatus,
    /// Relative importance.
    pub priority: Priority,
    /// Items that must be finished before this one can start.
    #[serde(default)]
    pub dependencies: Vec<Uuid>,
    /// Free-form labels.
    #[serde(default)]
    pub tags: Vec<String>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Timestamp of the last mutation.
    pub updated_at: DateTime<Utc>,
    /// Timestamp of the transition to `done`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<DateTime<Utc>>,
    /// Outcome recorded when the item was finished.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<String>,
}

impl TodoItem {
    /// Creates a pending item with the given title.
    pub fn new(title: impl Into<String>) -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4(),
            title: title.into(),
            description: None,
            status: TodoStatus::Pending,
            priority: Priority::default(),
            dependencies: Vec::new(),
            tags: Vec::new(),
            created_at: now,
            updated_at: now,
            completed_at: None,
            result: None,
        }
    }

    /// Whether the item depends, directly or transitively, on `other`.
    pub fn depends_on(&self, other: Uuid) -> bool {
        self.dependencies.contains(&other)
    }
}

/// Fields that can be changed on an existing item.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TodoPatch {
    /// New title.
    pub title: Option<String>,
    /// New description.
    pub description: Option<String>,
    /// New state.
    pub status: Option<TodoStatus>,
    /// New priority.
    pub priority: Option<Priority>,
    /// Replacement tag list.
    pub tags: Option<Vec<String>>,
    /// Recorded outcome.
    pub result: Option<String>,
}

/// Aggregated progress of a list.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TodoProgress {
    /// Number of items.
    pub total: usize,
    /// Items waiting to start.
    pub pending: usize,
    /// Items being worked on.
    pub in_progress: usize,
    /// Items waiting for an external condition.
    pub blocked: usize,
    /// Items finished successfully.
    pub done: usize,
    /// Items abandoned.
    pub cancelled: usize,
    /// Percentage of finished items, in the `0..=100` range.
    pub percentage: f64,
}

/// An ordered checklist of tasks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TodoList {
    /// Items in presentation order.
    #[serde(default)]
    pub items: Vec<TodoItem>,
    /// Timestamp of the last mutation.
    pub updated_at: DateTime<Utc>,
}

impl Default for TodoList {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            updated_at: Utc::now(),
        }
    }
}

impl TodoList {
    /// Creates an empty list.
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends a new item and returns a copy of it.
    ///
    /// The title must not be empty and every dependency must refer to an
    /// existing item.
    pub fn create(
        &mut self,
        title: impl Into<String>,
        description: Option<String>,
        priority: Priority,
        dependencies: Vec<Uuid>,
        tags: Vec<String>,
    ) -> Result<TodoItem, PlannerError> {
        let title = title.into();
        if title.trim().is_empty() {
            return Err(PlannerError::EmptyTitle);
        }
        for dependency in &dependencies {
            if !self.items.iter().any(|item| item.id == *dependency) {
                return Err(PlannerError::UnknownDependency {
                    item: Uuid::nil(),
                    dependency: *dependency,
                });
            }
        }

        let mut item = TodoItem::new(title);
        item.description = description;
        item.priority = priority;
        item.dependencies = dependencies;
        item.tags = tags;
        self.items.push(item.clone());
        self.touch();
        Ok(item)
    }

    /// Returns the item with the given identity.
    pub fn get(&self, id: Uuid) -> Result<&TodoItem, PlannerError> {
        self.items
            .iter()
            .find(|item| item.id == id)
            .ok_or(PlannerError::TodoNotFound(id))
    }

    /// Returns the mutable item with the given identity.
    pub fn get_mut(&mut self, id: Uuid) -> Result<&mut TodoItem, PlannerError> {
        self.items
            .iter_mut()
            .find(|item| item.id == id)
            .ok_or(PlannerError::TodoNotFound(id))
    }

    /// Changes the state of an item, enforcing the lifecycle rules.
    pub fn update_status(
        &mut self,
        id: Uuid,
        status: TodoStatus,
    ) -> Result<TodoItem, PlannerError> {
        let item = self.get_mut(id)?;
        if !item.status.can_transition_to(status) {
            return Err(PlannerError::InvalidTransition {
                from: item.status,
                to: status,
            });
        }
        let now = Utc::now();
        if status == TodoStatus::Done {
            item.completed_at = Some(now);
        } else {
            item.completed_at = None;
        }
        item.status = status;
        item.updated_at = now;
        let updated = item.clone();
        self.touch();
        Ok(updated)
    }

    /// Applies a partial change to an item.
    pub fn update(&mut self, id: Uuid, patch: TodoPatch) -> Result<TodoItem, PlannerError> {
        if let Some(title) = &patch.title {
            if title.trim().is_empty() {
                return Err(PlannerError::EmptyTitle);
            }
        }
        if let Some(status) = patch.status {
            self.update_status(id, status)?;
        }
        let item = self.get_mut(id)?;
        if let Some(title) = patch.title {
            item.title = title;
        }
        if let Some(description) = patch.description {
            item.description = Some(description);
        }
        if let Some(priority) = patch.priority {
            item.priority = priority;
        }
        if let Some(tags) = patch.tags {
            item.tags = tags;
        }
        if let Some(result) = patch.result {
            item.result = Some(result);
        }
        item.updated_at = Utc::now();
        let updated = item.clone();
        self.touch();
        Ok(updated)
    }

    /// Adds a dependency, rejecting unknown items and cycles.
    pub fn add_dependency(&mut self, id: Uuid, dependency: Uuid) -> Result<(), PlannerError> {
        if id == dependency {
            return Err(PlannerError::CyclicDependency(id));
        }
        if !self.items.iter().any(|item| item.id == dependency) {
            return Err(PlannerError::UnknownDependency {
                item: id,
                dependency,
            });
        }
        if self.get(id)?.dependencies.contains(&dependency) {
            return Ok(());
        }
        if self.reaches(dependency, id) {
            return Err(PlannerError::CyclicDependency(id));
        }
        let item = self.get_mut(id)?;
        item.dependencies.push(dependency);
        item.updated_at = Utc::now();
        self.touch();
        Ok(())
    }

    /// Removes a dependency edge.
    pub fn remove_dependency(&mut self, id: Uuid, dependency: Uuid) -> Result<(), PlannerError> {
        let item = self.get_mut(id)?;
        item.dependencies.retain(|current| *current != dependency);
        item.updated_at = Utc::now();
        self.touch();
        Ok(())
    }

    /// Reorders the list; the given identities must cover every item exactly once.
    pub fn reorder(&mut self, order: &[Uuid]) -> Result<(), PlannerError> {
        if order.len() != self.items.len() {
            return Err(PlannerError::IncompleteReorder);
        }
        let mut seen = HashSet::new();
        for id in order {
            if !seen.insert(*id) {
                return Err(PlannerError::DuplicateItem(*id));
            }
            if !self.items.iter().any(|item| item.id == *id) {
                return Err(PlannerError::TodoNotFound(*id));
            }
        }
        let mut by_id: HashMap<Uuid, TodoItem> = HashMap::new();
        for item in self.items.drain(..) {
            by_id.insert(item.id, item);
        }
        let mut reordered = Vec::with_capacity(order.len());
        for id in order {
            let item = by_id.remove(id).ok_or(PlannerError::TodoNotFound(*id))?;
            reordered.push(item);
        }
        self.items = reordered;
        self.touch();
        Ok(())
    }

    /// Moves an item to the given position.
    pub fn move_item(&mut self, id: Uuid, index: usize) -> Result<(), PlannerError> {
        let position = self
            .items
            .iter()
            .position(|item| item.id == id)
            .ok_or(PlannerError::TodoNotFound(id))?;
        if index >= self.items.len() {
            return Err(PlannerError::IncompleteReorder);
        }
        let item = self.items.remove(position);
        self.items.insert(index, item);
        self.touch();
        Ok(())
    }

    /// Removes an item and every dependency edge pointing to it.
    pub fn remove(&mut self, id: Uuid) -> Result<TodoItem, PlannerError> {
        let position = self
            .items
            .iter()
            .position(|item| item.id == id)
            .ok_or(PlannerError::TodoNotFound(id))?;
        let removed = self.items.remove(position);
        for item in &mut self.items {
            item.dependencies.retain(|dependency| *dependency != id);
        }
        self.touch();
        Ok(removed)
    }

    /// Items in presentation order.
    pub fn items(&self) -> &[TodoItem] {
        &self.items
    }

    /// Number of items.
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Whether the list has no items.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Aggregated progress of the list.
    pub fn progress(&self) -> TodoProgress {
        let mut progress = TodoProgress {
            total: self.items.len(),
            pending: 0,
            in_progress: 0,
            blocked: 0,
            done: 0,
            cancelled: 0,
            percentage: 0.0,
        };
        for item in &self.items {
            match item.status {
                TodoStatus::Pending => progress.pending += 1,
                TodoStatus::InProgress => progress.in_progress += 1,
                TodoStatus::Blocked => progress.blocked += 1,
                TodoStatus::Done => progress.done += 1,
                TodoStatus::Cancelled => progress.cancelled += 1,
            }
        }
        if progress.total > 0 {
            progress.percentage =
                ((progress.done as f64 / progress.total as f64) * 10_000.0).round() / 100.0;
        }
        progress
    }

    /// Percentage of finished items.
    pub fn percentage(&self) -> f64 {
        self.progress().percentage
    }

    /// Encodes the list as YAML.
    pub fn to_yaml_string(&self) -> Result<String, PlannerError> {
        Ok(serde_yaml::to_string(self)?)
    }

    /// Encodes the list as JSON.
    pub fn to_json_string(&self) -> Result<String, PlannerError> {
        Ok(serde_json::to_string_pretty(self)?)
    }

    /// Writes the list as YAML.
    pub fn save_yaml(&self, path: impl AsRef<Path>) -> Result<(), PlannerError> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, self.to_yaml_string()?)?;
        Ok(())
    }

    /// Writes the list as JSON.
    pub fn save_json(&self, path: impl AsRef<Path>) -> Result<(), PlannerError> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, self.to_json_string()?)?;
        Ok(())
    }

    /// Reads a list from YAML.
    pub fn load_yaml(path: impl AsRef<Path>) -> Result<Self, PlannerError> {
        let content = std::fs::read_to_string(path.as_ref())?;
        Ok(serde_yaml::from_str(&content)?)
    }

    /// Reads a list from JSON.
    pub fn load_json(path: impl AsRef<Path>) -> Result<Self, PlannerError> {
        let content = std::fs::read_to_string(path.as_ref())?;
        Ok(serde_json::from_str(&content)?)
    }

    /// Builds a list from a plan, keeping order, states and dependencies.
    pub fn from_plan(plan: &crate::plan::Plan) -> Self {
        let mut list = Self::new();
        let mut mapping = HashMap::new();
        for step in &plan.steps {
            let mut item = TodoItem::new(step.title.clone());
            item.description = step.description.clone();
            item.status = step.status;
            mapping.insert(step.id, item.id);
            list.items.push(item);
        }
        for (index, step) in plan.steps.iter().enumerate() {
            list.items[index].dependencies = step
                .dependencies
                .iter()
                .filter_map(|dependency| mapping.get(dependency).copied())
                .collect();
        }
        list.updated_at = Utc::now();
        list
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
            if let Ok(item) = self.get(current) {
                stack.extend(item.dependencies.iter().copied());
            }
        }
        false
    }

    fn touch(&mut self) {
        self.updated_at = Utc::now();
    }
}
