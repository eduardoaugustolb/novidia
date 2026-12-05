use std::fs;

use novidia_boot::boot::{BootBuilder, PatchKind};
use novidia_boot::bundle::Bundle;
use novidia_boot::paths::Layout;
use novidia_boot::preset::{Layer, Preset, PresetPatch, ProfileState};
use tempfile::TempDir;

fn bundle_with_settings(root: &TempDir, theme: &str) -> Bundle {
    let dir = root.path().join(format!("bundle-{theme}"));
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("bundle.yml"),
        format!(
            "name: bundle-{theme}\nversion: 1.0.0\nsettings:\n  theme: {theme}\n  depth: 1\nplugins:\n  - name: demo\n    version: 1.0.0\n"
        ),
    )
    .unwrap();
    Bundle::load(dir).unwrap()
}

#[test]
fn later_layers_win_over_earlier_ones() {
    let root = TempDir::new().unwrap();
    let bundle = bundle_with_settings(&root, "bundle");

    let preset = Preset {
        name: "work".to_string(),
        settings: [("theme".to_string(), serde_json::json!("preset"))]
            .into_iter()
            .collect(),
        plugins: [("demo".to_string(), true)].into_iter().collect(),
        ..Preset::default()
    };
    let profile_patch = PresetPatch {
        settings: [("theme".to_string(), serde_json::json!("profile"))]
            .into_iter()
            .collect(),
        ..PresetPatch::default()
    };
    let home_patch = PresetPatch {
        settings: [("theme".to_string(), serde_json::json!("home"))]
            .into_iter()
            .collect(),
        ..PresetPatch::default()
    };
    let overlay = PresetPatch {
        settings: [("theme".to_string(), serde_json::json!("overlay"))]
            .into_iter()
            .collect(),
        ..PresetPatch::default()
    };

    let state = ProfileState::compose(&[
        Layer::Bundle(bundle),
        Layer::Preset(preset),
        Layer::Patch {
            origin: "profile".to_string(),
            patch: profile_patch,
        },
        Layer::Patch {
            origin: "home".to_string(),
            patch: home_patch,
        },
        Layer::Patch {
            origin: "overlay".to_string(),
            patch: overlay,
        },
    ])
    .unwrap();

    assert_eq!(
        state.settings.get("theme"),
        Some(&serde_json::json!("overlay"))
    );
    assert_eq!(state.settings.get("depth"), Some(&serde_json::json!(1)));
    assert_eq!(state.enabled_plugins(), vec!["demo"]);
    assert_eq!(
        state.layers,
        vec![
            "bundle:bundle-bundle".to_string(),
            "preset:work".to_string(),
            "profile".to_string(),
            "home".to_string(),
            "overlay".to_string(),
        ]
    );
}

#[test]
fn merges_nested_settings_objects() {
    let base = serde_json::json!({"a": {"b": 1, "c": 2}});
    let overlay = serde_json::json!({"a": {"c": 3, "d": 4}});
    let merged = novidia_boot::preset::merge_value(&base, &overlay);
    assert_eq!(merged, serde_json::json!({"a": {"b": 1, "c": 3, "d": 4}}));
}

#[test]
fn builds_a_deterministic_plan_from_the_home_layers() {
    let root = TempDir::new().unwrap();
    let layout = Layout::new(root.path());
    fs::create_dir_all(layout.profile_dir("work")).unwrap();
    fs::write(
        layout.profile_patch("work"),
        "settings:\n  theme: profile\nplugins:\n  demo: false\n",
    )
    .unwrap();
    fs::write(layout.home_patch(), "settings:\n  theme: home\n").unwrap();
    let overlay_path = root.path().join("overlay.yml");
    fs::write(&overlay_path, "settings:\n  theme: overlay\n").unwrap();

    let bundle = bundle_with_settings(&root, "bundle");
    let plan = BootBuilder::new(layout.clone(), "work")
        .bundle(bundle)
        .overlay(&overlay_path)
        .plan()
        .unwrap();

    assert_eq!(plan.profile, "work");
    assert_eq!(
        plan.settings.get("theme"),
        Some(&serde_json::json!("overlay"))
    );
    assert_eq!(plan.patches.len(), 4);
    assert_eq!(plan.patches[0].kind, PatchKind::Bundle);
    assert_eq!(plan.patches[1].kind, PatchKind::ProfilePatch);
    assert_eq!(plan.patches[2].kind, PatchKind::HomePatch);
    assert_eq!(plan.patches[3].kind, PatchKind::Overlay);
    assert!(!plan.plugins[0].enabled);
    assert!(plan.enabled_plugins().is_empty());

    // The same inputs produce the same plan.
    let again = BootBuilder::new(layout, "work")
        .bundle(bundle_with_settings(&root, "bundle"))
        .overlay(&overlay_path)
        .plan()
        .unwrap();
    assert_eq!(plan.plugins, again.plugins);
    assert_eq!(plan.settings, again.settings);
}

#[test]
fn reports_an_unreadable_overlay_as_a_diagnostic() {
    let root = TempDir::new().unwrap();
    let layout = Layout::new(root.path());
    let plan = BootBuilder::new(layout, "work")
        .overlay(root.path().join("missing.yml"))
        .plan()
        .unwrap();
    assert_eq!(plan.diagnostics.len(), 1);
    assert_eq!(plan.diagnostics[0].code, "overlay.unreadable");
}

#[test]
fn applies_the_installed_plugin_state_over_the_profile_layer() {
    let root = TempDir::new().unwrap();
    let layout = Layout::new(root.path());
    fs::create_dir_all(layout.profile_dir("work")).unwrap();
    fs::write(
        layout.profile_patch("work"),
        "plugins:\n  demo: false\n  other: true\n",
    )
    .unwrap();
    fs::write(
        layout.plugin_state("work"),
        r#"{"plugins":{"demo":{"name":"demo","version":"1.0.0","enabled":true}}}"#,
    )
    .unwrap();

    let plan = BootBuilder::new(layout, "work").plan().unwrap();

    assert!(
        plan.patches
            .iter()
            .any(|patch| patch.kind == PatchKind::PluginState)
    );
    assert_eq!(plan.enabled_plugins(), vec!["demo", "other"]);
}
