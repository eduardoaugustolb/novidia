//! Testes de integração do crate de entregáveis.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use novidia_agent::{CancellationToken, ContentBlock, ToolContext, ToolOutput, ToolRegistry};
use serde_json::{Value, json};
use tempfile::TempDir;

use novidia_deliverables::{
    ChangeStatus, DeliverableError, DeliverablesRuntime, GitWorkspaceChangeProvider,
    WorkspaceChangeProvider, WorkspaceChangeReport, WorkspaceChangedFile,
};

fn context() -> ToolContext {
    ToolContext::new("call-1", CancellationToken::new())
}

fn output_text(output: &ToolOutput) -> String {
    output
        .content
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(text.clone()),
            _ => None,
        })
        .collect::<Vec<String>>()
        .join("\n")
}

fn code_of(error: &novidia_agent::ToolError) -> String {
    error
        .metadata
        .get("code")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn git(root: &Path, args: &[&str]) {
    let output = Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .expect("git deve estar disponível no ambiente de teste");
    assert!(
        output.status.success(),
        "git {args:?} falhou: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn git_repository() -> TempDir {
    let directory = tempfile::tempdir().expect("cria diretório temporário");
    let root = directory.path();
    git(root, &["init", "--quiet"]);
    git(root, &["config", "user.email", "teste@example.com"]);
    git(root, &["config", "user.name", "Teste"]);
    std::fs::write(
        root.join("relatorio.txt"),
        "primeira linha\nsegunda linha\n",
    )
    .expect("escreve arquivo inicial");
    git(root, &["add", "relatorio.txt"]);
    git(root, &["commit", "--quiet", "-m", "inicial"]);
    directory
}

#[tokio::test]
async fn present_declara_arquivo_e_registra_a_entrega() {
    let directory = tempfile::tempdir().expect("cria diretório temporário");
    let file = directory.path().join("entrega.txt");
    std::fs::write(&file, "conteúdo").expect("escreve arquivo");

    let runtime = DeliverablesRuntime::with_root(directory.path());
    let registry = ToolRegistry::new();
    let registered = runtime
        .register_tools(&registry)
        .expect("registra as tools");
    assert_eq!(registered, 2);

    let tool = registry.get("present").expect("tool present registrada");
    let output = tool
        .execute(
            json!({"files": [{"path": "entrega.txt", "description": "Relatório"}]}),
            context(),
        )
        .await
        .expect("a tool presente deve passar");

    let text = output_text(&output);
    assert!(
        text.contains("Arquivo entregue:"),
        "texto inesperado: {text}"
    );

    let deliveries = runtime.deliveries().files();
    assert_eq!(deliveries.len(), 1);
    assert_eq!(
        deliveries[0].path,
        file.canonicalize().expect("caminho canônico")
    );
    assert_eq!(deliveries[0].description.as_deref(), Some("Relatório"));
}

#[tokio::test]
async fn present_rejeita_arquivo_inexistente() {
    let directory = tempfile::tempdir().expect("cria diretório temporário");
    let runtime = DeliverablesRuntime::with_root(directory.path());
    let registry = ToolRegistry::new();
    runtime
        .register_tools(&registry)
        .expect("registra as tools");
    let tool = registry.get("present").expect("tool present registrada");

    let error = tool
        .execute(json!({"files": [{"path": "ausente.txt"}]}), context())
        .await
        .expect_err("arquivo ausente deve falhar");

    assert_eq!(code_of(&error), "FS_NOT_FOUND");
    assert!(runtime.deliveries().is_empty());
}

#[tokio::test]
async fn present_rejeita_diretório_e_caminho_vazio() {
    let directory = tempfile::tempdir().expect("cria diretório temporário");
    std::fs::create_dir(directory.path().join("pasta")).expect("cria diretório");
    let runtime = DeliverablesRuntime::with_root(directory.path());
    let registry = ToolRegistry::new();
    runtime
        .register_tools(&registry)
        .expect("registra as tools");
    let tool = registry.get("present").expect("tool present registrada");

    let directory_error = tool
        .execute(json!({"files": [{"path": "pasta"}]}), context())
        .await
        .expect_err("diretório deve falhar");
    assert_eq!(code_of(&directory_error), "FS_NOT_REGULAR_FILE");

    let empty_error = tool
        .execute(json!({"files": [{"path": "   "}]}), context())
        .await
        .expect_err("caminho vazio deve falhar");
    assert_eq!(code_of(&empty_error), "INVALID_ARGS");

    assert!(runtime.deliveries().is_empty());
}

#[tokio::test]
async fn present_rejeita_mais_arquivos_que_o_limite() {
    let directory = tempfile::tempdir().expect("cria diretório temporário");
    std::fs::write(directory.path().join("a.txt"), "a").expect("escreve a");
    std::fs::write(directory.path().join("b.txt"), "b").expect("escreve b");

    let runtime = DeliverablesRuntime::with_root(directory.path())
        .with_present_limit(1)
        .expect("limite válido");
    let registry = ToolRegistry::new();
    runtime
        .register_tools(&registry)
        .expect("registra as tools");
    let tool = registry.get("present").expect("tool present registrada");

    let error = tool
        .execute(
            json!({"files": [{"path": "a.txt"}, {"path": "b.txt"}]}),
            context(),
        )
        .await
        .expect_err("quantidade acima do limite deve falhar");

    assert_eq!(code_of(&error), "INVALID_ARGS");
    assert!(runtime.deliveries().is_empty());
}

#[tokio::test]
async fn present_resolve_caminho_relativo_contra_a_raiz_do_workspace() {
    let directory = tempfile::tempdir().expect("cria diretório temporário");
    let nested = directory.path().join("docs");
    std::fs::create_dir(&nested).expect("cria diretório");
    let file = nested.join("notas.md");
    std::fs::write(&file, "notas").expect("escreve arquivo");

    let runtime = DeliverablesRuntime::with_root(directory.path());
    let registry = ToolRegistry::new();
    runtime
        .register_tools(&registry)
        .expect("registra as tools");
    let tool = registry.get("present").expect("tool present registrada");

    tool.execute(json!({"files": [{"path": "docs/notas.md"}]}), context())
        .await
        .expect("a tool presente deve passar");

    let deliveries = runtime.deliveries().files();
    assert_eq!(deliveries.len(), 1);
    assert_eq!(
        deliveries[0].path,
        file.canonicalize().expect("caminho canônico")
    );
    assert!(deliveries[0].path.is_absolute());
}

#[tokio::test]
async fn workspace_changes_relata_modificados_e_nao_rastreados() {
    let directory = git_repository();
    let root = directory.path();
    std::fs::write(
        root.join("relatorio.txt"),
        "primeira linha\nsegunda alterada\n",
    )
    .expect("modifica arquivo rastreado");
    std::fs::write(root.join("novo.txt"), "arquivo novo\n").expect("cria arquivo novo");

    let runtime = DeliverablesRuntime::with_root(root);
    let registry = ToolRegistry::new();
    runtime
        .register_tools(&registry)
        .expect("registra as tools");
    let tool = registry
        .get("workspace_changes")
        .expect("tool workspace_changes registrada");

    let output = tool
        .execute(json!({}), context())
        .await
        .expect("o relatório deve passar");
    let text = output_text(&output);

    assert!(text.contains("novo.txt"), "texto inesperado: {text}");
    assert!(text.contains("relatorio.txt"), "texto inesperado: {text}");
    assert!(text.contains("não rastreado"), "texto inesperado: {text}");

    let report: WorkspaceChangeReport = serde_json::from_value(
        output
            .metadata
            .get("report")
            .cloned()
            .unwrap_or(Value::Null),
    )
    .expect("relatório serializado");
    assert_eq!(report.total, 2);

    let modified = report
        .files
        .iter()
        .find(|file| file.display == "relatorio.txt")
        .expect("arquivo modificado listado");
    assert_eq!(modified.status, ChangeStatus::Modified);
    assert_eq!(modified.added, 1);
    assert_eq!(modified.deleted, 1);

    let untracked = report
        .files
        .iter()
        .find(|file| file.display == "novo.txt")
        .expect("arquivo não rastreado listado");
    assert_eq!(untracked.status, ChangeStatus::Untracked);
}

#[tokio::test]
async fn workspace_changes_usa_o_provedor_customizado() {
    struct FixedProvider;

    #[async_trait::async_trait]
    impl WorkspaceChangeProvider for FixedProvider {
        async fn changes(&self, root: &Path) -> Result<WorkspaceChangeReport, DeliverableError> {
            Ok(WorkspaceChangeReport {
                root: root.to_path_buf(),
                files: vec![WorkspaceChangedFile {
                    path: PathBuf::from("customizado.txt"),
                    display: "customizado.txt".to_owned(),
                    status: ChangeStatus::Modified,
                    added: 7,
                    deleted: 2,
                }],
                total: 1,
                added: 7,
                deleted: 2,
                stat_summary: None,
            })
        }
    }

    let directory = tempfile::tempdir().expect("cria diretório temporário");
    let runtime = DeliverablesRuntime::with_root(directory.path())
        .with_change_provider(Arc::new(FixedProvider));
    let registry = ToolRegistry::new();
    runtime
        .register_tools(&registry)
        .expect("registra as tools");
    let tool = registry
        .get("workspace_changes")
        .expect("tool workspace_changes registrada");

    let output = tool
        .execute(json!({}), context())
        .await
        .expect("o relatório deve passar");
    let text = output_text(&output);

    assert!(text.contains("customizado.txt"), "texto inesperado: {text}");
    assert!(text.contains("(+7 -2)"), "texto inesperado: {text}");
}

#[tokio::test]
async fn workspace_changes_falha_fora_de_um_repositorio() {
    let directory = tempfile::tempdir().expect("cria diretório temporário");
    let runtime = DeliverablesRuntime::with_root(directory.path())
        .with_change_provider(Arc::new(GitWorkspaceChangeProvider::new()));
    let registry = ToolRegistry::new();
    runtime
        .register_tools(&registry)
        .expect("registra as tools");
    let tool = registry
        .get("workspace_changes")
        .expect("tool workspace_changes registrada");

    let error = tool
        .execute(json!({}), context())
        .await
        .expect_err("diretório sem git deve falhar");

    assert_eq!(code_of(&error), "GIT_UNAVAILABLE");
}

#[tokio::test]
async fn registro_falho_quando_o_nome_ja_esta_em_uso() {
    let directory = tempfile::tempdir().expect("cria diretório temporário");
    let runtime = DeliverablesRuntime::with_root(directory.path());
    let registry = ToolRegistry::new();

    assert_eq!(runtime.register_tools(&registry).expect("registra"), 2);
    let error = runtime
        .register_tools(&registry)
        .expect_err("o segundo registro deve falhar");

    assert!(matches!(error, DeliverableError::Registration(_)));
    assert_eq!(registry.len(), 2);
    assert!(registry.get("present").is_some());
    assert!(registry.get("workspace_changes").is_some());
}
