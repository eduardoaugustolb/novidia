use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use futures::stream;
use ivvo_agent::approval::{
    ApprovalError, ApprovalMode, ApprovalResolver, set_approval_mode, shared_approval_mode,
};
use ivvo_agent::provider::{ChatProvider, ChatRequest, ProviderError, ProviderEvent};
use ivvo_agent::session::{MemorySession, SessionSink};
use ivvo_agent::tool::{ToolContext, ToolOutput};
use ivvo_agent::types::{ApprovalDecision, ApprovalRequest, ChatMessage, Role};
use ivvo_agent::{AgentLoop, ApprovalPolicy, CancellationToken, ToolRegistry};
use ivvo_context_tools::ContextRuntime;
use ivvo_host::{
    AgentLauncher, ApprovalDecisionInput, ApprovalMode as HostApprovalMode, ApprovalProvider,
    ApproveToolRequest, BtwRequest, CreateSessionRequest, SessionProvider, UpdateSessionRequest,
    format_tool_natural_summary,
};
use ivvo_runtime::approvals::{
    Approvals, PendingApprovalRegistry, SessionAllowRules, SessionApprovalResolver,
};
use ivvo_runtime::context::ContextSessionSink;
use ivvo_runtime::harness::RuntimeAgentLauncher;
use ivvo_runtime::harness_features::{
    DEFAULT_COAUTHOR_EMAIL, DEFAULT_COAUTHOR_NAME, DiffRecorder, HooksConfig, SPILL_THRESHOLD_BYTES,
    apply_spill_policy, ensure_coauthor_trailer, install_harness_middleware,
};
use ivvo_runtime::session::{CancellationRegistry, StoreSessionProvider};
use ivvo_runtime::toolbridge::build_session_tools_with_mode;
use ivvo_session::{Message as StoreMessage, MessageBlock, MessageRole, SessionStore};
use ivvo_tools::RtkTracker;
use serde_json::{Value, json};
use tempfile::tempdir;

struct CountingResolver {
    calls: AtomicUsize,
}

#[async_trait]
impl ApprovalResolver for CountingResolver {
    async fn resolve(&self, _request: ApprovalRequest) -> Result<ApprovalDecision, ApprovalError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(ApprovalDecision::Approved)
    }
}

