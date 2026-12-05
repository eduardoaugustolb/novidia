//! Live state of the planner and its persistence.

use std::path::Path;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::PlannerError;
use crate::goal::{Goal, validate_goal_hierarchy};
use crate::plan::Plan;
use crate::todo::TodoList;

/// Serializable snapshot of the whole planner.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlannerState {
    /// The task checklist.
    #[serde(default)]
    pub todos: TodoList,
    /// The current plan, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<Plan>,
    /// Every known goal.
    #[serde(default)]
    pub goals: Vec<Goal>,
    /// Identity of the goal the agent is currently pursuing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_goal_id: Option<Uuid>,
}

/// Planner: the live planning state manipulated by the agent tools.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Planner {
    todos: TodoList,
    plan: Option<Plan>,
    goals: Vec<Goal>,
    current_goal_id: Option<Uuid>,
}

impl Planner {
    /// Creates an empty planner.
    pub fn new() -> Self {
        Self::default()
    }

    /// The task checklist.
    pub fn todos(&self) -> &TodoList {
        &self.todos
    }

    /// Mutable access to the task checklist.
    pub fn todos_mut(&mut self) -> &mut TodoList {
        &mut self.todos
    }

    /// The current plan, when there is one.
    pub fn plan(&self) -> Option<&Plan> {
        self.plan.as_ref()
    }

    /// Mutable access to the current plan.
    pub fn plan_mut(&mut self) -> Option<&mut Plan> {
        self.plan.as_mut()
    }

    /// Replaces the current plan.
    pub fn set_plan(&mut self, plan: Plan) {
        self.plan = Some(plan);
    }

    /// Removes the current plan.
    pub fn clear_plan(&mut self) {
        self.plan = None;
    }

    /// Every known goal.
    pub fn goals(&self) -> &[Goal] {
        &self.goals
    }

    /// The goal with the given identity.
    pub fn goal(&self, id: Uuid) -> Result<&Goal, PlannerError> {
        self.goals
            .iter()
            .find(|goal| goal.id == id)
            .ok_or(PlannerError::GoalNotFound(id))
    }

    /// Mutable access to the goal with the given identity.
    pub fn goal_mut(&mut self, id: Uuid) -> Result<&mut Goal, PlannerError> {
        self.goals
            .iter_mut()
            .find(|goal| goal.id == id)
            .ok_or(PlannerError::GoalNotFound(id))
    }

    /// The goal the agent is currently pursuing.
    pub fn current_goal(&self) -> Option<&Goal> {
        let id = self.current_goal_id?;
        self.goals.iter().find(|goal| goal.id == id)
    }

    /// Inserts or replaces a goal and makes it the current one.
    ///
    /// The parent relation is validated against the known goals.
    pub fn set_goal(&mut self, goal: Goal) -> Result<(), PlannerError> {
        validate_goal_hierarchy(&self.goals, goal.id, goal.parent_id)?;
        let id = goal.id;
        match self.goals.iter_mut().find(|known| known.id == id) {
            Some(known) => {
                *known = goal;
            }
            None => self.goals.push(goal),
        }
        self.current_goal_id = Some(id);
        Ok(())
    }

    /// Removes a goal, also detaching it from its parent and children.
    pub fn remove_goal(&mut self, id: Uuid) -> Result<Goal, PlannerError> {
        let position = self
            .goals
            .iter()
            .position(|goal| goal.id == id)
            .ok_or(PlannerError::GoalNotFound(id))?;
        let removed = self.goals.remove(position);
        for goal in &mut self.goals {
            if goal.parent_id == Some(id) {
                goal.parent_id = None;
            }
            goal.subgoal_ids.retain(|child| *child != id);
        }
        if self.current_goal_id == Some(id) {
            self.current_goal_id = None;
        }
        Ok(removed)
    }

    /// Serializable snapshot of the planner.
    pub fn state(&self) -> PlannerState {
        PlannerState {
            todos: self.todos.clone(),
            plan: self.plan.clone(),
            goals: self.goals.clone(),
            current_goal_id: self.current_goal_id,
        }
    }

    /// Builds a planner from a snapshot.
    pub fn from_state(state: PlannerState) -> Self {
        Self {
            todos: state.todos,
            plan: state.plan,
            goals: state.goals,
            current_goal_id: state.current_goal_id,
        }
    }

    /// Encodes the planner as YAML.
    pub fn to_yaml_string(&self) -> Result<String, PlannerError> {
        Ok(serde_yaml::to_string(&self.state())?)
    }

    /// Encodes the planner as JSON.
    pub fn to_json_string(&self) -> Result<String, PlannerError> {
        Ok(serde_json::to_string_pretty(&self.state())?)
    }

    /// Writes the planner as YAML.
    pub fn save_yaml(&self, path: impl AsRef<Path>) -> Result<(), PlannerError> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, self.to_yaml_string()?)?;
        Ok(())
    }

    /// Writes the planner as JSON.
    pub fn save_json(&self, path: impl AsRef<Path>) -> Result<(), PlannerError> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, self.to_json_string()?)?;
        Ok(())
    }

    /// Reads a planner from YAML.
    pub fn load_yaml(path: impl AsRef<Path>) -> Result<Self, PlannerError> {
        let content = std::fs::read_to_string(path.as_ref())?;
        let state: PlannerState = serde_yaml::from_str(&content)?;
        Ok(Self::from_state(state))
    }

    /// Reads a planner from JSON.
    pub fn load_json(path: impl AsRef<Path>) -> Result<Self, PlannerError> {
        let content = std::fs::read_to_string(path.as_ref())?;
        let state: PlannerState = serde_json::from_str(&content)?;
        Ok(Self::from_state(state))
    }
}
