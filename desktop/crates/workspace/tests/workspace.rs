use std::path::Path;

use novidia_workspace::AttachmentStore;
use novidia_workspace::DeliverableStore;
use novidia_workspace::attachment::AttachmentOrigin;
use novidia_workspace::deliverable::DeliverableStatus;
use novidia_workspace::document::{Document, DocumentContent, SearchOptions};
use novidia_workspace::error::WorkspaceError;
use novidia_workspace::workspace::Workspace;
use serde_json::json;

#[tokio::test]
async fn create_materializes_the_workspace_tree() {
    let directory = tempfile::tempdir().expect("tempdir");
    let root = directory.path().join("workspace");

    let workspace = Workspace::create(&root).expect("create");
    for expected in [
        "sessions",
        "files",
        "attachments",
        "artifacts",
        "deliverables",
    ] {
        assert!(root.join(expected).is_dir(), "missing {expected}");
    }
    assert!(root.join("attachments/files").is_dir());
    assert!(root.join("attachments/file-objects").is_dir());
    assert!(root.join("attachments/metadata").is_dir());

    let reopened = Workspace::open(&root).expect("open");
    assert_eq!(reopened.root(), workspace.root());

    let session = reopened.ensure_session("session-1").await.expect("session");
    assert!(session.is_dir());
    assert!(session.starts_with(reopened.root()));
}

#[tokio::test]
async fn open_rejects_an_uninitialized_tree() {
    let directory = tempfile::tempdir().expect("tempdir");
    let missing = directory.path().join("missing");
    assert!(matches!(
        Workspace::open(&missing),
        Err(WorkspaceError::NotFound { .. })
    ));

    let partial = directory.path().join("partial");
    std::fs::create_dir_all(&partial).expect("mkdir");
    assert!(matches!(
        Workspace::open(&partial),
        Err(WorkspaceError::NotInitialized { .. })
    ));
}

#[tokio::test]
async fn attachments_are_addressed_by_content() {
    let directory = tempfile::tempdir().expect("tempdir");
    let workspace = Workspace::create(directory.path()).expect("create");
    let store = AttachmentStore::new(workspace.clone());

    let bytes = b"conteudo do anexo";
    let attachment = store
        .save("relatorio.txt", bytes, AttachmentOrigin::Upload)
        .await
        .expect("save");

    assert_eq!(attachment.size, bytes.len() as u64);
    assert_eq!(attachment.mime, "text/plain");
    assert!(attachment.is_text);
    assert_eq!(attachment.sha256.len(), 64);
    assert_eq!(attachment.id, format!("sha256:{}", attachment.sha256));
    assert!(hex::decode(&attachment.sha256).expect("hex").len() == 32);

    let loaded = store.load(&attachment).await.expect("load");
    assert_eq!(loaded, bytes);
    assert_eq!(
        store.load_text(&attachment).await.expect("text"),
        "conteudo do anexo"
    );

    let listed = store.list().await.expect("list");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, attachment.id);

    let again = store
        .save("outro-nome.txt", bytes, AttachmentOrigin::Generated)
        .await
        .expect("save again");
    assert_eq!(again.sha256, attachment.sha256);
    assert_eq!(again.name, "outro-nome.txt");

    store.remove(&attachment).await.expect("remove");
    assert!(store.list().await.expect("list").is_empty());
}

#[tokio::test]
async fn attachments_detect_binary_and_text_mime() {
    let directory = tempfile::tempdir().expect("tempdir");
    let workspace = Workspace::create(directory.path()).expect("create");
    let store = AttachmentStore::new(workspace.clone());

    let image = store
        .save(
            "captura.png",
            &[0x89, b'P', b'N', b'G'],
            AttachmentOrigin::Upload,
        )
        .await
        .expect("save");
    assert_eq!(image.mime, "image/png");
    assert!(!image.is_text);

    let pdf = store
        .save("contrato.pdf", b"%PDF-1.7", AttachmentOrigin::Upload)
        .await
        .expect("save");
    assert_eq!(pdf.mime, "application/pdf");
    assert!(!pdf.is_text);

    let script = store
        .save("main.rs", b"fn main() {}", AttachmentOrigin::Generated)
        .await
        .expect("save");
    assert!(script.is_text);
}

#[tokio::test]
async fn paths_cannot_escape_the_workspace_root() {
    let directory = tempfile::tempdir().expect("tempdir");
    let workspace = Workspace::create(directory.path().join("workspace")).expect("create");
    let outside = directory.path().join("outside.txt");

    let error = workspace
        .fs()
        .write_atomic(Path::new("../outside.txt"), b"fuga")
        .await
        .expect_err("escape must fail");
    assert!(matches!(error, WorkspaceError::PathEscape { .. }));
    assert!(!outside.exists());

    let error = workspace
        .fs()
        .read_bytes(Path::new("/etc/passwd"), 1024)
        .await
        .expect_err("absolute must fail");
    assert!(matches!(error, WorkspaceError::InvalidPath { .. }));

    let error = workspace
        .fs()
        .remove_dir_all(Path::new("."))
        .await
        .expect_err("root removal must fail");
    assert!(matches!(error, WorkspaceError::InvalidPath { .. }));
}