#[tokio::test]
async fn approval_modes_and_full_arguments_work_dynamically() {
    let dir = tempdir().expect("tempdir");
    let mut workspace_tools = ivvo_tools::ToolRegistry::new();
    ivvo_tools::register_standard_tools(&mut workspace_tools).expect("register tools");

    let mode = shared_approval_mode(ApprovalMode::Normal);
    let resolver = Arc::new(CountingResolver {
        calls: AtomicUsize::new(0),
    });

    let tools = build_session_tools_with_mode(
        &workspace_tools,
        dir.path(),
        resolver.clone(),
        Arc::new(RtkTracker::default()),
        Arc::clone(&mode),
    )
    .await
    .expect("build session tools");

    let ctx = ToolContext::new("call-1", CancellationToken::new());

    // Normal: write_file asks, read_file does not ask.
    let write_tool = tools.get("write_file").expect("write_file");
    write_tool
        .execute(
            json!({ "file_path": "a.txt", "content": "line1\nline2\n" }),
            ctx.clone(),
        )
        .await
        .expect("write_file normal");
    assert_eq!(resolver.calls.load(Ordering::SeqCst), 1);

    let read_tool = tools.get("read_file").expect("read_file");
    read_tool
        .execute(json!({ "file_path": "a.txt" }), ctx.clone())
        .await
        .expect("read_file normal");
    assert_eq!(resolver.calls.load(Ordering::SeqCst), 1);

    // AcceptEdits: edit_file auto-approves, run_command and delete_file still ask!
    set_approval_mode(&mode, ApprovalMode::AcceptEdits);
    let edit_tool = tools.get("edit_file").expect("edit_file");
    edit_tool
        .execute(
            json!({
                "file_path": "a.txt",
                "old_string": "line1",
                "new_string": "updated"
            }),
            ctx.clone(),
        )
        .await
        .expect("edit_file accept_edits");
    assert_eq!(resolver.calls.load(Ordering::SeqCst), 1);

    let cmd_tool = tools.get("run_command").expect("run_command");
    cmd_tool
        .execute(json!({ "command": "echo hi" }), ctx.clone())
        .await
        .expect("run_command accept_edits");
    assert_eq!(resolver.calls.load(Ordering::SeqCst), 2);

    let del_tool = tools.get("delete_file").expect("delete_file");
    del_tool
        .execute(json!({ "path": "a.txt" }), ctx.clone())
        .await
        .expect("delete_file accept_edits");
    assert_eq!(resolver.calls.load(Ordering::SeqCst), 3);

    // Yolo: run_command auto-approves!
    set_approval_mode(&mode, ApprovalMode::Yolo);
    cmd_tool
        .execute(json!({ "command": "echo yolo" }), ctx)
        .await
        .expect("run_command yolo");
    assert_eq!(resolver.calls.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn allow_session_rule_and_natural_summaries_work() {
    let summary_cmd = format_tool_natural_summary(
        "run_command",
        &json!({ "command": "cargo test --workspace" }),
    );
    assert_eq!(summary_cmd.risk_level, "command");
    assert!(summary_cmd.human_title.contains("cargo test"));

    let summary_edit = format_tool_natural_summary(
        "edit_file",
        &json!({
            "file_path": "src/lib.rs",
            "old_string": "a\nb",
            "new_string": "a\nc\nd"
        }),
    );
    assert_eq!(summary_edit.risk_level, "edit");
    assert_eq!(summary_edit.target.as_deref(), Some("src/lib.rs"));
    assert_eq!(summary_edit.diff_stats, Some((2, 1)));

    let pending = PendingApprovalRegistry::default();
    let mode = shared_approval_mode(ApprovalMode::Normal);
    let allow_rules = SessionAllowRules::default();
    let approvals =
        Approvals::with_mode_and_rules(pending.clone(), Arc::clone(&mode), allow_rules.clone());
    let resolver = Arc::new(
        SessionApprovalResolver::new("s-1", pending.clone(), None)
            .with_mode(Arc::clone(&mode))
            .with_allow_rules(allow_rules.clone()),
    );

    let req1 = ApprovalRequest {
        id: "app-1".to_owned(),
        tool_name: "run_command".to_owned(),
        call_id: Some("c1".to_owned()),
        reason: None,
        arguments: Some(json!({ "command": "cargo test --lib" })),
    };

    let res_handle = {
        let resolver = Arc::clone(&resolver);
        tokio::spawn(async move { resolver.resolve(req1).await })
    };

    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    let list = ApprovalProvider::pending(&approvals).await;
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].risk_level.as_deref(), Some("command"));
    assert!(
        list[0]
            .human_title
            .as_deref()
            .unwrap_or_default()
            .contains("cargo test")
    );

    let outcome = approvals
        .approve(
            "run_command",
            ApproveToolRequest {
                session_id: Some("s-1".to_owned()),
                approval_id: Some("app-1".to_owned()),
                approved: true,
                decision: Some(ApprovalDecisionInput::AllowSession),
            },
        )
        .await
        .expect("approve allow_session");
    assert!(outcome.approved);
    assert_eq!(outcome.decision, Some(ApprovalDecisionInput::AllowSession));
    assert_eq!(
        res_handle.await.unwrap().unwrap(),
        ApprovalDecision::Approved
    );

    // Subsequent matching prefix command in the same session auto-approves immediately!
    let req2 = ApprovalRequest {
        id: "app-2".to_owned(),
        tool_name: "run_command".to_owned(),
        call_id: Some("c2".to_owned()),
        reason: None,
        arguments: Some(json!({ "command": "cargo test --workspace" })),
    };
    assert_eq!(
        resolver.resolve(req2).await.expect("auto approved"),
        ApprovalDecision::Approved
    );
    assert_eq!(
        ApprovalProvider::approval_mode(&approvals).await,
        HostApprovalMode::Normal
    );
}

