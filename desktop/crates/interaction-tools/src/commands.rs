//! Registro de comandos de slash portado do pacote `commands` do harness
//! original (TypeScript).
//!
//! O registro original resolve um comando pelo nome exato, registra aliases
//! por token e executa o handler sem encaminhar a linha para o modelo. Esta
//! porta mantém essa semântica e adiciona os comandos de primeira classe que
//! fazem sentido fora do harness TypeScript (`/help`, `/clear` e `/compact`).

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use novidia_agent::ToolContext;

use crate::error::InteractionError;

/// Future devolvida por um handler de comando de slash.
pub type SlashHandlerFuture<'a> =
    Pin<Box<dyn Future<Output = Result<String, InteractionError>> + Send + 'a>>;

/// Assinatura do handler de um comando de slash.
///
/// O handler recebe o texto digitado depois do nome do comando e o contexto
/// da execução (que carrega o cancelamento).
pub type SlashHandler =
    dyn for<'a> Fn(&'a str, &'a ToolContext) -> SlashHandlerFuture<'a> + Send + Sync;

/// Metadados de um comando registrado, sem o handler.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandDescriptor {
    /// Nome do comando, sem a barra inicial.
    pub name: String,
    /// Resumo exibido nas telas de descoberta.
    pub description: String,
    /// Nomes alternativos aceitos na resolução.
    pub aliases: Vec<String>,
}

/// Um comando de slash registrado.
#[derive(Clone)]
pub struct SlashCommand {
    name: String,
    description: String,
    aliases: Vec<String>,
    handler: Arc<SlashHandler>,
}

impl std::fmt::Debug for SlashCommand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SlashCommand")
            .field("name", &self.name)
            .field("description", &self.description)
            .field("aliases", &self.aliases)
            .finish_non_exhaustive()
    }
}

impl SlashCommand {
    /// Cria um comando de slash.
    pub fn new<F>(name: impl Into<String>, description: impl Into<String>, handler: F) -> Self
    where
        F: for<'a> Fn(&'a str, &'a ToolContext) -> SlashHandlerFuture<'a> + Send + Sync + 'static,
    {
        Self {
            name: name.into(),
            description: description.into(),
            aliases: Vec::new(),
            handler: Arc::new(handler),
        }
    }

    /// Define os aliases do comando.
    #[must_use]
    pub fn with_aliases<I, S>(mut self, aliases: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.aliases = aliases.into_iter().map(Into::into).collect();
        self
    }

    /// Nome do comando, sem a barra inicial.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Descrição do comando.
    #[must_use]
    pub fn description(&self) -> &str {
        &self.description
    }

    /// Aliases aceitos na resolução.
    #[must_use]
    pub fn aliases(&self) -> &[String] {
        &self.aliases
    }

    /// Executa o handler com o texto recebido.
    pub async fn execute(
        &self,
        input: &str,
        context: &ToolContext,
    ) -> Result<String, InteractionError> {
        (self.handler)(input, context).await
    }

    /// Metadados do comando.
    #[must_use]
    pub fn descriptor(&self) -> CommandDescriptor {
        CommandDescriptor {
            name: self.name.clone(),
            description: self.description.clone(),
            aliases: self.aliases.clone(),
        }
    }
}

/// Comandos de primeira classe do harness original.
///
/// O harness TypeScript registra esses comandos em plugins separados
/// (`command-goal`, `plan-mode`, `command-feedback`, `command-compact`,
/// `permission-presets` e `session-log-export`); aqui eles são apenas
/// identidades e aliases, e o runtime fornece o handler de cada um.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuiltinCommand {
    /// Define ou mostra o objetivo da tarefa.
    Goal,
    /// Alterna o modo de planejamento.
    Plan,
    /// Envia um comentário sobre a sessão.
    Feedback,
    /// Compacta o histórico da conversa.
    Compact,
    /// Troca o preset de permissões.
    Permission,
    /// Exporta o log da sessão.
    Export,
}

