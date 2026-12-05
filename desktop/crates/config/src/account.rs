//! The NVIDIA Playground account pool.
//!
//! The pool models the accounts the proxy rotates through: browser sessions of
//! the NVIDIA Playground and API-key routes of the NVIDIA API. Every account
//! carries a transport, a priority tier, a state, a mascot and the counters
//! the rotation needs.
//!
//! The action set mirrors the dashboard HTTP API the proxy exposes at
//! `POST /dashboard/accounts` — add, rename, remove, validate, mascot and
//! sync — so the desktop app can drive the same semantics locally and render
//! the same payloads when it talks to the proxy.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::error::{ConfigError, Result};
use crate::fs;

/// The transport an account authenticates through.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AccountTransport {
    /// A browser session of the NVIDIA Playground.
    Playground,
    /// An API key of the NVIDIA API.
    NvidiaApi,
}

impl AccountTransport {
    /// The wire name of the transport.
    pub fn as_str(self) -> &'static str {
        match self {
            AccountTransport::Playground => "playground",
            AccountTransport::NvidiaApi => "nvidia-api",
        }
    }
}

/// The state of one account.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AccountStatus {
    /// The account may serve requests.
    Active,
    /// The account was paused by the user.
    Paused,
    /// The account failed recently and is cooling down.
    Degraded,
    /// The account is being removed and leaves the rotation when it is idle.
    Retiring,
    /// The account was removed.
    Removed,
}

/// The shape of a mascot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MascotShape {
    /// A round mascot.
    Orb,
    /// A cat mascot.
    Cat,
    /// A robot mascot.
    Robot,
}

impl MascotShape {
    /// The wire name of the shape.
    pub fn as_str(self) -> &'static str {
        match self {
            MascotShape::Orb => "orb",
            MascotShape::Cat => "cat",
            MascotShape::Robot => "robot",
        }
    }

    /// Parses a wire name.
    pub fn parse(value: &str) -> Result<Self> {
        match value {
            "orb" => Ok(MascotShape::Orb),
            "cat" => Ok(MascotShape::Cat),
            "robot" => Ok(MascotShape::Robot),
            other => Err(ConfigError::validation(
                "mascot.shape",
                format!("\"{other}\" is not a mascot shape"),
            )),
        }
    }
}

/// The color of a mascot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MascotColor {
    /// Mint green.
    Mint,
    /// Blue.
    Blue,
    /// Peach.
    Peach,
    /// Lilac.
    Lilac,
}

impl MascotColor {
    /// The wire name of the color.
    pub fn as_str(self) -> &'static str {
        match self {
            MascotColor::Mint => "mint",
            MascotColor::Blue => "blue",
            MascotColor::Peach => "peach",
            MascotColor::Lilac => "lilac",
        }
    }

    /// Parses a wire name.
    pub fn parse(value: &str) -> Result<Self> {
        match value {
            "mint" => Ok(MascotColor::Mint),
            "blue" => Ok(MascotColor::Blue),
            "peach" => Ok(MascotColor::Peach),
            "lilac" => Ok(MascotColor::Lilac),
            other => Err(ConfigError::validation(
                "mascot.color",
                format!("\"{other}\" is not a mascot color"),
            )),
        }
    }
}

/// The mascot shown next to an account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mascot {
    /// Display name of the mascot.
    pub name: String,
    /// Shape of the mascot.
    pub shape: MascotShape,
    /// Color of the mascot.
    pub color: MascotColor,
}

impl Mascot {
    /// Builds a mascot, refusing an empty name and a name longer than 32
    /// characters, the same bound the dashboard applies.
    pub fn new(name: &str, shape: MascotShape, color: MascotColor) -> Result<Self> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(ConfigError::validation(
                "mascot.name",
                "the name must not be empty",
            ));
        }
        if trimmed.chars().count() > 32 {
            return Err(ConfigError::validation(
                "mascot.name",
                "the name must hold at most 32 characters",
            ));
        }
        Ok(Self {
            name: trimmed.to_string(),
            shape,
            color,
        })
    }
}

