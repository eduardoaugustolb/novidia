use ivvo_backend::identity::ContextOptionsData;
use ivvo_backend::playground::cdp::*;
use std::time::Duration;

/// PID do Chromium filho direto deste processo de teste (o `CdpBrowser::launch`
/// spawna o binário como filho). Usado para simular o usuário fechando a
/// janela_janela/janela do navegador no meio de uma espera.
fn chromium_child_pid() -> Option<i64> {
    let me = std::process::id() as i64;
    for entry in std::fs::read_dir("/proc").ok()? {
        let Ok(entry) = entry else { continue };
        let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else {
            continue;
        };
        let Some(close) = stat.rfind(')') else {
            continue;
        };
        let rest: Vec<&str> = stat[close + 2..].split_whitespace().collect();
        // rest[0]=state, rest[1]=ppid
        if rest.get(1).and_then(|s| s.parse::<i64>().ok()) == Some(me) {
            if let Ok(pid) = entry.file_name().to_string_lossy().parse::<i64>() {
                return Some(pid);
            }
        }
    }
    None
}

fn chromium_available() -> bool {
    ivvo_backend::identity::resolve_chromium_binary(&ivvo_backend::identity::process_env())
        .is_some()
}

/// Se o Chromium morre (usuário fecha a janela) no meio de uma espera, o
/// evaluate/wait devem abortar rápido com erro — nunca travar.
#[tokio::test]
async fn chromium_morto_no_meio_da_espera_aborta_sem_travar() {
    if !chromium_available() {
        eprintln!("skipping: Chromium binary not found");
        return;
    }
    let dir = temp_user_data_dir("ivvo-cdp-disconnect-test-");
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
    page.goto(
        "data:text/html;charset=utf-8,<title>oi</title><p id=x>oi</p>",
        15_000,
    )
    .await
    .expect("goto");

    // Usuário fecha o Chromium abruptamente.
    let pid = chromium_child_pid().expect("pid do chromium filho");
    assert!(pid > 0);
    // SAFETY: pid filho direto do processo de teste.
    let rc = unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) };
    assert_eq!(rc, 0, "kill -9 no chromium");
    tokio::time::sleep(Duration::from_millis(300)).await;

    // evaluate depois da morte: erro imediato, sem pendurar.
    let eval = tokio::time::timeout(Duration::from_secs(10), page.evaluate("1 + 1")).await;
    let eval = eval.expect("evaluate travou após a morte do Chromium");
    assert!(eval.is_err(), "esperava erro, veio: {eval:?}");

    // wait_for_locator com timeout longo: aborta pelo fechamento, não pelo timeout.
    let loc = Locator::css("#nunca-existe");
    let started = std::time::Instant::now();
    let waited = tokio::time::timeout(
        Duration::from_secs(15),
        page.wait_for_locator(&loc, WaitState::Visible, 600_000),
    )
    .await;
    let waited = waited.expect("wait_for_locator travou após a morte do Chromium");
    assert!(waited.is_err(), "esperava erro, veio: {waited:?}");
    assert!(
        started.elapsed() < Duration::from_secs(15),
        "abortou tarde demais: {:?}",
        started.elapsed()
    );

    // E o browser.close() também não pode pendurar numa conexão morta.
    let closed = tokio::time::timeout(Duration::from_secs(10), browser.close()).await;
    assert!(closed.is_ok(), "browser.close() travou numa conexão morta");

    let _ = std::fs::remove_dir_all(&dir);
}