impl BuiltinCommand {
    /// Todos os comandos de primeira classe.
    pub const ALL: [BuiltinCommand; 6] = [
        BuiltinCommand::Goal,
        BuiltinCommand::Plan,
        BuiltinCommand::Feedback,
        BuiltinCommand::Compact,
        BuiltinCommand::Permission,
        BuiltinCommand::Export,
    ];

    /// Nome do comando, sem a barra inicial.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            BuiltinCommand::Goal => "goal",
            BuiltinCommand::Plan => "plan",
            BuiltinCommand::Feedback => "feedback",
            BuiltinCommand::Compact => "compact",
            BuiltinCommand::Permission => "permission",
            BuiltinCommand::Export => "export",
        }
    }

    /// Identidade estável do comando, equivalente ao `definitionId` original.
    #[must_use]
    pub fn definition_id(self) -> &'static str {
        match self {
            BuiltinCommand::Goal => "@deepseek-ai/dsh-command-goal",
            BuiltinCommand::Plan => "@deepseek-ai/dsh-plan-mode",
            BuiltinCommand::Feedback => "@deepseek-ai/dsh-command-feedback",
            BuiltinCommand::Compact => "@deepseek-ai/dsh-command-compact",
            BuiltinCommand::Permission => "@deepseek-ai/dsh-permission-presets",
            BuiltinCommand::Export => "@deepseek-ai/dsh-session-log-export",
        }
    }

    /// Resumo do comando, exibido ao usuário.
    #[must_use]
    pub fn description(self) -> &'static str {
        match self {
            BuiltinCommand::Goal => "Definir ou mostrar o objetivo da tarefa",
            BuiltinCommand::Plan => "Alternar o modo de planejamento",
            BuiltinCommand::Feedback => "Enviar um comentário sobre a sessão",
            BuiltinCommand::Compact => "Compactar o histórico da conversa",
            BuiltinCommand::Permission => "Trocar o preset de permissões",
            BuiltinCommand::Export => "Exportar o log da sessão",
        }
    }

    /// Aliases aceitos na resolução (tokens chineses do harness original).
    #[must_use]
    pub fn aliases(self) -> &'static [&'static str] {
        match self {
            BuiltinCommand::Goal => &["目标"],
            BuiltinCommand::Plan => &["计划"],
            BuiltinCommand::Feedback => &["反馈"],
            BuiltinCommand::Compact => &["压缩"],
            BuiltinCommand::Permission => &["权限"],
            BuiltinCommand::Export => &["导出"],
        }
    }
}

/// Gancho de runtime usado pelo comando `/clear`.
#[async_trait]
pub trait SessionClearer: Send + Sync {
    /// Limpa o histórico da sessão e devolve o texto exibido ao usuário.
    async fn clear(&self, context: &ToolContext) -> Result<String, InteractionError>;
}

/// Gancho de runtime usado pelo comando `/compact`.
#[async_trait]
pub trait SessionCompactor: Send + Sync {
    /// Compacta o histórico da sessão e devolve o texto exibido ao usuário.
    async fn compact(&self, context: &ToolContext) -> Result<String, InteractionError>;
}

/// Comando de slash analisado a partir de uma linha digitada.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedCommand {
    /// Nome do comando, sem a barra inicial.
    pub name: String,
    /// Texto digitado depois do nome, preservado como digitado.
    pub args: String,
}

/// Divide uma linha em nome de comando e argumentos.
///
/// A linha precisa começar com `/` seguido de um token sem espaços; o texto
/// restante é devolvido sem normalização. O token pode ser um alias, que é
/// resolvido pelo registro.
#[must_use]
pub fn parse_command(line: &str) -> Option<ParsedCommand> {
    let rest = line.strip_prefix('/')?;
    let trimmed = rest.trim_start_matches([' ', '\t']);
    if trimmed.is_empty() {
        return None;
    }
    let end = trimmed
        .find(|character: char| character.is_whitespace())
        .unwrap_or(trimmed.len());
    let name = &trimmed[..end];
    let args = trimmed[end..].trim_start_matches([' ', '\t']);
    Some(ParsedCommand {
        name: name.to_string(),
        args: args.to_string(),
    })
}

