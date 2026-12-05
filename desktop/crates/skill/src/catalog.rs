use std::collections::BTreeMap;

use crate::model::Skill;

/// Summary of a skill, without the Markdown body.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SkillSummary {
    /// Kebab-case identifier.
    pub name: String,
    /// Short routing description.
    pub description: String,
    /// Routing tags.
    pub tags: Vec<String>,
    /// Absolute or caller-supplied source path.
    pub path: std::path::PathBuf,
}

impl From<&Skill> for SkillSummary {
    fn from(skill: &Skill) -> Self {
        Self {
            name: skill.name.clone(),
            description: skill.description.clone(),
            tags: skill.tags.clone(),
            path: skill.path.clone(),
        }
    }
}

/// Ordered catalog of skills, keyed by unique name.
#[derive(Clone, Debug, Default)]
pub struct SkillCatalog {
    skills: BTreeMap<String, Skill>,
}

impl SkillCatalog {
    /// Builds an empty catalog.
    pub fn new() -> Self {
        Self::default()
    }

    /// Builds a catalog from skills in precedence order. Later entries replace
    /// earlier entries with the same name, so callers control shadowing.
    pub fn from_skills<I>(skills: I) -> Self
    where
        I: IntoIterator<Item = Skill>,
    {
        let mut catalog = Self::new();
        for skill in skills {
            catalog.insert(skill);
        }
        catalog
    }

    /// Inserts or replaces a skill.
    pub fn insert(&mut self, skill: Skill) -> Option<Skill> {
        self.skills.insert(skill.name.clone(), skill)
    }

    /// Removes a skill by name, returning the removed entry.
    pub fn remove(&mut self, name: &str) -> Option<Skill> {
        self.skills.remove(name)
    }

    /// Removes the skill loaded from `path`, returning it when present.
    pub fn remove_path(&mut self, path: &std::path::Path) -> Option<Skill> {
        let name = self
            .skills
            .values()
            .find(|skill| skill.path == path)
            .map(|skill| skill.name.clone())?;
        self.remove(&name)
    }

    /// Returns the skill with the exact name.
    pub fn get(&self, name: &str) -> Option<&Skill> {
        self.skills.get(name)
    }

    /// Returns a mutable reference to the skill with the exact name.
    pub fn get_mut(&mut self, name: &str) -> Option<&mut Skill> {
        self.skills.get_mut(name)
    }

    /// Lists every skill sorted by name.
    pub fn list(&self) -> Vec<&Skill> {
        self.skills.values().collect()
    }

    /// Lists the summaries sorted by name.
    pub fn summaries(&self) -> Vec<SkillSummary> {
        self.skills.values().map(SkillSummary::from).collect()
    }

    /// Number of skills in the catalog.
    pub fn len(&self) -> usize {
        self.skills.len()
    }

    /// Whether the catalog has no skills.
    pub fn is_empty(&self) -> bool {
        self.skills.is_empty()
    }

    /// Finds skills whose name or description contains `query`, case-insensitively.
    pub fn search(&self, query: &str) -> Vec<&Skill> {
        let needle = query.to_lowercase();
        self.skills
            .values()
            .filter(|skill| {
                skill.name.to_lowercase().contains(&needle)
                    || skill.description.to_lowercase().contains(&needle)
            })
            .collect()
    }

    /// Finds skills carrying an exact tag.
    pub fn find_by_tag(&self, tag: &str) -> Vec<&Skill> {
        self.skills
            .values()
            .filter(|skill| skill.tags.iter().any(|value| value == tag))
            .collect()
    }

    /// Finds skills whose name contains `fragment`, case-insensitively.
    pub fn find_by_name(&self, fragment: &str) -> Vec<&Skill> {
        let needle = fragment.to_lowercase();
        self.skills
            .values()
            .filter(|skill| skill.name.to_lowercase().contains(&needle))
            .collect()
    }
}
