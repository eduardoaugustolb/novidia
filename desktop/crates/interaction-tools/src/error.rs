//! Erros compartilhados pelo registro de comandos e pela tool de pergunta.

use thiserror::Error;

/// Falhas do fluxo de interação com o usuário.
#[derive(Debug, Error)]
pub enum InteractionError {
    /// Um comando com o mesmo nome (ou alias) já está registrado.
    #[error("comando \"{0}\" já está registrado")]
    DuplicateCommand(String),

    /// O nome do comando não segue `^[a-z][a-z0-9_-]*$`.
    #[error("nome de comando inválido: \"{0}\"")]
    InvalidCommandName(String),

    /// A descrição do comando é vazia.
    #[error("descrição de comando vazia para \"{0}\"")]
    EmptyDescription(String),

    /// A pergunta foi cancelada antes da resposta.
    #[error("a pergunta foi cancelada antes da resposta")]
    Cancelled,

    /// Nenhum respondente aceitou a pergunta.
    #[error("nenhum respondente aceitou a pergunta")]
    NoProvider,

    /// A pergunta (ou a resposta) não tem a forma esperada.
    #[error("pergunta inválida: {0}")]
    InvalidQuestion(String),

    /// O respondente de perguntas falhou.
    #[error("falha do respondente de perguntas: {0}")]
    Sink(String),

    /// A tool não pôde ser registrada no registro de ferramentas.
    #[error("falha ao registrar a ferramenta: {0}")]
    ToolRegistration(String),

    /// O modo de interação vigente não permite perguntar ao usuário.
    #[error("o modo de interação {0} não permite perguntas ao usuário")]
    ModeNotAllowed(String),
}