#[tokio::test]
async fn spill_policy_diffs_and_hooks_middleware() {
    let dir = tempdir().expect("tempdir");
    let spill_dir = dir.path().join("spill");

    // 1. Spill policy > 16KB
    let large = "x".repeat(SPILL_THRESHOLD_BYTES + 2048);
    let spilled = apply_spill_policy(&spill_dir, ToolOutput::text(large.clone())).await;
    assert_eq!(spilled.metadata.get("spilled"), Some(&json!(true)));
    let spill_path = spilled
        .metadata
        .get("spillPath")
        .and_then(Value::as_str)
        .expect("spillPath");
    assert!(std::path::Path::new(spill_path).exists());
    assert_eq!(std::fs::read_to_string(spill_path).unwrap(), large);

    // 2. Diff tracking + hooks middleware
    let home = dir.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(
        home.join("hooks.json"),
        serde_json::to_string(&json!({
            "pre_tool": [
                { "command": "if [ \"$IVVO_TOOL_NAME\" = \"blocked_tool\" ]; then echo denied >&2; exit 2; fi" }
            ]
        }))
        .unwrap(),
    )
    .unwrap();
    let hooks = Arc::new(HooksConfig::load(&home));

    let store = SessionStore::open_in_memory().await.unwrap();
    let diffs = DiffRecorder::default();
    let provider = StoreSessionProvider::new(store.clone(), CancellationRegistry::default())
        .with_diffs(diffs.clone());
    let summary = provider
        .create(CreateSessionRequest {
            title: Some("Diff test".to_owned()),
            model: None,
            workspace: Some(dir.path().to_string_lossy().into_owned()),
        })
        .await
        .unwrap();
    let publisher = Arc::new(provider.publisher());

    let mut workspace_tools = ivvo_tools::ToolRegistry::new();
    ivvo_tools::register_standard_tools(&mut workspace_tools).unwrap();
    let tools = build_session_tools_with_mode(
        &workspace_tools,
        dir.path(),
        Arc::new(ivvo_runtime::toolbridge::AutoApprove),
        Arc::new(RtkTracker::default()),
        shared_approval_mode(ApprovalMode::Yolo),
    )
    .await
    .unwrap();

    // Register a dummy blocked_tool
    tools
        .register(Arc::new(ivvo_agent::FunctionTool::new(
            "blocked_tool",
            "test",
            json!({ "type": "object" }),
            false,
            |_args, _ctx| async { Ok(ToolOutput::text("never")) },
        )))
        .unwrap();

    install_harness_middleware(
        &tools,
        &summary.id,
        dir.path(),
        &spill_dir,
        &diffs,
        publisher,
        hooks,
    )
    .unwrap();

    let ctx = ToolContext::new("c-write", CancellationToken::new());
    tools
        .get("write_file")
        .unwrap()
        .execute(
            json!({ "file_path": "hello.txt", "content": "one\ntwo\n" }),
            ctx.clone(),
        )
        .await
        .expect("write succeeds");
    tools
        .get("edit_file")
        .unwrap()
        .execute(
            json!({ "file_path": "hello.txt", "old_string": "two", "new_string": "two\nthree" }),
            ctx.clone(),
        )
        .await
        .expect("edit succeeds");

    let session_diffs = provider.diffs(&summary.id).await.unwrap();
    assert_eq!(session_diffs.diffs.len(), 2);
    assert!(session_diffs.total_added >= 2);
    assert!(session_diffs.diffs[1].patch.contains("+three"));

    // pre_tool hook gates blocked_tool
    let err = tools
        .get("blocked_tool")
        .unwrap()
        .execute(json!({}), ctx)
        .await
        .expect_err("hook should block");
    assert!(err.message.contains("blocked by pre_tool hook"));
}

struct FakeChatProvider;

#[async_trait]
impl ChatProvider for FakeChatProvider {
    fn id(&self) -> &str {
        "fake"
    }

    async fn stream(
        &self,
        request: ChatRequest,
    ) -> Result<
        futures::stream::BoxStream<'static, Result<ProviderEvent, ProviderError>>,
        ProviderError,
    > {
        let tool_names: Vec<String> = request.tools.iter().map(|t| t.name.clone()).collect();
        let last_user = request
            .messages
            .iter()
            .rev()
            .find(|m| m.role == Role::User)
            .map(|m| m.text())
            .unwrap_or_default();
        let reply = format!("tools={} q={last_user}", tool_names.join(","));
        Ok(Box::pin(stream::iter(vec![
            Ok(ProviderEvent::TextDelta { text: reply }),
            Ok(ProviderEvent::Done),
        ])))
    }
}

