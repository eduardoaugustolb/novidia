use std::fs;

use novidia_boot::market::PluginMarket;
use novidia_boot::plugin::PluginManager;
use tempfile::TempDir;

fn market(root: &TempDir) -> PluginMarket {
    let dir = root.path().join("market");
    fs::create_dir_all(dir.join("bundles/demo")).unwrap();
    fs::create_dir_all(dir.join("bundles/other")).unwrap();
    fs::write(dir.join("bundles/demo/plugin.js"), "export default 1;\n").unwrap();
    fs::write(dir.join("bundles/other/plugin.js"), "export default 2;\n").unwrap();
    fs::write(
        dir.join("bundles/demo/bundle.yml"),
        "name: demo\nversion: 1.0.0\nplugins:\n  - name: demo\n    version: 1.0.0\n    path: plugin.js\n",
    )
    .unwrap();
    fs::write(
        dir.join("bundles/other/bundle.yml"),
        "name: other\nversion: 2.1.0\nplugins:\n  - name: other\n    version: 2.1.0\n    path: plugin.js\n",
    )
    .unwrap();
    fs::write(
        dir.join("market.yml"),
        r#"
format: 1
entries:
  - name: demo
    version: 1.0.0
    description: a demo plugin
    tags: [demo, tool]
    bundle: bundles/demo
    plugins: [demo]
  - name: other
    version: 2.1.0
    description: another plugin
    tags: [other]
    bundle: bundles/other
    plugins: [other]
"#,
    )
    .unwrap();
    PluginMarket::open(dir).unwrap()
}

#[test]
fn searches_the_catalog_by_name_and_tag() {
    let root = TempDir::new().unwrap();
    let market = market(&root);

    assert_eq!(market.entries().len(), 2);
    assert_eq!(market.search(None, &[]).len(), 2);

    let by_name = market.search(Some("dem"), &[]);
    assert_eq!(by_name.len(), 1);
    assert_eq!(by_name[0].name, "demo");
    assert_eq!(by_name[0].version.to_string(), "1.0.0");

    let by_tag = market.search(None, &["tool".to_string()]);
    assert_eq!(by_tag.len(), 1);
    assert_eq!(by_tag[0].name, "demo");

    let no_match = market.search(Some("nothing"), &["tool".to_string()]);
    assert!(no_match.is_empty());
}

#[tokio::test]
async fn installs_an_entry_from_the_catalog() {
    let root = TempDir::new().unwrap();
    let market = market(&root);
    let profile = root.path().join("profile");
    fs::create_dir_all(&profile).unwrap();
    let mut manager = PluginManager::open(&profile).await.unwrap();

    let installed = market.install("demo", &mut manager).await.unwrap();
    assert_eq!(installed, vec!["demo".to_string()]);
    assert!(manager.plugin("demo").is_some());

    let error = market.install("missing", &mut manager).await.unwrap_err();
    assert!(error.to_string().contains("was not found"), "{error}");
}
