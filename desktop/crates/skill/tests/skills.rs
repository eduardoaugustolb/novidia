use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use novidia_skill::{
    SkillError, SkillManager, SkillManagerConfig, SkillScope, extract_catalog_block,
    extract_catalog_entries, interpolate_arguments, invocation_prompt, parse_skill_file,
    render_catalog_block, render_catalog_system_prompt,
};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(name)
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "novidia-skill-{label}-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    fn join(&self, relative: &str) -> PathBuf {
        self.path.join(relative)
    }

    fn write(&self, relative: &str, contents: &str) -> PathBuf {
        let path = self.join(relative);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create parent dir");
        }
        std::fs::write(&path, contents).expect("write fixture");
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn skill_markdown(name: &str, description: &str, body: &str) -> String {
    format!("---\nname: {name}\ndescription: {description}\ntags:\n  - demo\n---\n\n{body}\n")
}

#[test]
fn parses_yaml_frontmatter_and_ignores_unknown_fields() {
    let skill = parse_skill_file(fixture("sample-skill.md")).expect("parse sample skill");
    assert_eq!(skill.name, "sample-skill");
    assert_eq!(
        skill.description,
        "Demonstrates the skill frontmatter and progressive loading."
    );
    assert_eq!(skill.version.as_deref(), Some("1.2.0"));
    assert_eq!(skill.author.as_deref(), Some("NOVIDIA"));
    assert_eq!(skill.license.as_deref(), Some("MIT"));
    assert_eq!(skill.tags, vec!["demo", "docs"]);
    assert_eq!(skill.allowed_tools, vec!["read", "search"]);
    assert_eq!(
        skill.metadata.get("owner").and_then(|value| value.as_str()),
        Some("platform")
    );
    assert!(skill.body.contains("Use `{{target}}`"));
    assert!(!skill.body.contains("name: sample-skill"));
    assert!(skill.invocation.model_invocable);
    assert!(skill.invocation.user_invocable);
}

#[test]
fn parses_simple_toml_frontmatter() {
    let skill = parse_skill_file(fixture("toml-skill.md")).expect("parse toml skill");
    assert_eq!(skill.name, "toml-skill");
    assert_eq!(
        skill.description,
        "Shows the simple TOML frontmatter variant."
    );
    assert_eq!(skill.tags, vec!["toml", "demo"]);
    assert_eq!(skill.allowed_tools, vec!["read"]);
    assert_eq!(
        skill.metadata.get("owner").and_then(|value| value.as_str()),
        Some("platform")
    );
}

#[test]
fn reports_frontmatter_errors_with_position() {
    let dir = TempDir::new("invalid");
    let path = dir.write(
        "broken.md",
        "---\nname: broken\ndescription: [unterminated\n---\n\nBody\n",
    );
    let error = parse_skill_file(&path).expect_err("invalid frontmatter must fail");
    match error {
        SkillError::InvalidFrontmatter {
            line,
            column,
            message,
            ..
        } => {
            assert!(line >= 1, "line should be reported: {message}");
            assert!(column >= 1, "column should be reported: {message}");
        }
        other => panic!("unexpected error: {other}"),
    }
}

#[tokio::test]
async fn applies_global_project_and_explicit_precedence() {
    let global = TempDir::new("global");
    let project = TempDir::new("project");
    let explicit = TempDir::new("explicit");
    global.write(
        "skills/shared.md",
        &skill_markdown("shared", "global shared", "global body"),
    );
    project.write(
        ".dsh/skills/shared.md",
        &skill_markdown("shared", "project shared", "project body"),
    );
    explicit.write(
        "shared.md",
        &skill_markdown("shared", "explicit shared", "explicit body"),
    );

    let config = SkillManagerConfig::new(
        Some(global.path.clone()),
        Some(project.path.clone()),
        vec![explicit.path.clone()],
    );
    let mut manager = SkillManager::new(config);
    manager.refresh().await.expect("refresh catalog");

    let winner = manager.get("shared").expect("shared skill");
    assert_eq!(winner.description, "explicit shared");
    assert_eq!(winner.scope, SkillScope::Explicit);
    assert_eq!(winner.body, "explicit body");
    assert!(
        manager
            .reports()
            .iter()
            .any(|report| report.kind == novidia_skill::SkillErrorKind::Duplicate),
        "shadowed definitions should be reported"
    );
}

