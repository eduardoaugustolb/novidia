//! Integration tests of the configuration surfaces.

use std::path::Path;

use novidia_config::ConfigError;
use novidia_config::account::{
    Account, AccountAction, AccountActionResult, AccountPool, AccountStatus, AccountTransport,
    ApiKeyEntry, DashboardAccountsClient, LeaseOutcome, Mascot, MascotColor, MascotShape,
};
use novidia_config::credentials::{CredentialKey, CredentialStore};
use novidia_config::identity::{Identity, IdentityStore, Tone, get_or_create_anonymous_user_id};
use novidia_config::settings::{
    SandboxMode, SettingsCommand, SettingsCommandResult, SettingsField, SettingsPaths,
    SettingsScope, SettingsStore, SettingsValue, default_settings, schema,
};
use tempfile::TempDir;

fn paths(home: &Path) -> SettingsPaths {
    SettingsPaths::for_home(home)
        .with_profile(home.join("profiles").join("work").join("settings.yaml"))
        .with_session(home.join("sessions").join("s1").join("settings.yaml"))
}

async fn store(home: &Path) -> SettingsStore {
    SettingsStore::open(paths(home))
        .await
        .expect("the store opens")
}

#[tokio::test]
async fn settings_layers_merge_from_defaults_to_session() {
    let directory = TempDir::new().expect("a temporary directory");
    let home = directory.path();

    tokio::fs::write(
        home.join("settings.yaml"),
        "model: deepseek-v4-flash\ntemperature: 0.3\n",
    )
    .await
    .expect("the home document is written");
    tokio::fs::create_dir_all(home.join("profiles").join("work"))
        .await
        .expect("the profile directory exists");
    tokio::fs::write(
        home.join("profiles").join("work").join("settings.yaml"),
        "temperature: 0.9\nprovider: deepseek-api\n",
    )
    .await
    .expect("the profile document is written");

    let mut store = store(home).await;
    let resolved = store.resolved().expect("the configuration resolves");
    assert_eq!(resolved.model, "deepseek-v4-flash");
    assert_eq!(resolved.provider, "deepseek-api");
    assert!((resolved.temperature - 0.9).abs() < f32::EPSILON);
    assert_eq!(resolved.max_tokens, default_settings().max_tokens);
    assert_eq!(resolved.sandbox, SandboxMode::WorkspaceWrite);

    store
        .set(
            SettingsScope::Session,
            SettingsField::Telemetry,
            SettingsValue::Bool(true),
        )
        .await
        .expect("the session override is written");
    let resolved = store.resolved().expect("the configuration resolves");
    assert!(resolved.telemetry);

    store
        .unset(SettingsScope::Profile, SettingsField::Provider)
        .await
        .expect("the profile override is removed");
    let resolved = store.resolved().expect("the configuration resolves");
    assert_eq!(resolved.provider, "deepseek");
    assert!((resolved.temperature - 0.9).abs() < f32::EPSILON);
}

#[tokio::test]
async fn settings_writes_are_validated_and_persisted_atomically() {
    let directory = TempDir::new().expect("a temporary directory");
    let home = directory.path();
    let mut store = store(home).await;

    let failure = store
        .set(
            SettingsScope::Home,
            SettingsField::Temperature,
            SettingsValue::Float(4.0),
        )
        .await
        .expect_err("an out-of-range temperature is refused");
    assert!(matches!(failure, ConfigError::Validation { .. }));
    assert!(!home.join("settings.yaml").exists());

    store
        .set(
            SettingsScope::Home,
            SettingsField::MaxTokens,
            SettingsValue::Integer(4096),
        )
        .await
        .expect("a valid write is accepted");
    let document = tokio::fs::read_to_string(home.join("settings.yaml"))
        .await
        .expect("the home document exists");
    assert!(document.contains("maxTokens: 4096"));
    assert!(!document.contains("4.0"));

    store
        .set(
            SettingsScope::Profile,
            SettingsField::Tools,
            SettingsValue::StringList(vec!["shell".to_string(), "shell".to_string()]),
        )
        .await
        .expect_err("a duplicated tool name is refused");
}