#[tokio::test]
async fn symbolic_links_are_refused() {
    let directory = tempfile::tempdir().expect("tempdir");
    let workspace = Workspace::create(directory.path().join("workspace")).expect("create");
    let secret = directory.path().join("secret.txt");
    std::fs::write(&secret, b"segredo").expect("write secret");

    let link = workspace.root().join("files/link.txt");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&secret, &link).expect("symlink");
    #[cfg(not(unix))]
    return;

    let error = workspace
        .fs()
        .read_to_string(Path::new("files/link.txt"), 1024)
        .await
        .expect_err("symlink must fail");
    assert!(matches!(error, WorkspaceError::Symlink { .. }));
}

#[tokio::test]
async fn writes_are_atomic_and_leave_no_temporary_files() {
    let directory = tempfile::tempdir().expect("tempdir");
    let workspace = Workspace::create(directory.path()).expect("create");

    workspace
        .fs()
        .write_atomic(Path::new("files/notas.txt"), b"primeira")
        .await
        .expect("write");
    workspace
        .fs()
        .write_atomic(Path::new("files/notas.txt"), b"segunda")
        .await
        .expect("rewrite");

    let content = workspace
        .fs()
        .read_to_string(Path::new("files/notas.txt"), 1024)
        .await
        .expect("read");
    assert_eq!(content, "segunda");

    let entries = workspace
        .fs()
        .list_dir(Path::new("files"))
        .await
        .expect("list");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].name, "notas.txt");
    assert!(!entries[0].name.ends_with(".tmp"));
}

#[tokio::test]
async fn reads_are_bounded_by_size() {
    let directory = tempfile::tempdir().expect("tempdir");
    let workspace = Workspace::create(directory.path()).expect("create");
    workspace
        .fs()
        .write_atomic(Path::new("files/grande.txt"), &[b'x'; 128])
        .await
        .expect("write");

    let error = workspace
        .fs()
        .read_bytes(Path::new("files/grande.txt"), 16)
        .await
        .expect_err("limit must fail");
    assert!(matches!(error, WorkspaceError::TooLarge { .. }));
}

#[tokio::test]
async fn listings_ignore_the_git_directory() {
    let directory = tempfile::tempdir().expect("tempdir");
    let workspace = Workspace::create(directory.path()).expect("create");
    workspace
        .fs()
        .create_dir_all(Path::new("files/.git"))
        .await
        .expect("mkdir");
    workspace
        .fs()
        .write_atomic(Path::new("files/.git/config"), b"x")
        .await
        .expect("write");

    let entries = workspace
        .fs()
        .list_dir(Path::new("files"))
        .await
        .expect("list");
    assert!(entries.iter().all(|entry| entry.name != ".git"));
    let walked = workspace
        .fs()
        .walk(Path::new("files"), &[".git"])
        .expect("walk");
    assert!(walked.is_empty());
}

#[tokio::test]
async fn copy_rename_and_delete_stay_inside_the_root() {
    let directory = tempfile::tempdir().expect("tempdir");
    let workspace = Workspace::create(directory.path()).expect("create");
    workspace
        .fs()
        .write_atomic(Path::new("files/origem.txt"), b"conteudo")
        .await
        .expect("write");

    let copied = workspace
        .fs()
        .copy(Path::new("files/origem.txt"), Path::new("files/copia.txt"))
        .await
        .expect("copy");
    assert_eq!(copied, 8);
    assert_eq!(
        workspace
            .fs()
            .read_to_string(Path::new("files/copia.txt"), 1024)
            .await
            .expect("read"),
        "conteudo"
    );

    workspace
        .fs()
        .rename(
            Path::new("files/copia.txt"),
            Path::new("files/renomeado.txt"),
        )
        .await
        .expect("rename");
    assert!(
        !workspace
            .fs()
            .exists(Path::new("files/copia.txt"))
            .await
            .expect("exists")
    );
    assert!(
        workspace
            .fs()
            .exists(Path::new("files/renomeado.txt"))
            .await
            .expect("exists")
    );

    workspace
        .fs()
        .remove_file(Path::new("files/renomeado.txt"))
        .await
        .expect("delete");
    assert!(
        !workspace
            .fs()
            .exists(Path::new("files/renomeado.txt"))
            .await
            .expect("exists")
    );

    let error = workspace
        .fs()
        .rename(Path::new("files/origem.txt"), Path::new("../fuga.txt"))
        .await
        .expect_err("rename must not escape");
    assert!(matches!(error, WorkspaceError::PathEscape { .. }));

    let error = workspace
        .fs()
        .remove_file(Path::new("files"))
        .await
        .expect_err("directories are not regular files");
    assert!(matches!(error, WorkspaceError::NotRegularFile { .. }));
}

