//! Registry and plugin-hook tests.

use std::sync::Arc;

use novidia_agent::{
    FunctionTool, Tool, ToolContext, ToolOutput, ToolPlugin, ToolPluginError, ToolRegistry,
    ToolSetupContext,
};
use serde_json::json;

fn tool(name: &str) -> Arc<dyn Tool> {
    Arc::new(FunctionTool::new(
        name,
        "descrição",
        json!({ "type": "object" }),
        false,
        |_arguments, _context: ToolContext| async { Ok(ToolOutput::text("ok")) },
    ))
}

#[test]
fn registers_lists_finds_and_unregisters_tools() {
    let registry = ToolRegistry::new();
    assert!(registry.is_empty());

    let registration = registry.register(tool("alpha")).expect("alpha registered");
    registry.register(tool("beta")).expect("beta registered");

    assert_eq!(registry.len(), 2);
    let names: Vec<String> = registry
        .list()
        .iter()
        .map(|entry| entry.name().to_owned())
        .collect();
    assert_eq!(names, vec!["alpha".to_owned(), "beta".to_owned()]);
    assert!(registry.get("alpha").is_some());
    assert!(registry.get("gamma").is_none());

    let schemas = registry.schemas();
    assert_eq!(schemas.len(), 2);
    assert_eq!(schemas[0].name, "alpha");

    assert!(registration.unregister());
    assert_eq!(registry.len(), 1);
    assert!(registry.unregister("beta"));
    assert!(registry.is_empty());
}

#[test]
fn duplicate_names_are_rejected() {
    let registry = ToolRegistry::new();
    registry.register(tool("alpha")).expect("alpha registered");

    let error = registry
        .register(tool("alpha"))
        .expect_err("duplicate rejected");
    assert!(error.to_string().contains("alpha"));
}

#[test]
fn the_registration_stays_until_it_is_unregistered() {
    let registry = ToolRegistry::new();
    {
        let registration = registry.register(tool("alpha")).expect("registered");
        assert_eq!(registry.len(), 1);
        assert_eq!(registration.name(), "alpha");
    }
    assert_eq!(registry.len(), 1);
    assert!(registry.unregister("alpha"));
    assert!(registry.is_empty());
}

struct DemoPlugin {
    disposed: Arc<std::sync::atomic::AtomicBool>,
}

impl ToolPlugin for DemoPlugin {
    fn name(&self) -> &str {
        "demo"
    }

    fn setup(&self, ctx: &mut ToolSetupContext<'_>) -> Result<(), ToolPluginError> {
        ctx.register_tool(tool("demo_tool"))?;
        let disposed = Arc::clone(&self.disposed);
        ctx.effect(move || {
            disposed.store(true, std::sync::atomic::Ordering::SeqCst);
        });
        Ok(())
    }
}

#[test]
fn plugin_registers_tools_and_unwinds_on_unload() {
    let registry = ToolRegistry::new();
    let disposed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let plugin = DemoPlugin {
        disposed: Arc::clone(&disposed),
    };

    {
        let handle =
            novidia_agent::install_tool_plugin(&registry, &plugin).expect("plugin installed");
        assert_eq!(handle.name(), "demo");
        assert!(registry.get("demo_tool").is_some());
    }

    assert!(registry.is_empty());
    assert!(disposed.load(std::sync::atomic::Ordering::SeqCst));
}