/// One NVIDIA account.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Account {
    /// Stable identifier of the account.
    pub id: String,
    /// Display name of the account.
    pub name: String,
    /// Transport the account authenticates through.
    pub transport: AccountTransport,
    /// Priority tier; the highest tier is served first.
    pub priority: u32,
    /// Current state of the account.
    pub status: AccountStatus,
    /// Mascot shown next to the account.
    #[serde(default)]
    pub mascot: Option<Mascot>,
    /// Credential service holding the API key of the account, when it has one.
    #[serde(default)]
    pub api_key_ref: Option<String>,
    /// Models the account may serve.
    #[serde(default)]
    pub models: Vec<String>,
    /// Fingerprint of the current API key, used to detect a rotated key
    /// without holding the key itself.
    #[serde(default)]
    pub api_key_fingerprint: Option<String>,
    /// Requests currently running on the account.
    #[serde(default)]
    pub in_flight: u32,
    /// Consecutive failures.
    #[serde(default)]
    pub failures: u32,
    /// Observed latency in milliseconds.
    #[serde(default)]
    pub latency_ms: Option<u64>,
    /// Moment, in milliseconds since the epoch, until which the account is
    /// degraded.
    #[serde(default)]
    pub degraded_until_ms: Option<u64>,
    /// Whether the last validation succeeded.
    #[serde(default)]
    pub authenticated: Option<bool>,
    /// Moment, in milliseconds since the epoch, of the last validation.
    #[serde(default)]
    pub last_validated_ms: Option<u64>,
}

impl Account {
    /// Builds a Playground account.
    pub fn playground(id: &str, name: &str) -> Result<Self> {
        Self::new(id, name, AccountTransport::Playground)
    }

    /// Builds an account of one transport.
    pub fn new(id: &str, name: &str, transport: AccountTransport) -> Result<Self> {
        let identifier = validate_identifier(id)?;
        Self::build(identifier, name, transport)
    }

    /// Builds an API-key account, whose identifier follows the environment
    /// variable grammar (`NVIDIA_API_KEY`) instead of the dashboard grammar.
    pub fn for_api_key(name: &str) -> Result<Self> {
        let identifier = validate_api_key_name(name)?;
        Self::build(identifier, name, AccountTransport::NvidiaApi)
    }

    fn build(id: String, name: &str, transport: AccountTransport) -> Result<Self> {
        let display_name = name.trim();
        if display_name.is_empty() {
            return Err(ConfigError::validation(
                "account.name",
                "the name must not be empty",
            ));
        }
        Ok(Self {
            id,
            name: display_name.to_string(),
            transport,
            priority: 0,
            status: AccountStatus::Active,
            mascot: None,
            api_key_ref: None,
            models: Vec::new(),
            api_key_fingerprint: None,
            in_flight: 0,
            failures: 0,
            latency_ms: None,
            degraded_until_ms: None,
            authenticated: None,
            last_validated_ms: None,
        })
    }
}

/// Validates an account identifier the way the dashboard does.
fn validate_identifier(id: &str) -> Result<String> {
    let mut characters = id.chars();
    let first = characters.next();
    let valid = match first {
        Some(first) if first.is_ascii_lowercase() || first.is_ascii_digit() => {
            id.chars().count() <= 64
                && id.chars().all(|character| {
                    character.is_ascii_lowercase()
                        || character.is_ascii_digit()
                        || character == '_'
                        || character == '-'
                })
        }
        _ => false,
    };
    if !valid {
        return Err(ConfigError::validation(
            "account.id",
            "an account id starts with a lowercase letter or digit and holds at most 64 lowercase characters, digits, '-' or '_'",
        ));
    }
    Ok(id.to_string())
}

/// Validates the name of an environment variable holding an API key.
fn validate_api_key_name(name: &str) -> Result<String> {
    let valid = !name.is_empty()
        && name.len() <= 64
        && name.chars().next().is_some_and(|first| {
            first.is_ascii_uppercase()
                || first.is_ascii_lowercase()
                || first.is_ascii_digit()
                || first == '_'
        })
        && name.chars().all(|character| {
            character.is_ascii_alphanumeric() || character == '_' || character == '-'
        });
    if !valid {
        return Err(ConfigError::validation(
            "account.id",
            "an API key account names a valid environment variable",
        ));
    }
    Ok(name.to_string())
}