#[tokio::test]
async fn documents_keep_versions_and_front_matter() {
    let directory = tempfile::tempdir().expect("tempdir");
    let workspace = Workspace::create(directory.path()).expect("create");
    let document = Document::new("relatorios/resultado.md").expect("document");

    document
        .write_text(&workspace, "primeira versao")
        .await
        .expect("write");
    document
        .write(
            &workspace,
            &DocumentContent::with_front_matter(
                json!({"titulo": "Resultado", "tags": ["relatorio"]}),
                "segunda versao",
            ),
        )
        .await
        .expect("write");

    let content = document.read(&workspace).await.expect("read");
    assert_eq!(content.body, "segunda versao");
    assert_eq!(
        content
            .front_matter
            .and_then(|value| value.get("titulo").cloned()),
        Some(json!("Resultado"))
    );

    let versions = document.versions(&workspace).await.expect("versions");
    assert_eq!(versions.len(), 2);
    assert_eq!(versions[0].number, 1);

    document.restore(&workspace, 1).await.expect("restore");
    let restored = document.read(&workspace).await.expect("read");
    assert_eq!(restored.body, "primeira versao");
}

#[tokio::test]
async fn documents_are_searchable() {
    let directory = tempfile::tempdir().expect("tempdir");
    let workspace = Workspace::create(directory.path()).expect("create");
    Document::new("a.md")
        .expect("document")
        .write_text(&workspace, "primeiro\nalvo importante\n")
        .await
        .expect("write");
    Document::new("b.md")
        .expect("document")
        .write_text(&workspace, "segundo\noutro texto\n")
        .await
        .expect("write");

    let matches = Document::search(&workspace, "alvo", &SearchOptions::default())
        .await
        .expect("search");
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0].line, 2);
    assert!(matches[0].document.ends_with("a.md"));
}

#[tokio::test]
async fn deliverables_are_promoted_from_artifacts() {
    let directory = tempfile::tempdir().expect("tempdir");
    let workspace = Workspace::create(directory.path()).expect("create");
    workspace
        .fs()
        .write_atomic(Path::new("artifacts/plano.md"), b"# Plano\n")
        .await
        .expect("write artifact");

    let store = DeliverableStore::new(workspace.clone());
    let deliverable = store
        .promote_artifact(
            Path::new("artifacts/plano.md"),
            "plano final.md",
            json!({"origem": "artefato"}),
        )
        .await
        .expect("promote");

    assert_eq!(deliverable.status, DeliverableStatus::Ready);
    assert_eq!(deliverable.name, "plano final.md");
    assert_eq!(deliverable.size, 8);
    assert_eq!(
        deliverable.metadata.get("origem").cloned(),
        Some(json!("artefato"))
    );
    assert!(workspace.root().join(&deliverable.path).is_file());

    let listed = store.list().await.expect("list");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, deliverable.id);

    let updated = store
        .set_status(&deliverable.id, DeliverableStatus::Delivered)
        .await
        .expect("status");
    assert_eq!(updated.status, DeliverableStatus::Delivered);

    let error = store
        .promote_artifact(Path::new("files/qualquer.md"), "x.md", json!({}))
        .await
        .expect_err("only artifacts can be promoted");
    assert!(matches!(error, WorkspaceError::InvalidPath { .. }));
}

#[tokio::test]
async fn attachments_render_with_budget_and_enforce_quota() {
    let directory = tempfile::tempdir().expect("tempdir");
    let workspace = Workspace::create(directory.path()).expect("create");
    let store = AttachmentStore::new(workspace);

    let small = store
        .save_text("small.rs", "fn main() {}\n", AttachmentOrigin::Upload)
        .await
        .expect("save small");
    let large_body = "linha de log\n".repeat(500);
    let large = store
        .save_text("large.log", &large_body, AttachmentOrigin::Upload)
        .await
        .expect("save large");
    let binary = store
        .save("img.png", &[0x89, 0x50, 0x4E, 0x47], AttachmentOrigin::Upload)
        .await
        .expect("save binary");

    let budget = novidia_workspace::AttachmentBudget {
        max_inline_chars: 100,
        preview_head_chars: 40,
        preview_tail_chars: 20,
        max_total_context_chars: 500,
    };
    let rendered = store
        .render_for_context(&[small, large, binary], &budget)
        .await
        .expect("render");

    assert!(rendered.contains("1 | fn main() {}"));
    assert!(rendered.contains("conteúdo intermediário omitido"));
    assert!(rendered.contains("read_file"));
    assert!(rendered.contains("[Anexo binário: img.png"));

    let total = store.total_bytes().await.expect("total");
    assert!(total > 1000);
    let removed = store.prune_oldest_if_over_quota(100).await.expect("prune");
    assert!(removed >= 1);
    assert!(store.total_bytes().await.expect("total after") <= 100);
}