/// Indica se o nome segue `^[a-z][a-z0-9_-]*$`.
#[must_use]
pub fn is_valid_command_name(name: &str) -> bool {
    let mut characters = name.chars();
    match characters.next() {
        Some(first) if first.is_ascii_lowercase() => {}
        _ => return false,
    }
    characters.all(|character| {
        character.is_ascii_lowercase()
            || character.is_ascii_digit()
            || character == '_'
            || character == '-'
    })
}

/// Indica se o alias pode ser usado como token de comando.
///
/// Aliases aceitam qualquer token sem espaços, como os tokens chineses do
/// harness original.
#[must_use]
pub fn is_valid_alias(alias: &str) -> bool {
    !alias.is_empty() && !alias.chars().any(char::is_whitespace)
}

/// Registro de comandos de slash.
///
/// Os comandos são resolvidos pelo nome exato primeiro e, depois, pelos
/// aliases. Uma linha que não resolve não executa nada e não chega ao modelo.
pub struct CommandRegistry {
    commands: Vec<SlashCommand>,
    catalog: Arc<RwLock<Vec<CommandDescriptor>>>,
}

impl Default for CommandRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for CommandRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CommandRegistry")
            .field("commands", &self.commands)
            .finish_non_exhaustive()
    }
}

impl CommandRegistry {
    /// Cria um registro vazio.
    #[must_use]
    pub fn new() -> Self {
        Self {
            commands: Vec::new(),
            catalog: Arc::new(RwLock::new(Vec::new())),
        }
    }

    /// Cria um registro já com o comando `/help` registrado.
    pub fn with_help() -> Result<Self, InteractionError> {
        let mut registry = Self::new();
        let help = registry.help_command();
        registry.register(help)?;
        Ok(registry)
    }

    /// Registra um comando de slash.
    ///
    /// Falha quando o nome é inválido, a descrição é vazia ou quando o nome
    /// (ou um dos aliases) já está em uso.
    pub fn register(&mut self, command: SlashCommand) -> Result<(), InteractionError> {
        if !is_valid_command_name(&command.name) {
            return Err(InteractionError::InvalidCommandName(command.name.clone()));
        }
        if command.description.trim().is_empty() {
            return Err(InteractionError::EmptyDescription(command.name.clone()));
        }
        if self.occupied_names().contains(&command.name) {
            return Err(InteractionError::DuplicateCommand(command.name.clone()));
        }
        for alias in &command.aliases {
            if !is_valid_alias(alias) {
                return Err(InteractionError::InvalidCommandName(alias.clone()));
            }
            if self.occupied_names().contains(alias) {
                return Err(InteractionError::DuplicateCommand(alias.clone()));
            }
        }
        self.commands.push(command.clone());
        if let Ok(mut catalog) = self.catalog.write() {
            catalog.push(command.descriptor());
        }
        Ok(())
    }

    /// Registra um comando de primeira classe com o handler fornecido.
    pub fn register_builtin<F>(
        &mut self,
        builtin: BuiltinCommand,
        handler: F,
    ) -> Result<(), InteractionError>
    where
        F: for<'a> Fn(&'a str, &'a ToolContext) -> SlashHandlerFuture<'a> + Send + Sync + 'static,
    {
        let command = SlashCommand::new(builtin.name(), builtin.description(), handler)
            .with_aliases(builtin.aliases().iter().copied());
        self.register(command)
    }

    /// Registra o comando `/clear` sobre o gancho de runtime.
    pub fn register_clear(
        &mut self,
        clearer: Arc<dyn SessionClearer>,
    ) -> Result<(), InteractionError> {
        let command = SlashCommand::new(
            "clear",
            "Limpar o histórico da conversa",
            move |_input: &str, context: &ToolContext| {
                let clearer = Arc::clone(&clearer);
                Box::pin(async move { clearer.clear(context).await }) as SlashHandlerFuture<'_>
            },
        );
        self.register(command)
    }

