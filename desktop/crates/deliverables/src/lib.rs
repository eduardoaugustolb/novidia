//! `novidia-deliverables`: entrega de arquivos ao usuário e relatório das
//! mudanças do workspace.
//!
//! O crate porta a semântica de dois plugins do harness original:
//!
//! - `tool-present`: a tool `present` declara arquivos existentes como
//!   entregáveis finais. O conteúdo dos arquivos não é copiado: o registro
//!   guarda o caminho absoluto e a descrição opcional, e o host abre o arquivo
//!   atual.
//! - `workspace-changes`: um relatório dos arquivos alterados no workspace,
//!   com o estado de cada arquivo e as contagens de linhas. O provedor padrão
//!   usa o git; o runtime pode trocar a implementação.
//!
//! ## Integração com `novidia-runtime`
//!
//! O runtime do agente deve:
//!
//! 1. Criar o runtime dos entregáveis, apontando a raiz do workspace da
//!    sessão (o diretório de trabalho do agente):
//!
//!    ```no_run
//!    use novidia_deliverables::DeliverablesRuntime;
//!
//!    let deliverables = DeliverablesRuntime::with_root("/caminho/do/workspace");
//!    ```
//!
//!    `DeliverablesRuntime::new()` usa o diretório de trabalho atual.
//!
//! 2. (Opcional) ajustar os limites e trocar o provedor das mudanças antes de
//!    registrar as tools:
//!
//!    ```no_run
//!    # use novidia_deliverables::DeliverablesRuntime;
//!    # let deliverables = DeliverablesRuntime::with_root("/tmp/workspace");
//!    use std::sync::Arc;
//!    use novidia_deliverables::GitWorkspaceChangeProvider;
//!
//!    let deliverables = deliverables
//!        .with_present_limit(4)?
//!        .with_change_limit(50)?
//!        .with_change_provider(Arc::new(GitWorkspaceChangeProvider::new()));
//!    # Ok::<(), novidia_deliverables::DeliverableError>(())
//!    ```
//!
//! 3. Registrar as tools `present` e `workspace_changes` no
//!    `novidia_agent::ToolRegistry` do agente:
//!
//!    ```no_run
//!    # use novidia_deliverables::DeliverablesRuntime;
//!    # use novidia_agent::ToolRegistry;
//!    # let deliverables = DeliverablesRuntime::with_root("/tmp/workspace");
//!    let registry = ToolRegistry::new();
//!    let registered = deliverables.register_tools(&registry)?;
//!    assert_eq!(registered, 2);
//!    # Ok::<(), Box<dyn std::error::Error>>(())
//!    ```
//!
//!    `register_tools` devolve a quantidade de tools registradas e falha com
//!    [`DeliverableError::Registration`] quando o nome já está em uso; nesse
//!    caso nada fica registrado pela metade.
//!
//! 4. Depois do turno, o host pode listar as entregas feitas pelo agente com
//!    [`DeliverablesRuntime::deliveries`], que devolve os
//!    [`PresentedFile`](crate::PresentedFile) declarados pela tool `present`.
//!
//! Nenhum outro crate precisa ser alterado: o runtime do agente só depende de
//! `novidia-agent` (traits `Tool` e `ToolRegistry`) e de
//! `novidia-deliverables`.
//!
//! ## Diferenças em relação ao harness original
//!
//! - A tool `present` não conhece a sessão nem o turno: o `ToolContext` do
//!   Rust carrega apenas o identificador da chamada e o cancelamento. A
//!   entrega é registrada no [`DeliveryStore`] do runtime, que substitui o
//!   evento de sessão `deliverables/presented` do original.
//! - Caminhos relativos são resolvidos contra a raiz do runtime
//!   ([`DeliverablesRuntime::with_root`]) em vez do diretório de trabalho da
//!   sessão; a raiz deve ser a da sessão que está executando.
//! - `workspace_changes` é uma tool voltada ao modelo. No original, o
//!   pacote `workspace-changes` não expunha nada ao modelo: ele resumia as
//!   mudanças por turno e servia as comparações no host.
//! - O provedor padrão não tira snapshots do work tree nem serve diffs por
//!   arquivo: ele lista o estado atual (`git status --porcelain`) com as
//!   contagens do diff (`git diff --numstat`) e o resumo do
//!   `git diff --stat`. O host pode trocar o provedor por uma implementação
//!   própria via [`WorkspaceChangeProvider`].

#![warn(missing_docs)]

pub mod error;
pub mod present;
pub mod runtime;
pub mod workspace_changes;

pub use error::DeliverableError;
pub use present::{DeliveryStore, PRESENT_TOOL_NAME, PresentTool, PresentedFile};
pub use runtime::{DEFAULT_MAX_CHANGE_FILES, DEFAULT_MAX_PRESENT_FILES, DeliverablesRuntime};
pub use workspace_changes::{
    ChangeStatus, GitWorkspaceChangeProvider, WORKSPACE_CHANGES_TOOL_NAME, WorkspaceChangeProvider,
    WorkspaceChangeReport, WorkspaceChangedFile, WorkspaceChangesTool,
};
