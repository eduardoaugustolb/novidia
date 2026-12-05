//! Registration, unloading and deterministic disposal of plugins.

use novidia_cordis::{CordisError, Event, Plugin, Registry, SetupContext};
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug, PartialEq)]
struct Ping(String);

impl Event for Ping {
    fn name() -> &'static str {
        "ping"
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Pong(String);

impl Event for Pong {
    fn name() -> &'static str {
        "pong"
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Greeter(String);

fn log_push(log: &Arc<Mutex<Vec<String>>>, entry: &str) {
    log.lock()
        .expect("log mutex poisoned")
        .push(entry.to_owned());
}

/// Plugin publishing a service, observing an event and registering effects.
struct Worker {
    name: &'static str,
    log: Arc<Mutex<Vec<String>>>,
    observed: Arc<Mutex<Vec<String>>>,
}

impl Plugin for Worker {
    fn name(&self) -> &str {
        self.name
    }

    fn setup(&self, ctx: &mut SetupContext) -> novidia_cordis::Result<()> {
        ctx.provide(Greeter(self.name.to_owned()));

        let observed = Arc::clone(&self.observed);
        ctx.on(move |ping: &Ping| {
            observed
                .lock()
                .expect("observed mutex poisoned")
                .push(ping.0.clone());
        });

        let log = Arc::clone(&self.log);
        let name = self.name;
        ctx.effect(move || log_push(&log, &format!("effect:{name}")));
        Ok(())
    }
}

/// Plugin that fails during setup, after registering an effect.
struct Failing {
    log: Arc<Mutex<Vec<String>>>,
}

impl Plugin for Failing {
    fn name(&self) -> &str {
        "failing"
    }

    fn setup(&self, ctx: &mut SetupContext) -> novidia_cordis::Result<()> {
        let log = Arc::clone(&self.log);
        ctx.effect(move || log_push(&log, "effect:failing"));
        Err(CordisError::custom(std::io::Error::other("boom")))
    }
}

fn worker(
    name: &'static str,
    log: &Arc<Mutex<Vec<String>>>,
    observed: &Arc<Mutex<Vec<String>>>,
) -> Worker {
    Worker {
        name,
        log: Arc::clone(log),
        observed: Arc::clone(observed),
    }
}

#[test]
fn unloading_a_plugin_removes_its_services_and_listeners() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let observed = Arc::new(Mutex::new(Vec::new()));
    let mut registry = Registry::new();

    registry
        .load(Box::new(worker("worker", &log, &observed)))
        .expect("plugin loads");

    assert!(registry.contains::<Greeter>());
    assert_eq!(
        registry.get::<Greeter>(),
        Some(Greeter("worker".to_owned()))
    );

    registry.dispatch(&Ping("one".to_owned()));
    assert_eq!(observed.lock().expect("observed mutex poisoned").len(), 1);

    registry.unload("worker").expect("plugin unloads");

    assert!(!registry.contains::<Greeter>());
    assert!(registry.get::<Greeter>().is_none());

    registry.dispatch(&Ping("two".to_owned()));
    assert_eq!(observed.lock().expect("observed mutex poisoned").len(), 1);
    assert_eq!(
        *log.lock().expect("log mutex poisoned"),
        vec!["effect:worker".to_owned()]
    );
}

#[test]
fn a_failing_plugin_leaves_no_registration_behind() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let mut registry = Registry::new();

    let error = registry
        .load(Box::new(Failing {
            log: Arc::clone(&log),
        }))
        .expect_err("setup fails");

    assert!(matches!(error, CordisError::PluginSetup { .. }));
    assert!(registry.plugin_names().is_empty());
    assert!(!registry.contains::<Greeter>());
    assert_eq!(
        *log.lock().expect("log mutex poisoned"),
        vec!["effect:failing".to_owned()]
    );
}

#[test]
fn effects_are_disposed_in_reverse_order() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let observed = Arc::new(Mutex::new(Vec::new()));
    let mut registry = Registry::new();

    struct TwoEffects {
        log: Arc<Mutex<Vec<String>>>,
    }

    impl Plugin for TwoEffects {
        fn name(&self) -> &str {
            "two-effects"
        }

        fn setup(&self, ctx: &mut SetupContext) -> novidia_cordis::Result<()> {
            let log = Arc::clone(&self.log);
            ctx.effect(move || log_push(&log, "first"));
            let log = Arc::clone(&self.log);
            ctx.effect(move || log_push(&log, "second"));
            Ok(())
        }
    }

    registry
        .load(Box::new(worker("worker", &log, &observed)))
        .expect("worker loads");
    registry
        .load(Box::new(TwoEffects {
            log: Arc::clone(&log),
        }))
        .expect("second plugin loads");

    registry.dispose();

    assert_eq!(
        *log.lock().expect("log mutex poisoned"),
        vec![
            "second".to_owned(),
            "first".to_owned(),
            "effect:worker".to_owned(),
        ]
    );
}

#[test]
fn unloading_a_provider_unloads_its_dependents_first() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let observed = Arc::new(Mutex::new(Vec::new()));
    let mut registry = Registry::new();

    registry
        .load_with_metadata(
            Some("provider".to_owned()),
            Vec::new(),
            vec!["greeter-service".to_owned()],
            Box::new(worker("provider", &log, &observed)),
        )
        .expect("provider loads");
    registry
        .load_with_metadata(
            Some("consumer".to_owned()),
            vec!["provider".to_owned()],
            Vec::new(),
            Box::new(worker("consumer", &log, &observed)),
        )
        .expect("consumer loads");

    registry.unload("provider").expect("provider unloads");

    assert_eq!(
        registry.plugin_names(),
        Vec::<String>::new(),
        "the dependent plugin is unloaded with its provider"
    );
    assert_eq!(
        *log.lock().expect("log mutex poisoned"),
        vec!["effect:consumer".to_owned(), "effect:provider".to_owned()]
    );
}

#[test]
fn duplicate_plugin_names_are_rejected() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let observed = Arc::new(Mutex::new(Vec::new()));
    let mut registry = Registry::new();

    registry
        .load(Box::new(worker("worker", &log, &observed)))
        .expect("first plugin loads");
    let error = registry
        .load(Box::new(worker("worker", &log, &observed)))
        .expect_err("duplicate names are rejected");

    assert!(matches!(error, CordisError::DuplicatePlugin(name) if name == "worker"));
    assert_eq!(registry.plugin_names(), vec!["worker".to_owned()]);
}

#[test]
fn events_of_other_types_are_not_delivered() {
    let observed = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::new(Mutex::new(Vec::new()));
    let mut registry = Registry::new();

    registry
        .load(Box::new(worker("worker", &log, &observed)))
        .expect("plugin loads");

    registry.dispatch(&Pong("ignored".to_owned()));

    assert!(observed.lock().expect("observed mutex poisoned").is_empty());
}