/// One API key found in the environment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiKeyEntry {
    /// Name of the environment variable holding the key.
    pub name: String,
    /// Fingerprint of the key, used to detect rotation without exposing it.
    #[serde(default)]
    pub fingerprint: Option<String>,
}

/// What a key synchronization changed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncPlan {
    /// Accounts added for new keys.
    pub added: Vec<String>,
    /// Accounts whose key changed.
    pub updated: Vec<String>,
    /// Accounts removed because their key disappeared.
    pub removed: Vec<String>,
    /// Accounts that leave the rotation only when their requests finish.
    pub retiring: Vec<String>,
    /// Accounts whose key did not change.
    pub unchanged: Vec<String>,
}

/// How a leased account behaved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeaseOutcome {
    /// The request succeeded.
    Success {
        /// Observed latency in milliseconds.
        latency_ms: u64,
    },
    /// The request failed.
    Failure,
}

/// A lease of one account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountLease {
    /// The leased account.
    pub account_id: String,
    /// Identifier of the lease, unique inside the pool.
    pub lease_id: u64,
}

/// One account-management action, mirroring the dashboard HTTP API.
#[derive(Debug, Clone, PartialEq)]
pub enum AccountAction {
    /// Add an account.
    Add {
        /// Identifier of the new account.
        id: String,
        /// Display name of the new account.
        name: Option<String>,
        /// Transport of the new account.
        transport: AccountTransport,
    },
    /// Rename an account.
    Rename {
        /// Identifier of the account.
        id: String,
        /// New display name.
        name: String,
    },
    /// Remove an account.
    Remove {
        /// Identifier of the account.
        id: String,
    },
    /// Validate the session of an account.
    Validate {
        /// Identifier of the account.
        id: String,
    },
    /// Set the mascot of an account.
    Mascot {
        /// Identifier of the account.
        id: String,
        /// The new mascot.
        mascot: Mascot,
    },
    /// Synchronize the pool with the API keys found in the environment.
    Sync {
        /// The inventory of keys.
        keys: Vec<ApiKeyEntry>,
    },
}

impl AccountAction {
    /// The payload the proxy expects at `POST /dashboard/accounts`.
    pub fn dashboard_payload(&self) -> serde_json::Value {
        match self {
            AccountAction::Add { id, name, .. } => {
                let mut payload = serde_json::json!({ "action": "add", "id": id });
                if let Some(name) = name {
                    payload["name"] = serde_json::Value::String(name.clone());
                }
                payload
            }
            AccountAction::Rename { id, name } => {
                serde_json::json!({ "action": "rename", "id": id, "name": name })
            }
            AccountAction::Remove { id } => serde_json::json!({ "action": "remove", "id": id }),
            AccountAction::Validate { id } => serde_json::json!({ "action": "validate", "id": id }),
            AccountAction::Mascot { id, mascot } => serde_json::json!({
                "action": "mascot",
                "id": id,
                "name": mascot.name,
                "shape": mascot.shape.as_str(),
                "color": mascot.color.as_str(),
            }),
            AccountAction::Sync { .. } => serde_json::json!({ "action": "sync" }),
        }
    }
}

/// The outcome of one account action.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum AccountActionResult {
    /// The account was added.
    Added {
        /// Identifier of the account.
        id: String,
    },
    /// The account was renamed.
    Renamed {
        /// Previous name.
        from: String,
        /// New name.
        to: String,
    },
    /// The account was removed.
    Removed {
        /// Identifier of the account.
        id: String,
    },
    /// The account was validated.
    Validated {
        /// Identifier of the account.
        id: String,
        /// Whether the session authenticated.
        authenticated: bool,
    },
    /// The mascot was set.
    Mascot {
        /// Identifier of the account.
        id: String,
    },
    /// The pool was synchronized with the API keys.
    Synced(SyncPlan),
}

