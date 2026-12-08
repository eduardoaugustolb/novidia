//! Boot-time services of the NOVIDIA Harness: bundles, presets/profiles,
//! command line parsing, plugin management and the local plugin market.
//!
//! The crate owns the *decisions* taken while the harness boots: which
//! configuration layers win, which plugins are loaded in which order and what
//! effects each plugin installs. It never talks to the runtime container
//! directly: plugin effects are applied through the [`plugin::EffectSink`]
//! trait, which the host implements against its own plugin system.

pub mod boot;
pub mod bundle;
pub mod cmdline;
pub mod error;
pub mod market;
pub mod paths;
pub mod plugin;
pub mod preset;

pub use boot::{BootBuilder, BootPlan, Diagnostic, DiagnosticSeverity, PluginPlan};
pub use bundle::{Bundle, BundleManifest, BundlePlugin, BundleReport, McpServer, SkillEntry};
pub use cmdline::{Cmdline, Invocation, MarketAction, PluginAction};
pub use error::{BootError, Result};
pub use market::{MarketCatalog, MarketEntry, PluginMarket};
pub use plugin::{
    Disposer, EffectError, EffectRequest, InstalledPlugin, PluginManager, PluginState,
    RecordingSink,
};
pub use preset::{Layer, Preset, PresetPatch, ProfileState};
