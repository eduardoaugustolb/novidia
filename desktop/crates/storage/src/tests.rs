use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::json;

use crate::blob::{AssetStore, BlobStore};
use crate::extension::{Extension, ExtensionEvent, ExtensionOutcome, ExtensionRegistry};
use crate::kv::KvStore;
use crate::queue::{Queue, RetryOutcome};
use crate::util::{
    Cancellable, CancellationToken, IdGenerator, RateLimiter, RetryPolicy, calculate_backoff,
    glob_files, glob_match, retry,
};

fn temp_dir(label: &str) -> PathBuf {
    let path =
        std::env::temp_dir().join(format!("novidia-storage-{label}-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&path).expect("create temporary test directory");
    path
}

#[test]
fn kv_store_persists_namespaces_and_lists_prefixes() -> Result<(), Box<dyn std::error::Error>> {
    let root = temp_dir("kv-persist");
    let store = KvStore::new(&root)?;
    store.set("cache", "alpha", json!({"value": 1}), None)?;
    store.set("cache", "alpine", json!(2), None)?;
    store.set("other", "alpha", json!(3), None)?;

    let reopened = KvStore::new(&root)?;
    assert_eq!(reopened.get("cache", "alpha")?, Some(json!({"value": 1})));
    let listed = reopened.list_prefix("cache", "alp")?;
    assert_eq!(listed.len(), 2);
    assert!(reopened.remove("cache", "alpha")?);
    assert!(!reopened.remove("cache", "alpha")?);
    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn kv_store_expires_ttl_entries() -> Result<(), Box<dyn std::error::Error>> {
    let root = temp_dir("kv-ttl");
    let store = KvStore::new(&root)?;
    store.set(
        "cache",
        "temporary",
        json!(true),
        Some(Duration::from_millis(1)),
    )?;
    std::thread::sleep(Duration::from_millis(5));
    assert_eq!(store.get("cache", "temporary")?, None);
    assert!(store.list_prefix("cache", "")?.is_empty());
    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn kv_store_serializes_concurrent_writes_atomically() -> Result<(), Box<dyn std::error::Error>> {
    let root = temp_dir("kv-concurrent");
    let store = Arc::new(KvStore::new(&root)?);
    let mut handles = Vec::new();
    for index in 0..16 {
        let store = Arc::clone(&store);
        handles.push(std::thread::spawn(move || {
            store.set("shared", &format!("key-{index}"), json!(index), None)
        }));
    }
    for handle in handles {
        handle.join().expect("writer thread")?;
    }
    let listed = store.list_prefix("shared", "key-")?;
    assert_eq!(listed.len(), 16);
    let data_path = root.join("namespaces").join("shared.json");
    let bytes = fs::read(data_path)?;
    let parsed: serde_json::Value = serde_json::from_slice(&bytes)?;
    assert_eq!(
        parsed["entries"].as_object().map(serde_json::Map::len),
        Some(16)
    );
    let temporaries = fs::read_dir(root.join("namespaces"))?
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
        .count();
    assert_eq!(temporaries, 0);
    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn blob_store_deduplicates_and_removes_orphans() -> Result<(), Box<dyn std::error::Error>> {
    let root = temp_dir("blob");
    let blobs = BlobStore::new(root.join("blobs"))?;
    let first = blobs.put(b"same content")?;
    let second = blobs.put(b"same content")?;
    assert_eq!(first.hash, second.hash);
    assert_eq!(blobs.get(&first.hash)?, b"same content");
    let orphan = blobs.put(b"unreferenced")?;
    let mut referenced = BTreeSet::new();
    referenced.insert(first.hash.clone());
    assert_eq!(blobs.remove_orphans(&referenced)?, 1);
    assert!(blobs.contains(&first.hash));
    assert!(!blobs.contains(&orphan.hash));
    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn asset_store_tracks_shared_blob_references() -> Result<(), Box<dyn std::error::Error>> {
    let root = temp_dir("assets");
    let assets = AssetStore::new(&root)?;
    let first = assets.put("one", b"shared")?;
    let second = assets.put("two", b"shared")?;
    assert_eq!(first.hash, second.hash);
    assets.delete("one")?;
    assert_eq!(assets.remove_orphans()?, 0);
    assert!(assets.blob_store().contains(&first.hash));
    assets.delete("two")?;
    assert_eq!(assets.remove_orphans()?, 1);
    assert!(!assets.blob_store().contains(&first.hash));
    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn queue_retries_with_backoff_then_dead_letters() -> Result<(), Box<dyn std::error::Error>> {
    let root = temp_dir("queue");
    let queue = Queue::new(&root, "tasks", 2, Duration::ZERO)?;
    queue.push("task-1", json!({"command": "build"}))?;
    assert_eq!(queue.peek()?.map(|item| item.id), Some("task-1".to_owned()));
    let popped = queue.pop()?.expect("pop item");
    assert_eq!(popped.attempts, 0);
    assert_eq!(queue.retry("task-1")?, RetryOutcome::Requeued);
    assert!(queue.pop()?.is_some());
    assert_eq!(queue.retry("task-1")?, RetryOutcome::DeadLettered);
    assert!(queue.pop()?.is_none());
    assert_eq!(queue.dead_letters()?.len(), 1);
    assert_eq!(queue.dead_letters()?[0].item.id, "task-1");

    let reopened = Queue::new(&root, "tasks", 2, Duration::ZERO)?;
    assert_eq!(reopened.dead_letters()?.len(), 1);
    fs::remove_dir_all(root)?;
    Ok(())
}

struct RecordingExtension {
    name: String,
    priority: i32,
    calls: Arc<Mutex<Vec<String>>>,
}

impl Extension for RecordingExtension {
    fn name(&self) -> &str {
        &self.name
    }

    fn priority(&self) -> i32 {
        self.priority
    }

    fn handle(
        &self,
        _event: &ExtensionEvent,
    ) -> Result<ExtensionOutcome, crate::extension::ExtensionError> {
        self.calls
            .lock()
            .expect("calls lock")
            .push(self.name.clone());
        Ok(ExtensionOutcome::default())
    }
}

#[test]
fn extension_registry_dispatches_by_priority_and_honors_disable()
-> Result<(), Box<dyn std::error::Error>> {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let mut registry = ExtensionRegistry::new();
    let low = registry.register(Arc::new(RecordingExtension {
        name: "low".to_owned(),
        priority: 1,
        calls: Arc::clone(&calls),
    }))?;
    registry.register(Arc::new(RecordingExtension {
        name: "high".to_owned(),
        priority: 10,
        calls: Arc::clone(&calls),
    }))?;

    let outcomes = registry.dispatch(&ExtensionEvent::Custom {
        name: "ping".to_owned(),
        payload: json!({}),
    })?;
    assert_eq!(outcomes.len(), 2);
    assert_eq!(*calls.lock().expect("calls lock"), vec!["high", "low"]);

    registry.disable(low)?;
    calls.lock().expect("calls lock").clear();
    assert_eq!(
        registry
            .dispatch(&ExtensionEvent::Custom {
                name: "ping".to_owned(),
                payload: json!({}),
            })?
            .len(),
        1
    );
    assert_eq!(*calls.lock().expect("calls lock"), vec!["high"]);
    registry.enable(low)?;
    assert!(registry.is_enabled(low)?);
    Ok(())
}

#[test]
fn retry_backoff_is_exponential_and_bounded() {
    let base = Duration::from_millis(100);
    assert_eq!(
        calculate_backoff(1, base, Duration::from_secs(1), 0.0, 0.5),
        base
    );
    assert_eq!(
        calculate_backoff(2, base, Duration::from_secs(1), 0.0, 0.5),
        Duration::from_millis(200)
    );
    assert_eq!(
        calculate_backoff(9, base, Duration::from_secs(1), 0.0, 0.5),
        Duration::from_secs(1)
    );
    let jittered = calculate_backoff(1, base, Duration::from_secs(1), 0.5, 1.0);
    assert_eq!(jittered, Duration::from_millis(150));
}

#[tokio::test]
async fn retry_stops_after_max_attempts() -> Result<(), Box<dyn std::error::Error>> {
    let attempts = Arc::new(Mutex::new(0));
    let observed = Arc::clone(&attempts);
    let policy = RetryPolicy {
        max_attempts: 3,
        base_delay: Duration::from_millis(1),
        max_delay: Duration::from_millis(10),
        jitter_ratio: 0.0,
    };
    let result: Result<(), &str> = retry(&policy, move |attempt| {
        let observed = Arc::clone(&observed);
        async move {
            *observed.lock().expect("attempts lock") = attempt;
            Err("failed")
        }
    })
    .await;
    assert_eq!(result, Err("failed"));
    assert_eq!(*attempts.lock().expect("attempts lock"), 3);
    Ok(())
}

#[tokio::test]
async fn rate_limiter_uses_token_bucket() -> Result<(), Box<dyn std::error::Error>> {
    let limiter = RateLimiter::new(2, 100);
    assert!(limiter.try_acquire().await);
    assert!(limiter.try_acquire().await);
    assert!(!limiter.try_acquire().await);
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(limiter.try_acquire().await);
    Ok(())
}

#[tokio::test]
async fn cancellation_token_awakes_waiters() -> Result<(), Box<dyn std::error::Error>> {
    let token = CancellationToken::new();
    let child = token.child();
    let waiter = tokio::spawn(async move {
        child.cancelled().await;
    });
    tokio::time::sleep(Duration::from_millis(5)).await;
    token.cancel();
    waiter.await?;
    assert!(token.is_cancelled());
    Ok(())
}

#[test]
fn ids_are_unique_and_glob_matches_files() -> Result<(), Box<dyn std::error::Error>> {
    let generator = IdGenerator::new("session");
    let first = generator.next();
    let second = generator.next();
    assert_ne!(first, second);
    assert!(first.starts_with("session-"));

    let root = temp_dir("glob");
    fs::create_dir_all(root.join("src"))?;
    fs::write(root.join("src").join("main.rs"), "")?;
    fs::write(root.join("readme.md"), "")?;
    assert!(glob_match("src/**/*.rs", "src/main.rs"));
    assert!(glob_match("**/*.md", "readme.md"));
    let matches = glob_files(&root, "**/*.rs")?;
    assert_eq!(matches, vec![root.join("src").join("main.rs")]);
    fs::remove_dir_all(root)?;
    Ok(())
}

#[allow(dead_code)]
fn is_file(path: &Path) -> bool {
    path.is_file()
}
