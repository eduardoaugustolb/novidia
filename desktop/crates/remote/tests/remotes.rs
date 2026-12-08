//! Testes do catálogo de harnesses remotos e da persistência em JSON.

use novidia_remote::remotes::{RemoteEntry, RemotesRegistry};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_path(name: &str) -> PathBuf {
    let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "novidia-remote-{name}-{}-{unique}.json",
        std::process::id()
    ))
}

#[test]
fn creates_reads_updates_and_removes_entries() {
    let mut registry = RemotesRegistry::new();
    let entry = RemoteEntry::new("lab", "Laboratorio", "http://127.0.0.1:8787")
        .with_credential_ref("keychain:lab")
        .with_tags(vec!["local".to_string()]);

    registry.add(entry.clone()).expect("entry registers");
    assert_eq!(registry.len(), 1);
    assert_eq!(registry.get("lab"), Some(&entry));
    assert_eq!(registry.list_by_tag("local"), vec![entry.clone()]);

    let updated = RemoteEntry::new("lab", "Laboratorio 2", "http://127.0.0.1:8788");
    registry.update(updated.clone()).expect("entry updates");
    assert_eq!(registry.get("lab"), Some(&updated));

    let removed = registry.remove("lab").expect("entry removes");
    assert_eq!(removed, updated);
    assert!(registry.is_empty());
}

#[test]
fn refuses_a_duplicate_entry() {
    let mut registry = RemotesRegistry::new();
    let entry = RemoteEntry::new("lab", "Laboratorio", "http://127.0.0.1:8787");
    registry.add(entry.clone()).expect("entry registers");
    let error = registry.add(entry).expect_err("duplicate is refused");
    assert_eq!(error.to_string(), "remote already registered: lab");
}

#[test]
fn round_trips_through_a_file() {
    let path = temp_path("remotes");
    let mut registry = RemotesRegistry::new();
    registry
        .add(
            RemoteEntry::new("lab", "Laboratorio", "http://127.0.0.1:8787")
                .with_credential_ref("keychain:lab")
                .with_tags(vec!["local".to_string(), "fast".to_string()]),
        )
        .expect("entry registers");
    registry
        .add(RemoteEntry::new("edge", "Edge", "https://edge.example"))
        .expect("entry registers");

    registry.save(&path).expect("registry saves");

    let loaded = RemotesRegistry::load(&path).expect("registry loads");
    assert_eq!(loaded.len(), 2);
    assert_eq!(
        loaded.get("lab").map(|entry| entry.tags.clone()),
        Some(vec!["local".to_string(), "fast".to_string()])
    );
    assert_eq!(
        loaded.get("edge").map(|entry| entry.url.clone()),
        Some("https://edge.example".to_string())
    );

    std::fs::remove_file(&path).expect("temporary file is removed");
}

#[test]
fn loads_an_empty_registry_when_the_file_is_missing() {
    let path = temp_path("missing");
    let registry = RemotesRegistry::load(&path).expect("missing file yields an empty registry");
    assert!(registry.is_empty());
}