/// The pool of NVIDIA accounts.
#[derive(Debug, Default)]
pub struct AccountPool {
    accounts: Vec<Account>,
    cursor: usize,
    next_lease_id: u64,
    cooldown_penalty_ms: u64,
}

impl AccountPool {
    /// Builds an empty pool.
    pub fn new() -> Self {
        Self {
            accounts: Vec::new(),
            cursor: 0,
            next_lease_id: 1,
            cooldown_penalty_ms: 5_000,
        }
    }

    /// Every account, in insertion order.
    pub fn accounts(&self) -> &[Account] {
        &self.accounts
    }

    /// One account by identifier.
    pub fn account(&self, id: &str) -> Option<&Account> {
        self.accounts.iter().find(|account| account.id == id)
    }

    /// Adds an account.
    pub fn add(&mut self, account: Account) -> Result<()> {
        if self
            .accounts
            .iter()
            .any(|existing| existing.id == account.id)
        {
            return Err(ConfigError::validation(
                "account.id",
                format!("an account named \"{}\" already exists", account.id),
            ));
        }
        self.accounts.push(account);
        Ok(())
    }

    /// Renames an account.
    pub fn rename(&mut self, id: &str, name: &str) -> Result<String> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(ConfigError::validation(
                "account.name",
                "the name must not be empty",
            ));
        }
        if trimmed.chars().count() > 64 {
            return Err(ConfigError::validation(
                "account.name",
                "the name must hold at most 64 characters",
            ));
        }
        let account = self.account_mut(id)?;
        let previous = account.name.clone();
        account.name = trimmed.to_string();
        Ok(previous)
    }

    /// Removes an account.
    ///
    /// An account with requests in flight is retired: it leaves the rotation
    /// immediately but stays visible until it becomes idle.
    pub fn remove(&mut self, id: &str) -> Result<()> {
        let account = self.account_mut(id)?;
        if account.in_flight > 0 {
            account.status = AccountStatus::Retiring;
        } else {
            account.status = AccountStatus::Removed;
        }
        Ok(())
    }

    /// Sets the state of an account.
    pub fn set_status(&mut self, id: &str, status: AccountStatus) -> Result<()> {
        let account = self.account_mut(id)?;
        account.status = status;
        if status == AccountStatus::Active {
            account.failures = 0;
            account.degraded_until_ms = None;
        }
        Ok(())
    }

    /// Sets the priority tier of an account.
    pub fn set_priority(&mut self, id: &str, priority: u32) -> Result<()> {
        self.account_mut(id)?.priority = priority;
        Ok(())
    }

    /// Sets the mascot of an account.
    pub fn set_mascot(&mut self, id: &str, mascot: Mascot) -> Result<()> {
        self.account_mut(id)?.mascot = Some(mascot);
        Ok(())
    }

    /// Records the outcome of a validation.
    pub fn validate(&mut self, id: &str, authenticated: bool, now_ms: u64) -> Result<()> {
        let penalty = self.cooldown_penalty_ms;
        let account = self.account_mut(id)?;
        account.authenticated = Some(authenticated);
        account.last_validated_ms = Some(now_ms);
        if !authenticated {
            account.status = AccountStatus::Degraded;
            account.degraded_until_ms = Some(now_ms.saturating_add(penalty));
        } else if account.status != AccountStatus::Paused
            && account.status != AccountStatus::Retiring
        {
            account.status = AccountStatus::Active;
            account.degraded_until_ms = None;
            account.failures = 0;
        }
        Ok(())
    }

    /// Leases the next account that may serve a request.
    ///
    /// Accounts of the highest priority tier are served first; inside a tier
    /// the pool rotates. Accounts that are paused, retiring, removed or still
    /// cooling down are skipped.
    pub fn lease(&mut self, now_ms: u64) -> Option<AccountLease> {
        let candidates: Vec<usize> = self
            .accounts
            .iter()
            .enumerate()
            .filter(|(_, account)| self.is_servable(account, now_ms))
            .map(|(index, _)| index)
            .collect();
        if candidates.is_empty() {
            return None;
        }
        let best_priority = candidates
            .iter()
            .map(|index| self.accounts[*index].priority)
            .max()?;
        let tier: Vec<usize> = candidates
            .into_iter()
            .filter(|index| self.accounts[*index].priority == best_priority)
            .collect();
        let position = self.cursor % tier.len();
        let chosen = tier[position];
        self.cursor = (self.cursor + 1) % tier.len();
        let account = &mut self.accounts[chosen];
        account.in_flight = account.in_flight.saturating_add(1);
        let lease_id = self.next_lease_id;
        self.next_lease_id = self.next_lease_id.wrapping_add(1);
        Some(AccountLease {
            account_id: account.id.clone(),
            lease_id,
        })
    }

    /// Settles a lease.
    pub fn release(&mut self, lease: &AccountLease, outcome: LeaseOutcome, now_ms: u64) {
        let Some(account) = self
            .accounts
            .iter_mut()
            .find(|account| account.id == lease.account_id)
        else {
            return;
        };
        account.in_flight = account.in_flight.saturating_sub(1);
        match outcome {
            LeaseOutcome::Success { latency_ms } => {
                account.failures = 0;
                account.degraded_until_ms = None;
                account.latency_ms = Some(match account.latency_ms {
                    Some(previous) => (previous * 7 + latency_ms * 3) / 10,
                    None => latency_ms,
                });
                if account.status == AccountStatus::Degraded {
                    account.status = AccountStatus::Active;
                }
            }
            LeaseOutcome::Failure => {
                account.failures = account.failures.saturating_add(1);
                let penalty = if account.failures <= 2 {
                    self.cooldown_penalty_ms
                } else {
                    (15_000u64.saturating_mul(u64::from(account.failures))).min(60_000)
                };
                account.degraded_until_ms = Some(now_ms.saturating_add(penalty));
                if account.status != AccountStatus::Retiring
                    && account.status != AccountStatus::Paused
                {
                    account.status = AccountStatus::Degraded;
                }
            }
        }
        if account.status == AccountStatus::Retiring && account.in_flight == 0 {
            account.status = AccountStatus::Removed;
        }
    }

    /// Synchronizes the pool with the API keys found in the environment.
    ///
    /// New keys become API accounts, changed keys are updated, and accounts
    /// whose key disappeared are retired — or removed right away when they are
    /// idle.
    pub fn sync_api_keys(&mut self, inventory: &[ApiKeyEntry]) -> SyncPlan {
        let mut plan = SyncPlan::default();
        let known: BTreeSet<&str> = inventory.iter().map(|entry| entry.name.as_str()).collect();

        let existing: Vec<(usize, String, Option<String>)> = self
            .accounts
            .iter()
            .enumerate()
            .filter(|(_, account)| account.transport == AccountTransport::NvidiaApi)
            .filter(|(_, account)| account.status != AccountStatus::Removed)
            .map(|(index, account)| {
                (
                    index,
                    account.id.clone(),
                    account.api_key_fingerprint.clone(),
                )
            })
            .collect();

        for (index, id, fingerprint) in existing {
            if !known.contains(id.as_str()) {
                let account = &mut self.accounts[index];
                if account.in_flight > 0 {
                    account.status = AccountStatus::Retiring;
                    plan.retiring.push(id);
                } else {
                    account.status = AccountStatus::Removed;
                    plan.removed.push(id);
                }
                continue;
            }
            let Some(entry) = inventory.iter().find(|entry| entry.name == id) else {
                continue;
            };
            if account_fingerprint_changed(fingerprint.as_deref(), entry.fingerprint.as_deref()) {
                self.accounts[index].api_key_fingerprint = entry.fingerprint.clone();
                plan.updated.push(id);
            } else {
                plan.unchanged.push(id);
            }
        }

        for entry in inventory {
            let known_account = self.accounts.iter().any(|account| {
                account.id == entry.name && account.status != AccountStatus::Removed
            });
            if known_account {
                continue;
            }
            let Ok(mut account) = Account::for_api_key(&entry.name) else {
                continue;
            };
            account.api_key_ref = Some(entry.name.clone());
            account.api_key_fingerprint = entry.fingerprint.clone();
            self.accounts.push(account);
            plan.added.push(entry.name.clone());
        }

        plan.added.sort();
        plan.updated.sort();
        plan.removed.sort();
        plan.retiring.sort();
        plan.unchanged.sort();
        plan
    }

    /// Executes one account action.
    pub fn perform(&mut self, action: &AccountAction) -> Result<AccountActionResult> {
        match action {
            AccountAction::Add {
                id,
                name,
                transport,
            } => {
                let display_name = name.clone().unwrap_or_else(|| id.clone());
                let account = Account::new(id, &display_name, *transport)?;
                self.add(account)?;
                Ok(AccountActionResult::Added { id: id.clone() })
            }
            AccountAction::Rename { id, name } => {
                let previous = self.rename(id, name)?;
                Ok(AccountActionResult::Renamed {
                    from: previous,
                    to: name.clone(),
                })
            }
            AccountAction::Remove { id } => {
                self.remove(id)?;
                Ok(AccountActionResult::Removed { id: id.clone() })
            }
            AccountAction::Validate { id } => {
                let authenticated = self
                    .account(id)
                    .and_then(|account| account.authenticated)
                    .unwrap_or(false);
                Ok(AccountActionResult::Validated {
                    id: id.clone(),
                    authenticated,
                })
            }
            AccountAction::Mascot { id, mascot } => {
                self.set_mascot(id, mascot.clone())?;
                Ok(AccountActionResult::Mascot { id: id.clone() })
            }
            AccountAction::Sync { keys } => {
                let plan = self.sync_api_keys(keys);
                Ok(AccountActionResult::Synced(plan))
            }
        }
    }

    /// Writes the pool to a JSON document.
    pub async fn save(&self, path: impl AsRef<Path>) -> Result<()> {
        let path = path.as_ref();
        let text = serde_json::to_string_pretty(self.accounts()).map_err(|error| {
            ConfigError::Serialize {
                what: path.display().to_string(),
                message: error.to_string(),
            }
        })?;
        fs::write_atomic(path, &text, 0o600).await
    }

    /// Reads a pool from a JSON document.
    pub async fn load(path: impl AsRef<Path>) -> Result<Self> {
        let path: PathBuf = path.as_ref().to_path_buf();
        let mut pool = AccountPool::new();
        let Some(text) = fs::read_optional(&path).await? else {
            return Ok(pool);
        };
        if text.trim().is_empty() {
            return Ok(pool);
        }
        let accounts: Vec<Account> =
            serde_json::from_str(&text).map_err(|error| ConfigError::Parse {
                path: path.clone(),
                message: error.to_string(),
            })?;
        for account in accounts {
            pool.add(account)?;
        }
        Ok(pool)
    }

    fn is_servable(&self, account: &Account, now_ms: u64) -> bool {
        match account.status {
            AccountStatus::Active => {}
            AccountStatus::Degraded => {
                if account
                    .degraded_until_ms
                    .is_some_and(|until| now_ms < until)
                {
                    return false;
                }
            }
            AccountStatus::Paused | AccountStatus::Retiring | AccountStatus::Removed => {
                return false;
            }
        }
        true
    }

    fn account_mut(&mut self, id: &str) -> Result<&mut Account> {
        self.accounts
            .iter_mut()
            .find(|account| account.id == id)
            .ok_or_else(|| ConfigError::NotFound {
                kind: "account",
                id: id.to_string(),
            })
    }
}