#[tokio::test]
async fn settings_reject_unknown_fields_and_read_json_documents() {
    let directory = TempDir::new().expect("a temporary directory");
    let home = directory.path();
    tokio::fs::write(home.join("settings.yaml"), "unknownField: 1\n")
        .await
        .expect("the document is written");
    let failure = match SettingsStore::open(paths(home)).await {
        Ok(_) => panic!("an unknown field must be refused"),
        Err(error) => error,
    };
    assert!(matches!(failure, ConfigError::Parse { .. }));

    let json_home = directory.path().join("json");
    tokio::fs::create_dir_all(&json_home)
        .await
        .expect("the directory exists");
    let mut json_paths = SettingsPaths::for_home(&json_home);
    json_paths.profile = json_home
        .join("profiles")
        .join("default")
        .join("settings.json");
    let mut store = SettingsStore::open(json_paths)
        .await
        .expect("the store opens");
    store
        .set(
            SettingsScope::Profile,
            SettingsField::Model,
            SettingsValue::String("deepseek-v4-pro".to_string()),
        )
        .await
        .expect("the write is accepted");
    let document = tokio::fs::read_to_string(
        json_home
            .join("profiles")
            .join("default")
            .join("settings.json"),
    )
    .await
    .expect("the document exists");
    assert!(document.contains("\"model\""));
}

#[tokio::test]
async fn settings_commands_read_and_write() {
    let directory = TempDir::new().expect("a temporary directory");
    let home = directory.path();
    let mut store = store(home).await;

    let result = store
        .execute(SettingsCommand::Set {
            scope: SettingsScope::Home,
            field: SettingsField::Model,
            value: SettingsValue::String("deepseek-v4-flash".to_string()),
        })
        .await
        .expect("the command succeeds");
    assert_eq!(result, SettingsCommandResult::Changed(true));

    let result = store
        .execute(SettingsCommand::Get {
            field: SettingsField::Model,
        })
        .await
        .expect("the command succeeds");
    assert_eq!(
        result,
        SettingsCommandResult::Value(SettingsValue::String("deepseek-v4-flash".to_string()))
    );

    let result = store
        .execute(SettingsCommand::List {
            scope: SettingsScope::Home,
        })
        .await
        .expect("the command succeeds");
    assert_eq!(
        result,
        SettingsCommandResult::Fields(vec![SettingsField::Model])
    );

    let result = store
        .execute(SettingsCommand::Schema)
        .await
        .expect("the command succeeds");
    match result {
        SettingsCommandResult::Schema(fields) => assert_eq!(fields.len(), schema().len()),
        other => panic!("unexpected result: {other:?}"),
    }
}

#[tokio::test]
async fn settings_refuse_a_stale_write() {
    let directory = TempDir::new().expect("a temporary directory");
    let home = directory.path();
    let mut store = store(home).await;
    let revision = store.revision();
    store
        .set(
            SettingsScope::Home,
            SettingsField::Telemetry,
            SettingsValue::Bool(true),
        )
        .await
        .expect("the first write is accepted");
    let failure = store
        .set_checked(
            SettingsScope::Home,
            SettingsField::Telemetry,
            SettingsValue::Bool(false),
            Some(revision),
        )
        .await
        .expect_err("the stale write is refused");
    assert!(matches!(failure, ConfigError::Conflict { .. }));
}

#[tokio::test]
async fn credentials_are_encrypted_at_rest_and_redacted_for_display() {
    let directory = TempDir::new().expect("a temporary directory");
    let path = directory.path().join("credentials.json");
    let master = directory.path().join("master.key");
    let key = CredentialKey::new("nvidia", "default").expect("the key is valid");

    let mut store = CredentialStore::open(&path, &master)
        .await
        .expect("the store opens");
    store
        .set(&key, "nvapi-super-secret-value")
        .await
        .expect("the secret is stored");

    let document = tokio::fs::read_to_string(&path)
        .await
        .expect("the document exists");
    assert!(!document.contains("super-secret"));
    assert!(document.contains("ciphertext"));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = tokio::fs::metadata(&master)
            .await
            .expect("the master key exists")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    let secret = store
        .get(&key)
        .expect("the read succeeds")
        .expect("the secret exists");
    assert_eq!(secret, "nvapi-super-secret-value");

    let info = store.describe(&key);
    assert!(info.configured);
    let masked = info.masked.expect("a masked preview exists");
    assert!(!masked.contains("secret"));
    assert!(masked.contains("••••"));

    let reopened = CredentialStore::open(&path, &master)
        .await
        .expect("the store reopens");
    assert_eq!(
        reopened
            .get(&key)
            .expect("the read succeeds")
            .expect("the secret exists"),
        "nvapi-super-secret-value"
    );

    let mut store = reopened;
    assert!(store.unset(&key).await.expect("the removal succeeds"));
    assert!(!store.contains(&key));
}

