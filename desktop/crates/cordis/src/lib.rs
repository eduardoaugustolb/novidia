//! `novidia-cordis` is the plugin runtime of the NOVIDIA Harness clone.
//!
//! The runtime mirrors the vendored Cordis framework of the original
//! deepseek-harness:
//!
//! * a [`Plugin`] publishes services, reversible effects and event listeners;
//! * a [`Registry`] owns those registrations and unwinds them deterministically;
//! * events are dispatched by concrete type through [`Event`];
//! * profiles, bundles and YAML patches compose the plugin tree.
//!
//! ```
//! use novidia_cordis::{Event, Plugin, Registry, SetupContext};
//!
//! struct Greet(&'static str);
//!
//! impl Event for Greet {
//!     fn name() -> &'static str {
//!         "greet"
//!     }
//! }
//!
//! struct Greeter;
//!
//! impl Plugin for Greeter {
//!     fn name(&self) -> &str {
//!         "greeter"
//!     }
//!
//!     fn setup(&self, ctx: &mut SetupContext) -> novidia_cordis::Result<()> {
//!         ctx.on(|greet: &Greet| println!("hello, {}", greet.0));
//!         Ok(())
//!     }
//! }
//!
//! let mut registry = Registry::new();
//! registry.load(Box::new(Greeter)).expect("plugin loads");
//! registry.dispatch(&Greet("world"));
//! ```

pub mod composition;
pub mod error;
pub mod event;
pub mod plugin;
pub mod registry;
pub mod service;

pub use composition::{
    Bundle, Patch, PatchEntry, PluginEntry, Profile, apply_patch, order_by_dependencies, resolve,
};
pub use error::{BoxError, CordisError, Result};
pub use event::{BoxFuture, Event};
pub use plugin::{LoadReport, Plugin, PluginFailure, PluginResolver};
pub use registry::{Registry, SetupContext};
pub use service::ServiceMap;