    /// Registra o comando `/compact` sobre o gancho de runtime.
    pub fn register_compact(
        &mut self,
        compactor: Arc<dyn SessionCompactor>,
    ) -> Result<(), InteractionError> {
        let command = SlashCommand::new(
            "compact",
            BuiltinCommand::Compact.description(),
            move |_input: &str, context: &ToolContext| {
                let compactor = Arc::clone(&compactor);
                Box::pin(async move { compactor.compact(context).await }) as SlashHandlerFuture<'_>
            },
        )
        .with_aliases(BuiltinCommand::Compact.aliases().iter().copied());
        self.register(command)
    }

    /// Cria o comando `/help`, que lista os comandos registrados.
    #[must_use]
    pub fn help_command(&self) -> SlashCommand {
        let catalog = Arc::clone(&self.catalog);
        SlashCommand::new(
            "help",
            "Listar os comandos de slash disponíveis",
            move |_input: &str, _context: &ToolContext| {
                let catalog = Arc::clone(&catalog);
                Box::pin(async move { render_help(&catalog) }) as SlashHandlerFuture<'_>
            },
        )
        .with_aliases(["ajuda"])
    }

    /// Resolve uma linha digitada em um comando registrado.
    #[must_use]
    pub fn resolve(&self, input: &str) -> Option<&SlashCommand> {
        let token = command_token(input)?;
        self.resolve_token(&token)
    }

    /// Resolve um token (sem barra) em um comando registrado.
    #[must_use]
    pub fn resolve_token(&self, token: &str) -> Option<&SlashCommand> {
        self.commands
            .iter()
            .find(|command| command.name == token)
            .or_else(|| {
                self.commands
                    .iter()
                    .find(|command| command.aliases.iter().any(|alias| alias == token))
            })
    }

    /// Executa a linha digitada quando ela resolve para um comando.
    ///
    /// Devolve `Ok(None)` quando a linha não é um comando ou o nome é
    /// desconhecido, para que o runtime decida o que fazer com a mensagem.
    pub async fn execute(
        &self,
        input: &str,
        context: &ToolContext,
    ) -> Result<Option<String>, InteractionError> {
        let Some(parsed) = parse_command(input) else {
            return Ok(None);
        };
        let Some(command) = self.resolve_token(&parsed.name) else {
            return Ok(None);
        };
        command.execute(&parsed.args, context).await.map(Some)
    }

    /// Lista os comandos registrados, na ordem de registro.
    #[must_use]
    pub fn list(&self) -> Vec<&SlashCommand> {
        self.commands.iter().collect()
    }

    /// Lista os metadados dos comandos registrados.
    #[must_use]
    pub fn descriptors(&self) -> Vec<CommandDescriptor> {
        self.commands.iter().map(SlashCommand::descriptor).collect()
    }

    /// Número de comandos registrados.
    #[must_use]
    pub fn len(&self) -> usize {
        self.commands.len()
    }

    /// Indica se o registro está vazio.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }

    fn occupied_names(&self) -> Vec<String> {
        let mut names = Vec::new();
        for command in &self.commands {
            names.push(command.name.clone());
            names.extend(command.aliases.iter().cloned());
        }
        names
    }
}

fn command_token(input: &str) -> Option<String> {
    let trimmed = input.trim_start();
    let without_slash = trimmed.strip_prefix('/').unwrap_or(trimmed);
    let end = without_slash
        .find(|character: char| character.is_whitespace())
        .unwrap_or(without_slash.len());
    let token = &without_slash[..end];
    if token.is_empty() {
        None
    } else {
        Some(token.to_string())
    }
}

fn render_help(catalog: &Arc<RwLock<Vec<CommandDescriptor>>>) -> Result<String, InteractionError> {
    let descriptors = catalog
        .read()
        .map_err(|_| InteractionError::Sink("catálogo de comandos corrompido".to_string()))?;
    if descriptors.is_empty() {
        return Ok("Nenhum comando de slash registrado.".to_string());
    }
    let mut lines = vec!["Comandos disponíveis:".to_string()];
    for descriptor in descriptors.iter() {
        lines.push(format!("/{} — {}", descriptor.name, descriptor.description));
    }
    Ok(lines.join("\n"))
}