#[tokio::test]
async fn credentials_refuse_a_foreign_master_key_and_bad_addresses() {
    let directory = TempDir::new().expect("a temporary directory");
    let path = directory.path().join("credentials.json");
    let master = directory.path().join("master.key");
    let other_master = directory.path().join("other.key");
    let key = CredentialKey::new("nvidia", "default").expect("the key is valid");

    let mut store = CredentialStore::open(&path, &master)
        .await
        .expect("the store opens");
    store
        .set(&key, "nvapi-value")
        .await
        .expect("the secret is stored");

    let foreign = CredentialStore::open(&path, &other_master)
        .await
        .expect("the store opens with another master key");
    let failure = foreign
        .get(&key)
        .expect_err("the foreign master key cannot decrypt");
    assert!(matches!(failure, ConfigError::Crypto { .. }));

    assert!(CredentialKey::parse("nvidia").is_err());
    assert!(CredentialKey::parse("NVIDIA/default").is_err());
    assert!(CredentialKey::new("nvidia", "").is_err());
}

#[tokio::test]
async fn account_pool_rotates_by_priority_and_cools_failures_down() {
    let mut pool = AccountPool::new();
    let first = Account::playground("alpha", "Alpha").expect("the account is valid");
    let second = Account::playground("beta", "Beta").expect("the account is valid");
    pool.add(first).expect("the account is added");
    pool.add(second).expect("the account is added");

    let lease_one = pool.lease(0).expect("an account is leased");
    let lease_two = pool.lease(0).expect("an account is leased");
    assert_ne!(lease_one.account_id, lease_two.account_id);

    pool.release(&lease_one, LeaseOutcome::Success { latency_ms: 100 }, 0);
    pool.release(&lease_two, LeaseOutcome::Success { latency_ms: 200 }, 0);

    pool.set_priority("beta", 5).expect("the priority is set");
    let lease = pool.lease(0).expect("an account is leased");
    assert_eq!(lease.account_id, "beta");

    pool.release(&lease, LeaseOutcome::Failure, 1_000);
    assert_eq!(
        pool.account("beta").expect("the account exists").status,
        AccountStatus::Degraded
    );
    assert!(
        pool.lease(1_000)
            .is_none_or(|lease| lease.account_id != "beta")
    );
}

#[tokio::test]
async fn account_pool_synchronizes_api_keys_and_retires_missing_ones() {
    let mut pool = AccountPool::new();
    let plan = pool.sync_api_keys(&[ApiKeyEntry {
        name: "NVIDIA_API_KEY".to_string(),
        fingerprint: Some("one".to_string()),
    }]);
    assert_eq!(plan.added, vec!["NVIDIA_API_KEY".to_string()]);
    assert_eq!(pool.accounts().len(), 1);

    let plan = pool.sync_api_keys(&[ApiKeyEntry {
        name: "NVIDIA_API_KEY".to_string(),
        fingerprint: Some("two".to_string()),
    }]);
    assert_eq!(plan.updated, vec!["NVIDIA_API_KEY".to_string()]);

    let plan = pool.sync_api_keys(&[]);
    assert_eq!(plan.removed, vec!["NVIDIA_API_KEY".to_string()]);
    assert_eq!(
        pool.account("NVIDIA_API_KEY")
            .expect("the account exists")
            .status,
        AccountStatus::Removed
    );
}

#[tokio::test]
async fn account_pool_mirrors_the_dashboard_actions() {
    let mut pool = AccountPool::new();
    let mascot =
        Mascot::new("Nori", MascotShape::Cat, MascotColor::Mint).expect("the mascot is valid");
    let result = pool
        .perform(&AccountAction::Add {
            id: "playground".to_string(),
            name: Some("Playground".to_string()),
            transport: AccountTransport::Playground,
        })
        .expect("the action succeeds");
    assert_eq!(
        result,
        AccountActionResult::Added {
            id: "playground".to_string()
        }
    );

    pool.perform(&AccountAction::Mascot {
        id: "playground".to_string(),
        mascot: mascot.clone(),
    })
    .expect("the mascot is stored");
    assert_eq!(
        pool.account("playground")
            .expect("the account exists")
            .mascot
            .clone(),
        Some(mascot.clone())
    );

    let payload = AccountAction::Mascot {
        id: "playground".to_string(),
        mascot,
    }
    .dashboard_payload();
    assert_eq!(payload["action"], "mascot");
    assert_eq!(payload["shape"], "cat");
    assert_eq!(payload["color"], "mint");

    pool.perform(&AccountAction::Rename {
        id: "playground".to_string(),
        name: "Novo".to_string(),
    })
    .expect("the account is renamed");
    assert_eq!(
        pool.account("playground").expect("the account exists").name,
        "Novo"
    );

    pool.perform(&AccountAction::Remove {
        id: "playground".to_string(),
    })
    .expect("the account is removed");
    assert_eq!(
        pool.account("playground")
            .expect("the account exists")
            .status,
        AccountStatus::Removed
    );
}

