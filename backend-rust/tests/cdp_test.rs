use novidia_backend_rust::identity::ContextOptionsData;
use novidia_backend_rust::playground::cdp::*;
use serde_json::json;
use std::sync::{Arc, Mutex};

#[tokio::test]
async fn chromium_real_navega_avalia_e_expõe_binding() {
    let dir = temp_user_data_dir("novidia-cdp-test-");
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

    page.add_init_script("window.__initMarker = 41;").await.expect("init");

    let received = Arc::new(Mutex::new(Vec::new()));
    let received2 = received.clone();
    page.expose_binding(
        "__aurea",
        Arc::new(move |v| {
            received2.lock().unwrap().push(v);
        }),
    )
    .await
    .expect("binding");

    let html = "data:text/html;charset=utf-8,<title>Olá CDP</title><p id=x>oi</p>";
    page.goto(html, 15_000).await.expect("goto");
    assert_eq!(page.title().await, "Olá CDP");
    assert_eq!(page.evaluate("window.__initMarker + 1").await.unwrap(), json!(42));
    assert_eq!(page.evaluate("document.getElementById('x').textContent").await.unwrap(), json!("oi"));

    page.evaluate("window.__aurea(JSON.stringify({type: 'tele', n: 7}))").await.expect("call binding");
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    let got = received.lock().unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0]["type"], json!("tele"));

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
