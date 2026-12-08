//! Configuration surfaces of the NOVIDIA Harness desktop app.
//!
//! The crate owns four related responsibilities ported from the original
//! deepseek-harness packages:
//!
//! * [`settings`] — layered, schema-validated configuration (defaults →
//!   global → home → profile → session) with atomic YAML/JSON persistence.
//! * [`credentials`] — provider/service secrets encrypted at rest with a
//!   local master key, plus redacted views for user interfaces.
//! * [`account`] — the NVIDIA Playground account pool: rotation, priority,
//!   cooldown, mascots and API-key synchronization.
//! * [`identity`] — the agent profile (name, role, tone, base system prompt,
//!   avatar) and the harness-home-scoped anonymous user id.

pub mod account;
pub mod credentials;
pub mod error;
pub mod fs;
pub mod identity;
pub mod settings;

pub use account::{
    Account, AccountAction, AccountActionResult, AccountLease, AccountPool, AccountStatus,
    AccountTransport, ApiKeyEntry, DashboardAccountsClient, LeaseOutcome, Mascot, MascotColor,
    MascotShape, SyncPlan,
};
pub use credentials::{CredentialInfo, CredentialKey, CredentialStore};
pub use error::{ConfigError, Result};
pub use identity::{
    ANONYMOUS_USER_ID_FILE_NAME, AnonymousUserId, Avatar, Identity, IdentityStore, Tone,
};
pub use settings::{
    FieldKind, FieldSchema, McpServerConfig, SandboxMode, Settings, SettingsCommand,
    SettingsCommandResult, SettingsField, SettingsLayer, SettingsPaths, SettingsScope,
    SettingsStore, SettingsValue, default_settings, schema,
};
