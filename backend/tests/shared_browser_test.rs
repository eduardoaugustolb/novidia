use ivvo_backend::identity::LaunchBase;
use ivvo_backend::playground::session::{SharedBrowser, account_paths, save_storage_state};
use serde_json::json;

fn chromium_available() -> bool {
    ivvo_backend::identity::resolve_chromium_binary(&ivvo_backend::identity::process_env())
        .is_some()
}

/// Um único Chromium isolando contextos por conta e persistindo storage-state.
#[tokio::test]
async fn contexto_isola_e_storage_state_persiste_entre_aberturas() {
    if !chromium_available() {
        eprintln!("skipping: Chromium binary not found");
        return;
    }
    let root = std::env::temp_dir().join(format!("ivvo-shared-browser-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let paths_a = account_paths(&root.join("conta-a"));
    let paths_b = account_paths(&root.join("conta-b"));

    let shared = SharedBrowser::new(
        LaunchBase {
            headless: Some(true),
            args: vec!["--no-sandbox".to_string(), "--disable-gpu".to_string()],
            ..Default::default()
        },
        false,
    );

    let ctx_a = shared
        .open_context("conta-a", &paths_a, None)
        .await
        .expect("contexto A");
    let page_a = ctx_a.new_page().await.expect("página A");
    page_a
        .goto("data:text/html;charset=utf-8,<title>A</title>", 15_000)
        .await
        .expect("goto A");
    page_a
        .evaluate("window.__marcador = 'so-a'")
        .await
        .expect("eval A");
    assert_eq!(
        page_a.evaluate("window.__marcador").await.unwrap(),
        json!("so-a")
    );

    let ctx_b = shared
        .open_context("conta-b", &paths_b, None)
        .await
        .expect("contexto B");
    let page_b = ctx_b.new_page().await.expect("página B");
    page_b
        .goto("data:text/html;charset=utf-8,<title>B</title>", 15_000)
        .await
        .expect("goto B");
    assert_eq!(
        page_b.evaluate("typeof window.__marcador").await.unwrap(),
        json!("undefined"),
        "contexto B não enxerga estado da conta A"
    );

    let _ = page_a.close().await;
    let _ = page_b.close().await;

    save_storage_state(&ctx_a, &paths_a.storage_state)
        .await
        .expect("salvar storage A");
    assert!(
        paths_a.storage_state.is_file(),
        "storage-state.json gravado"
    );

    ctx_a.close().await;
    ctx_b.close().await;

    // reabrir a mesma conta reaproveita o arquivo persistido
    let ctx_a2 = shared
        .open_context("conta-a", &paths_a, None)
        .await
        .expect("contexto A2");
    let page_a2 = ctx_a2.new_page().await.expect("página A2");
    page_a2
        .goto("data:text/html;charset=utf-8,<title>A2</title>", 15_000)
        .await
        .expect("goto A2");
    assert_eq!(page_a2.title().await, "A2");
    let _ = page_a2.close().await;
    ctx_a2.close().await;

    shared.close().await;
    let _ = std::fs::remove_dir_all(&root);
}