#[tokio::test]
async fn catalog_supports_lookup_search_tags_removal_and_refresh() {
    let dir = TempDir::new("catalog");
    dir.write(
        "skills/alpha.md",
        &skill_markdown("alpha-tool", "Formats source files", "alpha body"),
    );
    dir.write(
        "skills/bundle/SKILL.md",
        &skill_markdown("beta-tool", "Runs beta workflow", "beta body"),
    );
    dir.write(
        "skills/invalid.md",
        "---\nname: Bad_Name\ndescription: nope\n---\n\nbody\n",
    );

    let config = SkillManagerConfig::new(None, None, vec![dir.join("skills")]);
    let mut manager = SkillManager::new(config);
    manager.refresh().await.expect("refresh catalog");

    assert_eq!(manager.list().len(), 2);
    assert_eq!(
        manager
            .list()
            .iter()
            .map(|skill| skill.name.as_str())
            .collect::<Vec<_>>(),
        vec!["alpha-tool", "beta-tool"]
    );
    assert_eq!(
        manager.get("alpha-tool").map(|skill| skill.name.clone()),
        Some("alpha-tool".to_owned())
    );
    assert_eq!(manager.search("beta").len(), 1);
    assert_eq!(manager.find_by_tag("demo").len(), 2);
    assert!(
        manager
            .reports()
            .iter()
            .any(|report| report.kind == novidia_skill::SkillErrorKind::Validation)
    );

    assert!(manager.remove("alpha-tool").is_some());
    assert!(manager.get("alpha-tool").is_none());

    dir.write(
        "skills/gamma.md",
        &skill_markdown("gamma-tool", "Extra tool", "gamma body"),
    );
    manager.refresh().await.expect("second refresh");
    assert_eq!(manager.list().len(), 3);
}

#[tokio::test]
async fn load_notifies_hook_and_invocation_interpolates_arguments() {
    let dir = TempDir::new("hook");
    let path = dir.write(
        "skills/hooked.md",
        &skill_markdown(
            "hooked-skill",
            "Interpolates arguments",
            "Target is {{target}} and all is ${arguments}.",
        ),
    );
    let config = SkillManagerConfig::new(None, None, vec![dir.join("skills")]);
    let mut manager = SkillManager::new(config);
    manager.refresh().await.expect("refresh catalog");

    let loaded = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = std::sync::Arc::clone(&loaded);
    manager.set_load_hook(std::sync::Arc::new(move |_skill| {
        counter.fetch_add(1, Ordering::Relaxed);
    }));

    let mut arguments = BTreeMap::new();
    arguments.insert("target".to_owned(), "workspace".to_owned());
    let invoked = manager
        .invoke("hooked-skill", &arguments)
        .await
        .expect("invoke skill");
    assert_eq!(loaded.load(Ordering::Relaxed), 1);
    assert!(invoked.body.contains("Target is workspace"));
    assert!(invoked.body.contains("all is workspace"));
    assert_eq!(invoked.path, path);
}

#[test]
fn renders_catalog_and_extracts_it_from_a_system_prompt() {
    let alpha = parse_skill_file(fixture("sample-skill.md")).expect("parse alpha");
    let beta = parse_skill_file(fixture("toml-skill.md")).expect("parse beta");
    let skills = vec![&alpha, &beta];

    let block = render_catalog_block(&skills);
    assert!(block.starts_with("<available_skills>"));
    assert!(block.contains("- `sample-skill`:"));
    let entries = extract_catalog_entries(&block);
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].name, "sample-skill");

    let prompt = render_catalog_system_prompt(&skills);
    let extracted = extract_catalog_block(&prompt).expect("catalog block in prompt");
    assert_eq!(extracted, block);
    assert_eq!(
        novidia_skill::extract_catalog_entries_from_prompt(&prompt).len(),
        2
    );
}

#[test]
fn invocation_prompt_contains_name_description_and_path() {
    let skill = parse_skill_file(fixture("sample-skill.md")).expect("parse skill");
    let prompt = invocation_prompt(&skill, &BTreeMap::new());
    assert!(prompt.contains("name=\"sample-skill\""));
    assert!(prompt.contains("Demonstrates the skill frontmatter"));
    assert!(prompt.contains(&skill.path.display().to_string()));
    assert!(prompt.contains("Read the full skill instructions"));
}

#[test]
fn interpolation_leaves_unknown_placeholders_untouched() {
    let arguments = BTreeMap::from([("known".to_owned(), "value".to_owned())]);
    let output = interpolate_arguments("{{known}} {{unknown}} ${known}", &arguments);
    assert_eq!(output, "value {{unknown}} value");
}
