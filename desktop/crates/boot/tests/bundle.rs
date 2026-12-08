use std::fs;

use novidia_boot::bundle::{Bundle, hash_path, sha256_hex, verify_hash};
use tempfile::TempDir;

fn write_bundle(root: &TempDir, manifest: &str) -> std::path::PathBuf {
    let bundle_dir = root.path().join("bundle");
    fs::create_dir_all(bundle_dir.join("plugins/demo")).unwrap();
    fs::create_dir_all(bundle_dir.join("patches")).unwrap();
    fs::write(
        bundle_dir.join("plugins/demo/index.js"),
        "export default 1;\n",
    )
    .unwrap();
    fs::write(
        bundle_dir.join("patches/base.yml"),
        "settings:\n  theme: dark\n",
    )
    .unwrap();
    fs::write(bundle_dir.join("bundle.yml"), manifest).unwrap();
    bundle_dir
}

#[test]
fn parses_a_manifest_with_plugins_mcp_skills_and_patches() {
    let root = TempDir::new().unwrap();
    let plugin_hash = sha256_hex(b"export default 1;\n");
    let patch_hash = sha256_hex(b"settings:\n  theme: dark\n");
    let manifest = format!(
        r#"
name: demo-bundle
version: 1.2.3
description: a demo bundle
settings:
  bundle: true
plugins:
  - name: demo
    version: 0.4.0
    path: plugins/demo/index.js
    sha256: "{plugin_hash}"
    provides: [demo.service]
    requires: [base]
    mcp:
      - name: demo-mcp
        command: npx
        args: ["-y", "demo"]
        enabled: true
    skills:
      - name: demo-skill
        path: plugins/demo
mcp:
  - name: shared
    command: demo-shared
    enabled: true
skills:
  - name: shared-skill
    description: shared
patches:
  - name: base
    path: patches/base.yml
    sha256: "{patch_hash}"
"#
    );
    let bundle_dir = write_bundle(&root, &manifest);
    let bundle = Bundle::load(&bundle_dir).unwrap();

    assert_eq!(bundle.name(), "demo-bundle");
    assert_eq!(bundle.version().to_string(), "1.2.3");
    assert_eq!(bundle.manifest().plugins.len(), 1);
    assert_eq!(bundle.manifest().plugins[0].provides, vec!["demo.service"]);
    assert_eq!(bundle.manifest().mcp.len(), 1);
    assert_eq!(bundle.manifest().skills.len(), 1);
    assert_eq!(bundle.manifest().patches.len(), 1);

    let report = bundle.verify().unwrap();
    assert_eq!(report.checked, 2);
    assert_eq!(report.manifest_digest, bundle.digest());

    let layer = bundle.as_layer();
    assert_eq!(layer.plugins.get("demo"), Some(&true));
    assert!(layer.mcp.contains_key("demo-mcp"));
    assert!(layer.mcp.contains_key("shared"));
    assert!(layer.skills.contains_key("shared-skill"));
}

#[test]
fn rejects_a_manifest_with_a_broken_hash() {
    let root = TempDir::new().unwrap();
    let manifest = r#"
name: broken
version: 0.1.0
plugins:
  - name: demo
    path: plugins/demo
    sha256: "0000000000000000000000000000000000000000000000000000000000000000"
"#;
    let bundle_dir = write_bundle(&root, manifest);
    let bundle = Bundle::load(&bundle_dir).unwrap();
    let error = bundle.verify().unwrap_err();
    assert!(
        error.to_string().contains("integrity check failed"),
        "{error}"
    );
}

#[test]
fn hashes_a_directory_tree_deterministically() {
    let root = TempDir::new().unwrap();
    fs::create_dir_all(root.path().join("a")).unwrap();
    fs::write(root.path().join("a/one.txt"), "one").unwrap();
    fs::write(root.path().join("two.txt"), "two").unwrap();
    let first = hash_path(root.path()).unwrap();
    let second = hash_path(root.path()).unwrap();
    assert_eq!(first, second);
    assert_eq!(first.len(), 64);

    fs::write(root.path().join("two.txt"), "changed").unwrap();
    assert_ne!(first, hash_path(root.path()).unwrap());
}

#[test]
fn accepts_a_hash_prefixed_with_the_algorithm() {
    let root = TempDir::new().unwrap();
    let file = root.path().join("file.txt");
    fs::write(&file, "payload").unwrap();
    let digest = sha256_hex(b"payload");
    verify_hash(&file, &format!("sha256:{digest}")).unwrap();
    assert!(verify_hash(&file, "sha256:deadbeef").is_err());
}