#[tokio::test]
async fn account_pool_persists_and_reloads() {
    let directory = TempDir::new().expect("a temporary directory");
    let path = directory.path().join("accounts.json");
    let mut pool = AccountPool::new();
    pool.add(Account::playground("alpha", "Alpha").expect("the account is valid"))
        .expect("the account is added");
    pool.save(&path).await.expect("the pool is written");

    let reloaded = AccountPool::load(&path).await.expect("the pool is read");
    assert_eq!(reloaded.accounts().len(), 1);
    assert_eq!(reloaded.accounts()[0].id, "alpha");
}

#[tokio::test]
async fn identity_round_trips_and_validates() {
    let directory = TempDir::new().expect("a temporary directory");
    let path = directory.path().join("identity.yaml");
    let store = IdentityStore::new(&path);

    let default = store.load().await.expect("the default identity loads");
    assert_eq!(default.name, "Nori");

    let identity = Identity::new(
        "Ada",
        "Engenheira de plataforma",
        Tone::Technical,
        "Responda com objetividade.",
        novidia_config::identity::Avatar::from_monogram("AD").expect("the avatar is valid"),
    )
    .expect("the identity is valid");
    store
        .save(&identity)
        .await
        .expect("the identity is written");

    let loaded = store.load().await.expect("the identity loads");
    assert_eq!(loaded, identity);
    assert!(loaded.system_prompt().contains("Ada"));

    let failure = Identity::new(
        "",
        "role",
        Tone::Neutral,
        "",
        novidia_config::identity::Avatar::from_monogram("A").expect("the avatar is valid"),
    )
    .expect_err("an empty name is refused");
    assert!(matches!(failure, ConfigError::Validation { .. }));
}

#[tokio::test]
async fn anonymous_user_id_is_stable_and_scoped_to_its_file() {
    let directory = TempDir::new().expect("a temporary directory");
    let path = directory.path().join(".anonymous-user-id");
    let first = get_or_create_anonymous_user_id(&path)
        .await
        .expect("the identifier is minted");
    let second = get_or_create_anonymous_user_id(&path)
        .await
        .expect("the identifier is read");
    assert_eq!(first, second);
    assert_eq!(first.as_str().len(), 36);

    let other = get_or_create_anonymous_user_id(directory.path().join("other-id"))
        .await
        .expect("the other identifier is minted");
    assert_ne!(first, other);
}

#[tokio::test]
async fn the_dashboard_client_speaks_the_proxy_protocol() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("the listener binds");
    let address = listener.local_addr().expect("the listener has an address");
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("a client connects");
        let mut buffer = vec![0u8; 4096];
        let read = stream.read(&mut buffer).await.expect("the request arrives");
        let request = String::from_utf8_lossy(&buffer[..read]).to_string();
        let body = request
            .split("\r\n\r\n")
            .nth(1)
            .unwrap_or_default()
            .to_string();
        let response = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 15\r\nConnection: close\r\n\r\n{\"ok\":true}\r\n";
        stream
            .write_all(response.as_bytes())
            .await
            .expect("the response is written");
        (request, body)
    });

    let client =
        DashboardAccountsClient::new(&format!("http://{address}")).expect("the client is valid");
    let value = client
        .send(&AccountAction::Add {
            id: "alpha".to_string(),
            name: Some("Alpha".to_string()),
            transport: AccountTransport::Playground,
        })
        .await
        .expect("the action is sent");
    assert_eq!(value["ok"], true);

    let (request, body) = server.await.expect("the server settles");
    assert!(request.starts_with("POST /dashboard/accounts HTTP/1.1"));
    assert!(request.contains("Content-Type: application/json"));
    assert_eq!(
        body,
        "{\"action\":\"add\",\"id\":\"alpha\",\"name\":\"Alpha\"}"
    );
}
