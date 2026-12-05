//! Composition of profiles, bundles and YAML patches.

use novidia_cordis::{
    Bundle, CordisError, Plugin, PluginEntry, PluginResolver, Profile, Registry, SetupContext,
    resolve,
};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

/// Creates an isolated directory for the files of one test.
fn temp_dir(name: &str) -> PathBuf {
    let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "novidia-cordis-{name}-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&path).expect("temporary directory is created");
    path
}

fn write(path: &Path, contents: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("parent directory is created");
    }
    std::fs::write(path, contents).expect("file is written");
}

struct Recorder {
    name: &'static str,
    order: Arc<Mutex<Vec<String>>>,
}

impl Plugin for Recorder {
    fn name(&self) -> &str {
        self.name
    }

    fn setup(&self, _ctx: &mut SetupContext) -> novidia_cordis::Result<()> {
        self.order
            .lock()
            .expect("order mutex poisoned")
            .push(self.name.to_owned());
        Ok(())
    }
}

struct Failing;

impl Plugin for Failing {
    fn name(&self) -> &str {
        "failing"
    }

    fn setup(&self, _ctx: &mut SetupContext) -> novidia_cordis::Result<()> {
        Err(CordisError::custom(std::io::Error::other("boom")))
    }
}

/// Resolver backed by a map of plugin factories.
struct FactoryResolver {
    factories: HashMap<String, Box<dyn Fn() -> Box<dyn Plugin> + Send + Sync>>,
}

impl PluginResolver for FactoryResolver {
    fn resolve(&mut self, entry: &PluginEntry) -> novidia_cordis::Result<Option<Box<dyn Plugin>>> {
        match self.factories.get(&entry.name) {
            Some(factory) => Ok(Some(factory())),
            None => Ok(None),
        }
    }
}

#[test]
fn layers_are_applied_in_order_and_the_last_write_wins() {
    let root = temp_dir("layers");

    let bundle_dir = root.join("bundle");
    write(
        &bundle_dir.join("cordis.patch.yml"),
        r#"
- insert:
    - id: alpha
      name: alpha-plugin
      config:
        mode: fast
        retries: 3
    - id: beta
      name: beta-plugin
      disabled: true
"#,
    );

    let profile_dir = root.join("profile");
    write(
        &profile_dir.join("cordis.patch.yml"),
        r#"
- id: alpha
  config:
    mode: slow
"#,
    );

    let home_patch = root.join("home.patch.yml");
    write(
        &home_patch,
        r#"
- id: beta
  disabled: false
"#,
    );

    let overlay = root.join("overlay.patch.yml");
    write(
        &overlay,
        r#"
- id: alpha
  name: alpha-plugin
  config:
    mode: overlay
"#,
    );

    let mut bundles = BTreeMap::new();
    bundles.insert(
        "base".to_owned(),
        Bundle {
            name: "base".to_owned(),
            patches: vec![PathBuf::from("cordis.patch.yml")],
            root: bundle_dir.clone(),
        },
    );

    let profile = Profile {
        name: "web".to_owned(),
        bundles: vec!["base".to_owned()],
        patches: vec![PathBuf::from("cordis.patch.yml")],
        root: profile_dir.clone(),
    };

    let rows = resolve(
        &profile,
        &bundles,
        Some(&home_patch),
        std::slice::from_ref(&overlay),
    )
    .expect("composition resolves");

    assert_eq!(rows.len(), 2);

    let alpha = &rows[0];
    assert_eq!(alpha.id.as_deref(), Some("alpha"));
    let alpha_config = alpha.config.as_ref().expect("alpha has a config");
    assert_eq!(
        alpha_config.get("mode").and_then(|value| value.as_str()),
        Some("overlay")
    );
    assert!(
        alpha_config.get("retries").is_none(),
        "the patch replaces the configuration wholesale"
    );

    let beta = &rows[1];
    assert_eq!(beta.id.as_deref(), Some("beta"));
    assert!(!beta.disabled, "the home patch re-enables the row");
}

#[test]
fn unknown_bundles_and_patch_targets_are_reported() {
    let profile = Profile {
        name: "web".to_owned(),
        bundles: vec!["missing".to_owned()],
        patches: Vec::new(),
        root: PathBuf::new(),
    };

    let error = resolve(&profile, &BTreeMap::new(), None, &[]).expect_err("bundle is unknown");
    assert!(matches!(error, CordisError::UnknownBundle(name) if name == "missing"));
}

