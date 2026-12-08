use std::fs;

use novidia_boot::bundle::Bundle;
use novidia_boot::plugin::{PluginManager, RecordingSink};
use tempfile::TempDir;

fn bundle(root: &TempDir) -> Bundle {
    let dir = root.path().join("bundle");
    fs::create_dir_all(dir.join("plugins/demo")).unwrap();
    fs::write(dir.join("plugins/demo/index.js"), "export default 1;\n").unwrap();
    fs::write(
        dir.join("bundle.yml"),
        r#"
name: demo-bundle
version: 1.0.0
plugins:
  - name: demo
    version: 0.1.0
    path: plugins/demo
    provides: [demo.service]
    mcp:
      - name: demo-mcp
        command: demo
        enabled: true
    skills:
      - name: demo-skill
"#,
    )
    .unwrap();
    Bundle::load(dir).unwrap()
}

#[tokio::test]
async fn installs_enables_and_disables_a_plugin() {
    let root = TempDir::new().unwrap();
    let profile = root.path().join("profile");
    fs::create_dir_all(&profile).unwrap();
    let mut manager = PluginManager::open(&profile).await.unwrap();
    let bundle = bundle(&root);

    let installed = manager.install_from_bundle(&bundle, "demo").await.unwrap();
    assert_eq!(installed.name, "demo");
    assert_eq!(installed.version.to_string(), "0.1.0");
    assert!(!installed.enabled);
    assert!(profile.join("plugins/demo/index.js").exists());

    let mut sink = RecordingSink::new();
    manager.enable("demo", &mut sink).await.unwrap();
    assert_eq!(sink.applied.len(), 1);
    assert_eq!(sink.applied[0].plugin, "demo");
    assert_eq!(sink.applied[0].services, vec!["demo.service"]);
    assert_eq!(sink.applied[0].mcp_servers.len(), 1);
    assert!(manager.plugin("demo").unwrap().enabled);

    manager.disable("demo").await.unwrap();
    assert_eq!(sink.disposals(), vec!["demo".to_string()]);
    assert!(!manager.plugin("demo").unwrap().enabled);

    // The state survives a reopen of the manager.
    drop(manager);
    let reopened = PluginManager::open(&profile).await.unwrap();
    assert!(!reopened.plugin("demo").unwrap().enabled);
}

#[tokio::test]
async fn refuses_to_install_the_same_plugin_twice() {
    let root = TempDir::new().unwrap();
    let mut manager = PluginManager::open(root.path()).await.unwrap();
    let bundle = bundle(&root);
    manager.install_from_bundle(&bundle, "demo").await.unwrap();
    let error = manager
        .install_from_bundle(&bundle, "demo")
        .await
        .unwrap_err();
    assert!(error.to_string().contains("already installed"), "{error}");
}

#[tokio::test]
async fn removes_a_plugin_and_its_files() {
    let root = TempDir::new().unwrap();
    let mut manager = PluginManager::open(root.path()).await.unwrap();
    let bundle = bundle(&root);
    manager.install_from_bundle(&bundle, "demo").await.unwrap();

    let mut sink = RecordingSink::new();
    manager.enable("demo", &mut sink).await.unwrap();
    manager.remove("demo").await.unwrap();

    assert!(manager.plugin("demo").is_none());
    assert!(!root.path().join("plugins/demo").exists());
    assert_eq!(sink.disposals(), vec!["demo".to_string()]);
}

#[tokio::test]
async fn reports_effect_failures_without_enabling_the_plugin() {
    let root = TempDir::new().unwrap();
    let mut manager = PluginManager::open(root.path()).await.unwrap();
    let bundle = bundle(&root);
    manager.install_from_bundle(&bundle, "demo").await.unwrap();

    let mut sink = RecordingSink::new();
    sink.failure = Some("service already provided".to_string());
    let error = manager.enable("demo", &mut sink).await.unwrap_err();
    assert!(
        error.to_string().contains("service already provided"),
        "{error}"
    );
    assert!(!manager.plugin("demo").unwrap().enabled);
}
