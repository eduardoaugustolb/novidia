use std::sync::Arc;

use novidia_browser::{AgentTool, BrowserTool, ComputerTool, DomainPolicy, WebFetcher, WebTool};

const FIXTURE: &str = include_str!("fixtures/page.html");

#[test]
fn extracts_title_text_and_markdown_from_fixture() {
    let extracted = novidia_browser::extract_html(FIXTURE, 100_000);
    assert_eq!(extracted.title.as_deref(), Some("Documento de teste"));
    assert!(extracted.text.contains("Olá, mundo"));
    assert!(extracted.text.contains("Item B"));
    assert!(!extracted.text.contains("window.trap"));
    assert!(extracted.markdown.contains("# Olá, mundo"));
    assert!(extracted.markdown.contains("- Item A"));
}

#[test]
fn markdown_is_bounded() {
    let extracted = novidia_browser::extract_html("<p>abcdefghij</p>", 4);
    assert!(extracted.markdown.starts_with("abcd"));
    assert!(extracted.markdown.contains("content truncated"));
}

#[tokio::test]
async fn blocks_loopback_and_private_destinations_by_default() {
    let fetcher = WebFetcher::with_defaults().expect("fetcher");
    let error = fetcher
        .fetch("http://127.0.0.1:9222/json/version")
        .await
        .expect_err("loopback must be blocked");
    assert!(matches!(
        error,
        novidia_browser::BrowserError::LocalDestination(_)
    ));

    let error = fetcher
        .fetch("http://[::1]/")
        .await
        .expect_err("IPv6 loopback must be blocked");
    assert!(matches!(
        error,
        novidia_browser::BrowserError::LocalDestination(_)
    ));

    let error = fetcher
        .fetch("http://localhost/")
        .await
        .expect_err("localhost must be blocked");
    assert!(matches!(
        error,
        novidia_browser::BrowserError::LocalDestination(_)
    ));
}

#[tokio::test]
async fn blocks_denied_domain() {
    let policy = DomainPolicy::new()
        .allow("example.com")
        .deny("secret.example.com");
    let fetcher = WebFetcher::new(Default::default(), policy).expect("fetcher");
    let error = fetcher
        .fetch("https://secret.example.com/data")
        .await
        .expect_err("denied domain must be blocked");
    assert!(matches!(
        error,
        novidia_browser::BrowserError::DomainNotAllowed(_)
    ));
}

#[tokio::test]
async fn rejects_non_http_schemes_and_embedded_credentials() {
    let fetcher = WebFetcher::with_defaults().expect("fetcher");
    let error = fetcher
        .fetch("file:///etc/passwd")
        .await
        .expect_err("file scheme must be blocked");
    assert!(matches!(
        error,
        novidia_browser::BrowserError::InvalidUrl(_)
    ));

    let error = fetcher
        .fetch("https://user:secret@example.com/")
        .await
        .expect_err("credentials must be blocked");
    assert!(matches!(
        error,
        novidia_browser::BrowserError::BlockedUrl(_)
    ));
}

#[test]
fn tool_schemas_are_valid_and_describe_actions() {
    let web = WebTool::new(Arc::new(WebFetcher::with_defaults().expect("fetcher")));
    let web_schema = web.input_schema();
    assert_eq!(web.name(), "web");
    assert_eq!(web_schema["type"], "object");
    assert!(
        web_schema["properties"]["action"]["enum"]
            .as_array()
            .expect("action enum")
            .iter()
            .any(|value| value == "fetch")
    );

    // The browser and computer tools only need a session/backend to be constructed;
    // use the schema helpers through a session backed by an unavailable backend.
    let browser_schema = novidia_browser::browser_tool_schema();
    assert!(
        browser_schema["properties"]["action"]["enum"]
            .as_array()
            .expect("action enum")
            .iter()
            .any(|value| value == "screenshot")
    );
    let computer_schema = novidia_browser::computer_tool_schema();
    assert!(
        computer_schema["properties"]["action"]["enum"]
            .as_array()
            .expect("action enum")
            .iter()
            .any(|value| value == "click")
    );
}

#[test]
fn tool_traits_are_object_safe() {
    fn assert_tool<T: AgentTool>() {}
    assert_tool::<WebTool>();
    assert_tool::<BrowserTool>();
    assert_tool::<ComputerTool>();
}

#[tokio::test]
async fn fetches_html_and_follows_redirects() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        for _ in 0..2 {
            let (mut socket, _) = listener.accept().await.expect("accept");
            let mut buffer = [0u8; 2048];
            let _ = socket.read(&mut buffer).await;
            let request = String::from_utf8_lossy(&buffer);
            let response = if request.starts_with("GET /start") {
                "HTTP/1.1 302 Found\r\nLocation: /final\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned()
            } else {
                let body = "<html><head><title>Final</title></head><body>ok</body></html>";
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
            };
            let _ = socket.write_all(response.as_bytes()).await;
            let _ = socket.shutdown().await;
        }
    });

    let policy = DomainPolicy::new().allow_local_destinations(true);
    let fetcher = WebFetcher::new(Default::default(), policy).expect("fetcher");
    let result = fetcher
        .fetch(&format!("http://{address}/start"))
        .await
        .expect("fetch");
    assert_eq!(result.status_code, 200);
    assert_eq!(result.redirects, 1);
    assert_eq!(result.content.title.as_deref(), Some("Final"));
    assert!(result.content.markdown.contains("ok"));
}

#[tokio::test]
async fn truncates_oversized_responses() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("accept");
        let mut buffer = [0u8; 2048];
        let _ = socket.read(&mut buffer).await;
        let body = "0123456789";
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nConnection: close\r\n\r\n{body}"
        );
        let _ = socket.write_all(response.as_bytes()).await;
        let _ = socket.shutdown().await;
    });

    let policy = DomainPolicy::new().allow_local_destinations(true);
    let limits = novidia_browser::FetchLimits {
        max_bytes: 4,
        ..Default::default()
    };
    let fetcher = WebFetcher::new(limits, policy).expect("fetcher");
    let result = fetcher
        .fetch(&format!("http://{address}/"))
        .await
        .expect("fetch");
    assert!(result.truncated);
    assert_eq!(result.bytes, 4);
    assert_eq!(result.content.text, "0123");
}

#[tokio::test]
#[ignore = "requires a Chromium instance with --remote-debugging-port=9222"]
async fn cdp_backend_controls_a_real_chromium() {
    use novidia_browser::{BrowserBackend, CdpBackend};

    let backend = CdpBackend::with_defaults();
    let page = backend.open_page("about:blank").await.expect("open page");
    let html = "data:text/html,<h1>CDP</h1><input id=q><button id=b onclick=\"document.title='clicked'\">go</button>";
    backend
        .navigate(page.clone(), html)
        .await
        .expect("navigate");
    backend
        .wait_for_load(page.clone(), std::time::Duration::from_secs(10))
        .await
        .expect("load");
    let content = backend
        .extract_content(page.clone())
        .await
        .expect("extract");
    assert!(content.text.contains("CDP"));
    backend
        .click(page.clone(), "#b")
        .await
        .expect("click button");
    backend
        .type_text(page.clone(), "#q", "novidia")
        .await
        .expect("type text");
    let value = backend
        .execute_script(page.clone(), "document.querySelector('#q').value")
        .await
        .expect("read value");
    assert_eq!(value.as_str(), Some("novidia"));
    let png = backend.screenshot(page.clone()).await.expect("screenshot");
    assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
    backend.close_page(page).await.expect("close page");
}
