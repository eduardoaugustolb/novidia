use std::time::Duration;

use novidia_lsp::SpillStore;
use tempfile::tempdir;

#[tokio::test]
async fn spills_and_reads_content_with_integrity_metadata() {
    let root = tempdir().expect("temporary spill root");
    let store = SpillStore::with_root(root.path()).with_ttl(Duration::from_secs(60));
    let content = "large command output\nwith multiple lines";
    let reference = store
        .spill_text("command output.log", content)
        .await
        .expect("spill");
    assert_eq!(reference.bytes, content.len() as u64);
    assert_eq!(reference.hash.len(), 64);
    assert_eq!(store.read(&reference).await.expect("read"), content);
    store.remove(&reference).await.expect("remove");
    assert!(store.read(&reference).await.is_err());
}