/// Whether the stored fingerprint differs from the one just observed.
fn account_fingerprint_changed(stored: Option<&str>, observed: Option<&str>) -> bool {
    match (stored, observed) {
        (None, None) => false,
        (None, Some(_)) => true,
        (Some(_), None) => false,
        (Some(stored), Some(observed)) => stored != observed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_identifiers_follow_the_dashboard_grammar() {
        assert!(Account::playground("alpha", "Alpha").is_ok());
        assert!(Account::playground("Alpha", "Alpha").is_err());
        assert!(Account::playground("", "Alpha").is_err());
        assert!(Account::for_api_key("NVIDIA_API_KEY").is_ok());
    }

    #[test]
    fn dashboard_payloads_match_the_proxy_shape() {
        let action = AccountAction::Add {
            id: "alpha".to_string(),
            name: Some("Alpha".to_string()),
            transport: AccountTransport::Playground,
        };
        let payload = action.dashboard_payload();
        assert_eq!(payload["action"], "add");
        assert_eq!(payload["id"], "alpha");
        assert_eq!(payload["name"], "Alpha");
    }
}

/// A tiny client of the dashboard HTTP API the proxy exposes.
///
/// The pool semantics live in [`AccountPool`]; this client speaks the same
/// action set over the wire, so the desktop app may drive either the local
/// pool or the running proxy with the same values.
#[derive(Debug, Clone)]
pub struct DashboardAccountsClient {
    origin: String,
    authority: String,
    path: String,
    timeout: Duration,
}

impl DashboardAccountsClient {
    /// Builds a client for one proxy origin, for instance
    /// `http://127.0.0.1:8787`.
    pub fn new(origin: &str) -> Result<Self> {
        let trimmed = origin.trim().trim_end_matches('/');
        let rest = trimmed.strip_prefix("http://").ok_or_else(|| {
            ConfigError::validation(
                "dashboard.origin",
                "the proxy origin must start with http://",
            )
        })?;
        if rest.is_empty() || rest.contains('/') {
            return Err(ConfigError::validation(
                "dashboard.origin",
                "the proxy origin must be a host and a port without a path",
            ));
        }
        Ok(Self {
            origin: trimmed.to_string(),
            authority: rest.to_string(),
            path: "/dashboard/accounts".to_string(),
            timeout: Duration::from_secs(30),
        })
    }

    /// The origin the client talks to.
    pub fn origin(&self) -> &str {
        &self.origin
    }

    /// Replaces the request deadline.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Sends one action and returns the parsed response body.
    pub async fn send(&self, action: &AccountAction) -> Result<serde_json::Value> {
        let payload = action.dashboard_payload();
        let body = serde_json::to_vec(&payload).map_err(|error| ConfigError::Serialize {
            what: "dashboard request".to_string(),
            message: error.to_string(),
        })?;
        let request = format!(
            "POST {path} HTTP/1.1\r\nHost: {authority}\r\nContent-Type: application/json\r\nOrigin: {origin}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n",
            path = self.path,
            authority = self.authority,
            origin = self.origin,
            length = body.len(),
        );
        let response = tokio::time::timeout(self.timeout, async {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let mut stream = tokio::net::TcpStream::connect(&self.authority)
                .await
                .map_err(|error| ConfigError::io(&self.authority, error))?;
            stream
                .write_all(request.as_bytes())
                .await
                .map_err(|error| ConfigError::io(&self.authority, error))?;
            stream
                .write_all(&body)
                .await
                .map_err(|error| ConfigError::io(&self.authority, error))?;
            let mut response = Vec::new();
            stream
                .read_to_end(&mut response)
                .await
                .map_err(|error| ConfigError::io(&self.authority, error))?;
            Ok::<Vec<u8>, ConfigError>(response)
        })
        .await
        .map_err(|_| {
            ConfigError::validation("dashboard.origin", "the proxy did not answer in time")
        })??;
        parse_dashboard_response(&response)
    }
}

/// Parses one HTTP response of the dashboard API.
fn parse_dashboard_response(raw: &[u8]) -> Result<serde_json::Value> {
    let text = String::from_utf8_lossy(raw);
    let (head, body) = text.split_once("\r\n\r\n").ok_or_else(|| {
        ConfigError::validation("dashboard.response", "the proxy sent a truncated response")
    })?;
    let status = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| {
            ConfigError::validation("dashboard.response", "the proxy sent no HTTP status")
        })?;
    let value = serde_json::from_str::<serde_json::Value>(body.trim())
        .unwrap_or_else(|_| serde_json::json!({ "ok": status < 400, "error": body.trim() }));
    if !(200..300).contains(&status) {
        let message = value
            .get("error")
            .and_then(|error| error.as_str())
            .unwrap_or("the proxy refused the action");
        return Err(ConfigError::validation(
            "dashboard.response",
            format!("HTTP {status}: {message}"),
        ));
    }
    Ok(value)
}