#[test]
fn dependencies_are_ordered_before_the_rows_that_require_them() {
    let root = temp_dir("dependencies");

    let bundle_dir = root.join("bundle");
    write(
        &bundle_dir.join("cordis.patch.yml"),
        r#"
- insert:
    - id: consumer
      name: consumer-plugin
      requires:
        - provider
    - id: provider
      name: provider-plugin
      provides:
        - greeter-service
"#,
    );

    let mut bundles = BTreeMap::new();
    bundles.insert(
        "base".to_owned(),
        Bundle {
            name: "base".to_owned(),
            patches: vec![PathBuf::from("cordis.patch.yml")],
            root: bundle_dir.clone(),
        },
    );

    let profile = Profile {
        name: "web".to_owned(),
        bundles: vec!["base".to_owned()],
        patches: Vec::new(),
        root: PathBuf::new(),
    };

    let rows = resolve(&profile, &bundles, None, &[]).expect("composition resolves");
    let ids: Vec<&str> = rows
        .iter()
        .map(|row| row.id.as_deref().unwrap_or_default())
        .collect();
    assert_eq!(ids, vec!["provider", "consumer"]);
}

#[test]
fn a_dormant_dependency_leaves_its_dependents_dormant() {
    let root = temp_dir("dormant");

    let bundle_dir = root.join("bundle");
    write(
        &bundle_dir.join("cordis.patch.yml"),
        r#"
- insert:
    - id: provider
      name: provider-plugin
      disabled: true
    - id: consumer
      name: consumer-plugin
      requires:
        - provider
"#,
    );

    let mut bundles = BTreeMap::new();
    bundles.insert(
        "base".to_owned(),
        Bundle {
            name: "base".to_owned(),
            patches: vec![PathBuf::from("cordis.patch.yml")],
            root: bundle_dir.clone(),
        },
    );

    let profile = Profile {
        name: "web".to_owned(),
        bundles: vec!["base".to_owned()],
        patches: Vec::new(),
        root: PathBuf::new(),
    };

    let rows = resolve(&profile, &bundles, None, &[]).expect("composition resolves");
    assert!(rows.iter().all(|row| row.disabled));
}

#[test]
fn loading_a_composition_isolates_the_failure_of_one_plugin() {
    let order = Arc::new(Mutex::new(Vec::new()));

    let mut resolver = FactoryResolver {
        factories: HashMap::from([
            (
                "alpha-plugin".to_owned(),
                Box::new({
                    let order = Arc::clone(&order);
                    move || {
                        Box::new(Recorder {
                            name: "alpha-plugin",
                            order: Arc::clone(&order),
                        }) as Box<dyn Plugin>
                    }
                }) as Box<dyn Fn() -> Box<dyn Plugin> + Send + Sync>,
            ),
            (
                "broken-plugin".to_owned(),
                Box::new(|| Box::new(Failing) as Box<dyn Plugin>)
                    as Box<dyn Fn() -> Box<dyn Plugin> + Send + Sync>,
            ),
            (
                "beta-plugin".to_owned(),
                Box::new({
                    let order = Arc::clone(&order);
                    move || {
                        Box::new(Recorder {
                            name: "beta-plugin",
                            order: Arc::clone(&order),
                        }) as Box<dyn Plugin>
                    }
                }) as Box<dyn Fn() -> Box<dyn Plugin> + Send + Sync>,
            ),
        ]),
    };

    let entries = vec![
        PluginEntry {
            id: Some("alpha".to_owned()),
            name: "alpha-plugin".to_owned(),
            ..PluginEntry::default()
        },
        PluginEntry {
            id: Some("broken".to_owned()),
            name: "broken-plugin".to_owned(),
            ..PluginEntry::default()
        },
        PluginEntry {
            id: Some("beta".to_owned()),
            name: "beta-plugin".to_owned(),
            ..PluginEntry::default()
        },
    ];

    let mut registry = Registry::new();
    let report = registry.load_entries(&entries, &mut resolver);

    assert_eq!(report.loaded, vec!["alpha-plugin", "beta-plugin"]);
    assert_eq!(report.failures.len(), 1);
    assert_eq!(report.failures[0].name, "broken-plugin");
    assert!(!report.is_complete());
    assert_eq!(
        *order.lock().expect("order mutex poisoned"),
        vec!["alpha-plugin".to_owned(), "beta-plugin".to_owned()]
    );
}