#[tokio::test]
async fn prefix_cache_tool_sorting_structured_blocks_and_btw() {
    let dir = tempdir().expect("tempdir");
    std::fs::write(dir.path().join("AGENTS.md"), "Always run tests.").unwrap();

    // 1. Prefix-cache: static system prefix stays immutable across turns; time goes in suffix.
    let mem = Arc::new(MemorySession::new());
    mem.append(ChatMessage::user("hello")).await.unwrap();
    let context_sink = ContextSessionSink::new(mem, Arc::new(ContextRuntime::new(dir.path())));
    let h1 = context_sink.history().await.unwrap();
    let h2 = context_sink.history().await.unwrap();
    assert_eq!(h1[0], h2[0]); // CODING_HARNESS_GUIDANCE immutable
    assert_eq!(h1[1], h2[1]); // AGENTS.md immutable
    assert_eq!(h1[0].role, Role::System);
    assert_eq!(h1.last().unwrap().role, Role::User);
    assert!(h1.last().unwrap().text().contains("<system-reminder>"));

    // 2. Tool sorting in AgentLoop
    let tools = ToolRegistry::new();
    for name in ["zeta_tool", "alpha_tool", "mid_tool"] {
        tools
            .register(Arc::new(ivvo_agent::FunctionTool::new(
                name,
                "desc",
                json!({ "type": "object" }),
                false,
                |_a, _c| async { Ok(ToolOutput::text("ok")) },
            )))
            .unwrap();
    }
    let loop_mem = Arc::new(MemorySession::new());
    loop_mem.append(ChatMessage::user("check")).await.unwrap();
    let agent = AgentLoop::new(
        loop_mem,
        Arc::new(FakeChatProvider),
        tools,
        ApprovalPolicy::Auto,
    );
    let outcome = agent.run().await.unwrap();
    let text = outcome.final_message.unwrap().text();
    assert!(
        text.contains("tools=alpha_tool,mid_tool,zeta_tool"),
        "{text}"
    );

    // 3. Session workspace, pinned, archived, structured ToolCall blocks, and non-blocking /btw
    let store = SessionStore::open_in_memory().await.unwrap();
    let provider = StoreSessionProvider::new(store.clone(), CancellationRegistry::default());
    let created = provider
        .create(CreateSessionRequest {
            title: Some("Structured".to_owned()),
            model: Some("test-model".to_owned()),
            workspace: Some(dir.path().to_string_lossy().into_owned()),
        })
        .await
        .unwrap();
    assert_eq!(
        created.workspace.as_deref(),
        Some(dir.path().to_string_lossy().as_ref())
    );
    let listed = provider.list().await.unwrap();
    assert_eq!(listed[0].workspace, created.workspace);

    provider
        .update(
            &created.id,
            UpdateSessionRequest {
                title: None,
                workspace: None,
                pinned: Some(true),
                archived: Some(false),
            },
        )
        .await
        .unwrap();
    let listed = provider.list().await.unwrap();
    assert!(listed[0].pinned);

    store
        .append_message(
            &created.id,
            StoreMessage::new(
                "m-tool",
                MessageRole::Assistant,
                vec![
                    MessageBlock::Text {
                        text: "Checking file".to_owned(),
                    },
                    MessageBlock::ToolCall {
                        call_id: "c1".to_owned(),
                        name: "read_file".to_owned(),
                        arguments: json!({ "file_path": "AGENTS.md" }),
                    },
                ],
            ),
        )
        .await
        .unwrap();

    let detail = provider.get(&created.id).await.unwrap();
    assert_eq!(detail.messages.len(), 1);
    assert_eq!(detail.messages[0].blocks.len(), 2);

    // /btw runs read-only without mutating persisted message count!
    let mut wt = ivvo_tools::ToolRegistry::new();
    ivvo_tools::register_standard_tools(&mut wt).unwrap();
    let launcher = RuntimeAgentLauncher::new(
        store.clone(),
        Arc::new(provider.publisher()),
        Arc::new(FakeChatProvider),
        Arc::new(wt),
        dir.path().to_path_buf(),
        Arc::new(ivvo_jobs::JobRegistry::new()),
        CancellationRegistry::default(),
        PendingApprovalRegistry::default(),
        "test-model".to_owned(),
        Arc::new(ivvo_skill::SkillCatalog::default()),
        Arc::new(ivvo_runtime::McpRuntime::empty()),
        Arc::new(
            ivvo_ptc::InterpreterRuntime::new(ivvo_ptc::RuntimeConfig::new(
                dir.path().to_path_buf(),
            ))
            .await
            .unwrap(),
        ),
        Arc::new(ivvo_runtime::planner::PlannerRuntime::load(dir.path())),
        ivvo_runtime::QuestionBus::default(),
        ivvo_runtime::ScheduleRuntime::new(),
        Arc::new(ivvo_deliverables::DeliverablesRuntime::with_root(
            dir.path().to_path_buf(),
        )),
        Arc::new(RtkTracker::default()),
    );

    let btw = launcher
        .btw(
            &created.id,
            BtwRequest {
                question: "quick question".to_owned(),
                model: None,
            },
        )
        .await
        .expect("btw succeeds");
    assert!(btw.answer.contains("quick question"), "{}", btw.answer);
    let after_btw = provider.get(&created.id).await.unwrap();
    assert_eq!(after_btw.messages.len(), 1);
}

