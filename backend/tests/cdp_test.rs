use ivvo_backend::identity::ContextOptionsData;
use ivvo_backend::playground::cdp::*;
use serde_json::json;
use std::sync::Arc;

fn chromium_available() -> bool {
    ivvo_backend::identity::resolve_chromium_binary(&ivvo_backend::identity::process_env())
        .is_some()
}

#[tokio::test]
async fn chromium_real_navega_avalia_e_expõe_binding() {
    if !chromium_available() {
        eprintln!("skipping: Chromium binary not found");
        return;
    }
    let dir = temp_user_data_dir("ivvo-cdp-test-");
    let browser = CdpBrowser::launch(LaunchSpec {
        executable_path: None,
        args: vec!["--no-sandbox".to_string(), "--disable-gpu".to_string()],
        headless: true,
        user_data_dir: dir.clone(),
        proxy: None,
    })
    .await
    .expect("launch chromium");

    let saved =
        json!({"origin":"https://idle.example","localStorage":[{"name":"key","value":"ação"}]});
    let state = json!({"cookies":[],"origins":[{"origin":"null","localStorage":[]},saved]});
    let ctx = browser
        .new_context(
            ContextOptionsData::default(),
            None,
            false,
            false,
            Some(&state),
        )
        .await
        .expect("context");
    let page = ctx.new_page().await.expect("page");
    assert_eq!(
        ctx.storage_state().await.unwrap()["origins"],
        json!([saved])
    );
    assert_eq!(ctx.pages().len(), 1);
    let path = dir.join("state.json");
    let mut previous = state.clone();
    previous["origins"][0]["indexedDB"] = json!([]);
    previous["origins"][1]["indexedDB"] = json!([{"name":"saved"}]);
    std::fs::write(&path, previous.to_string()).unwrap();
    ivvo_backend::playground::session::save_storage_state(&ctx, &path)
        .await
        .unwrap();
    let persisted: serde_json::Value =
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(persisted["origins"], json!([previous["origins"][1]]));

    page.add_init_script("window.__initMarker = 41;")
        .await
        .expect("init");

    let (tx, mut received) = tokio::sync::mpsc::unbounded_channel();
    page.expose_binding(
        "__aurea",
        Arc::new(move |value| {
            let _ = tx.send(value);
        }),
    )
    .await
    .expect("binding");

    let html = "data:text/html;charset=utf-8,<title>Olá CDP</title><p id=x>oi</p>";
    page.goto(html, 15_000).await.expect("goto");
    assert_eq!(page.title().await, "Olá CDP");
    assert_eq!(
        page.evaluate("window.__initMarker + 1").await.unwrap(),
        json!(42)
    );
    assert_eq!(
        page.evaluate("document.getElementById('x').textContent")
            .await
            .unwrap(),
        json!("oi")
    );

    page.evaluate("for (let n = 0; n < 1024; n++) window.__aurea(JSON.stringify({n}))")
        .await
        .expect("call binding");
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        for n in 0..1024 {
            assert_eq!(received.recv().await.unwrap()["n"], json!(n));
        }
    })
    .await
    .expect("binding events arrive in order through the full burst");

    // locator helpers
    let loc = Locator::css("#x");
    assert_eq!(page.locator_count(&loc).await, 1);
    assert!(page.locator_is_visible(&loc).await);
    assert_eq!(page.locator_input_value(&loc).await, "oi");

    // cookie round-trip via storage state
    let _ = page.close().await;
    browser.close().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn locator_por_role_encontra_textarea_e_preenche() {
    // Regressão: o ramo Predicate do locator_query_js não tinha `return`,
    // então todo locator por role (textbox do chat, botão Send) contava 0
    // e os formulários do Playground travavam em timeout de elemento.
    if !chromium_available() {
        eprintln!("skipping: Chromium binary not found");
        return;
    }
    let dir = temp_user_data_dir("ivvo-cdp-locator-test-");
    let browser = CdpBrowser::launch(LaunchSpec {
        executable_path: None,
        args: vec!["--no-sandbox".to_string(), "--disable-gpu".to_string()],
        headless: true,
        user_data_dir: dir.clone(),
        proxy: None,
    })
    .await
    .expect("launch chromium");
    let ctx = browser
        .new_context(ContextOptionsData::default(), None, false, false, None)
        .await
        .expect("context");
    let page = ctx.new_page().await.expect("page");
    let html = "data:text/html;charset=utf-8,<title>t</title><textarea aria-label=\"chat prompt\" placeholder=\"digite\"></textarea><button aria-label=\"Send\">Send</button>";
    page.goto(html, 15_000).await.expect("goto");

    let textbox = Locator::role("textbox", Some("chat prompt"), true);
    assert_eq!(page.locator_count(&textbox).await, 1);
    assert!(page.locator_is_visible(&textbox).await);
    page.locator_fill(&textbox, "olá mundo", 5_000)
        .await
        .expect("fill");
    assert_eq!(page.locator_input_value(&textbox).await, "olá mundo");

    let send = Locator::role("button", Some("Send"), true);
    assert_eq!(page.locator_count(&send).await, 1);
    page.evaluate("const b = document.querySelector('button'); b.disabled = true; window.clicks = 0; b.onclick = () => window.clicks++").await.unwrap();
    assert!(page.locator_click(&send, 100).await.is_err());
    page.evaluate("b.disabled = false; const cover = document.createElement('div'); cover.style = 'position:fixed;inset:0'; document.body.append(cover)").await.unwrap();
    assert!(page.locator_click(&send, 100).await.is_err());
    page.evaluate("cover.remove()").await.unwrap();
    page.locator_click(&send, 1000).await.unwrap();
    assert_eq!(page.evaluate("window.clicks").await.unwrap(), json!(1));

    let _ = page.close().await;
    browser.close().await;
    let _ = std::fs::remove_dir_all(&dir);
}