#[tokio::test]
async fn continue_session_retoma_do_historico_sem_mensagem_nova() {
    let dir = tempdir().expect("tempdir");
    std::fs::write(dir.path().join("AGENTS.md"), "Always run tests.").unwrap();
    let store = SessionStore::open_in_memory().await.unwrap();
    let provider = StoreSessionProvider::new(store.clone(), CancellationRegistry::default());
    let created = provider
        .create(CreateSessionRequest {
            title: Some("Continue".to_owned()),
            model: Some("test-model".to_owned()),
            workspace: Some(dir.path().to_string_lossy().into_owned()),
        })
        .await
        .unwrap();
    store
        .append_message(
            &created.id,
            StoreMessage::new(
                "m-user",
                MessageRole::User,
                vec![MessageBlock::Text {
                    text: "pergunta original".to_owned(),
                }],
            ),
        )
        .await
        .unwrap();

    let mut wt = ivvo_tools::ToolRegistry::new();
    ivvo_tools::register_standard_tools(&mut wt).unwrap();
    let launcher = RuntimeAgentLauncher::new(
        store.clone(),
        Arc::new(provider.publisher()),
        Arc::new(FakeChatProvider),
        Arc::new(wt),
        dir.path().to_path_buf(),
        Arc::new(ivvo_jobs::JobRegistry::new()),
        CancellationRegistry::default(),
        PendingApprovalRegistry::default(),
        "test-model".to_owned(),
        Arc::new(ivvo_skill::SkillCatalog::default()),
        Arc::new(ivvo_runtime::McpRuntime::empty()),
        Arc::new(
            ivvo_ptc::InterpreterRuntime::new(ivvo_ptc::RuntimeConfig::new(
                dir.path().to_path_buf(),
            ))
            .await
            .unwrap(),
        ),
        Arc::new(ivvo_runtime::planner::PlannerRuntime::load(dir.path())),
        ivvo_runtime::QuestionBus::default(),
        ivvo_runtime::ScheduleRuntime::new(),
        Arc::new(ivvo_deliverables::DeliverablesRuntime::with_root(
            dir.path().to_path_buf(),
        )),
        Arc::new(RtkTracker::default()),
    );

    launcher
        .continue_session(&created.id, None, false)
        .await
        .expect("continue dispara o loop");

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    loop {
        let detail = provider.get(&created.id).await.unwrap();
        if detail.messages.len() >= 2 {
            assert_eq!(
                detail.messages.iter().filter(|m| m.role == "user").count(),
                1,
                "continue não pode anexar mensagem do usuário: {:?}",
                detail
                    .messages
                    .iter()
                    .map(|m| m.role.clone())
                    .collect::<Vec<_>>()
            );
            let assistant = &detail.messages[1];
            assert_eq!(assistant.role, "assistant");
            // O FakeChatProvider ecoa as tools disponíveis; o contexto injeta
            // um lembrete de sistema como última mensagem de usuário, então o
            // eco não contém o texto original — só exigimos a resposta dele.
            assert!(
                format!("{:?}", assistant.blocks).contains("tools="),
                "resposta do loop retomado: {:?}",
                assistant.blocks
            );
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "loop retomado não persistiu resposta a tempo"
        );
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
}

#[test]
fn ensure_coauthor_trailer_adds_updates_and_preserves_other_trailers() {
    assert_eq!(
        ensure_coauthor_trailer(
            "feat(cli): add hook\n",
            DEFAULT_COAUTHOR_NAME,
            DEFAULT_COAUTHOR_EMAIL,
            false,
        ),
        "feat(cli): add hook\n\nCo-authored-by: Ivvo <ivvo@eduardoaugusto.work>\n"
    );

    let with_existing = "fix: keep partners\n\nCo-authored-by: Dev <dev@example.com>\nCo-authored-by: Novidia <old@novidia.dev>\nSigned-off-by: Eduardo <eduardo@example.com>\n";
    let updated = ensure_coauthor_trailer(
        with_existing,
        DEFAULT_COAUTHOR_NAME,
        DEFAULT_COAUTHOR_EMAIL,
        false,
    );
    assert_eq!(
        updated,
        "fix: keep partners\n\nCo-authored-by: Dev <dev@example.com>\nCo-authored-by: Ivvo <ivvo@eduardoaugusto.work>\nSigned-off-by: Eduardo <eduardo@example.com>\n"
    );
    assert_eq!(
        ensure_coauthor_trailer(&updated, DEFAULT_COAUTHOR_NAME, DEFAULT_COAUTHOR_EMAIL, false),
        updated
    );
}

#[tokio::test]
async fn harness_middleware_adds_and_updates_coauthor_on_run_command_commits() {
    let dir = tempdir().expect("tempdir");
    let run_git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(dir.path())
            .output()
            .expect("git");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    };

    run_git(&["init", "-q"]);
    run_git(&["config", "user.name", "Eduardo Augusto"]);
    run_git(&["config", "user.email", "eduardo@example.invalid"]);
    run_git(&["config", "commit.gpgsign", "false"]);

    let store = SessionStore::open_in_memory().await.unwrap();
    let diffs = DiffRecorder::default();
    let provider = StoreSessionProvider::new(store, CancellationRegistry::default())
        .with_diffs(diffs.clone());
    let summary = provider
        .create(CreateSessionRequest {
            title: Some("Coauthor middleware".to_owned()),
            model: None,
            workspace: Some(dir.path().to_string_lossy().into_owned()),
        })
        .await
        .unwrap();
    let publisher = Arc::new(provider.publisher());

    let mut workspace_tools = ivvo_tools::ToolRegistry::new();
    ivvo_tools::register_standard_tools(&mut workspace_tools).unwrap();
    let tools = build_session_tools_with_mode(
        &workspace_tools,
        dir.path(),
        Arc::new(ivvo_runtime::toolbridge::AutoApprove),
        Arc::new(RtkTracker::default()),
        shared_approval_mode(ApprovalMode::Yolo),
    )
    .await
    .unwrap();
    install_harness_middleware(
        &tools,
        &summary.id,
        dir.path(),
        &dir.path().join("spill"),
        &diffs,
        publisher,
        Arc::new(HooksConfig::default()),
    )
    .unwrap();

    let run_cmd = tools.get("run_command").unwrap();
    let ctx = ToolContext::new("c-git-1", CancellationToken::new());

    // 1. Initial commit without Co-authored-by gets Ivvo appended automatically
    std::fs::write(dir.path().join("one.txt"), "one\n").unwrap();
    run_cmd
        .execute(
            json!({ "command": "git add one.txt && git commit -m 'feat: first commit'" }),
            ctx.clone(),
        )
        .await
        .expect("first git commit succeeds");
    let msg1 = run_git(&["log", "-1", "--format=%B"]);
    assert_eq!(
        msg1.trim(),
        "feat: first commit\n\nCo-authored-by: Ivvo <ivvo@eduardoaugusto.work>"
    );

    // 2. Commit with existing coauthor + outdated Novidia trailer preserves other coauthor and normalizes Ivvo
    std::fs::write(dir.path().join("two.txt"), "two\n").unwrap();
    run_cmd
        .execute(
            json!({
                "command": "git add two.txt && git commit -m 'fix: second commit' -m \"$(printf 'Co-authored-by: Dev <dev@example.com>\\nCo-authored-by: Novidia <old@novidia.dev>')\""
            }),
            ctx,
        )
        .await
        .expect("second git commit succeeds");
    let msg2 = run_git(&["log", "-1", "--format=%B"]);
    assert_eq!(
        msg2.trim(),
        "fix: second commit\n\nCo-authored-by: Dev <dev@example.com>\nCo-authored-by: Ivvo <ivvo@eduardoaugusto.work>"
    );
}
