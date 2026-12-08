//! Perguntas ao usuário e a tool `ask_user`.
//!
//! A porta segue o pacote `user-questions` do harness original: uma tool
//! pausada até que a interface nativa responda com uma resposta estruturada.
//! O runtime pluga a interface nativa через o trait [`QuestionSink`]; para
//! testes existe uma implementação em memória baseada em canal
//! (`ChannelQuestionSink`).

use std::sync::Arc;

use async_trait::async_trait;
use novidia_agent::{Tool, ToolContext, ToolError, ToolOutput, ToolRegistry};
use novidia_team::interaction::{ApprovalOutcome, ApprovalRequest};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{Mutex, mpsc};

use crate::error::InteractionError;

/// Rótulo da opção que aprova uma operação.
pub const APPROVE_LABEL: &str = "permitir";

/// Rótulo da opção que recusa uma operação.
pub const REJECT_LABEL: &str = "negar";

/// Uma opção selecionável oferecida ao usuário.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestionOption {
    /// Rótulo exibido ao usuário.
    pub label: String,
    /// Contexto extra exibido por interfaces capazes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

impl QuestionOption {
    /// Cria uma opção sem descrição.
    #[must_use]
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            description: None,
        }
    }

    /// Cria uma opção com descrição.
    #[must_use]
    pub fn with_description(label: impl Into<String>, description: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            description: Some(description.into()),
        }
    }
}

/// Uma pergunta feita ao usuário.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Question {
    /// Identificador estável, ecoado na resposta.
    pub id: String,
    /// Texto da pergunta.
    pub question: String,
    /// Cabeçalho curto exibido junto da pergunta.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header: Option<String>,
    /// Opções oferecidas ao usuário.
    #[serde(default)]
    pub options: Vec<QuestionOption>,
    /// Indica se mais de uma opção pode ser escolhida.
    #[serde(default)]
    pub multi_select: bool,
}

impl Question {
    /// Cria uma pergunta sem opções.
    #[must_use]
    pub fn new(id: impl Into<String>, question: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            question: question.into(),
            header: None,
            options: Vec::new(),
            multi_select: false,
        }
    }

    /// Define as opções da pergunta.
    #[must_use]
    pub fn with_options(mut self, options: Vec<QuestionOption>) -> Self {
        self.options = options;
        self
    }

    /// Permite escolher mais de uma opção.
    #[must_use]
    pub fn multi_select(mut self, multi_select: bool) -> Self {
        self.multi_select = multi_select;
        self
    }
}

/// Lote de perguntas enviadas ao usuário.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestionRequest {
    /// Perguntas a responder.
    pub questions: Vec<Question>,
    /// Segundos de espera pelo usuário. Ausente (ou zero/negativo) mantém a
    /// chamada bloqueando até a resposta ou o cancelamento do turno.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout: Option<i64>,
}

/// Resposta de uma pergunta.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnswerItem {
    /// Identificador da pergunta respondida.
    pub id: String,
    /// Rótulos das opções escolhidas.
    pub selected: Vec<String>,
    /// Texto livre digitado pelo usuário.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom: Option<String>,
}

impl AnswerItem {
    /// Cria uma resposta com as opções escolhidas.
    #[must_use]
    pub fn new(id: impl Into<String>, selected: Vec<String>) -> Self {
        Self {
            id: id.into(),
            selected,
            custom: None,
        }
    }

    /// Cria uma resposta com texto livre.
    #[must_use]
    pub fn custom(id: impl Into<String>, custom: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            selected: Vec::new(),
            custom: Some(custom.into()),
        }
    }
}

/// Resposta completa do usuário.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    /// Uma resposta por pergunta.
    pub answers: Vec<AnswerItem>,
}

impl Answer {
    /// Cria uma resposta com um item por pergunta.
    #[must_use]
    pub fn new(answers: Vec<AnswerItem>) -> Self {
        Self { answers }
    }
}

/// Interface que recebe as perguntas e devolve a resposta do usuário.
///
/// O runtime implementa este trait com a interface nativa; a implementação
/// `ChannelQuestionSink` cobre testes e executores headless.
#[async_trait]
pub trait QuestionSink: Send + Sync {
    /// Envia as perguntas e espera a resposta do usuário.
    async fn ask(
        &self,
        request: QuestionRequest,
        context: &ToolContext,
    ) -> Result<Answer, InteractionError>;
}

/// Implementação em memória do [`QuestionSink`], ligada por canal.
pub struct ChannelQuestionSink {
    requests: mpsc::UnboundedSender<QuestionRequest>,
    responses: Mutex<mpsc::UnboundedReceiver<Result<Answer, InteractionError>>>,
}

impl ChannelQuestionSink {
    /// Cria o par (sink, canal) usado para responder.
    #[must_use]
    pub fn channel() -> (Self, QuestionChannel) {
        let (requests_tx, requests_rx) = mpsc::unbounded_channel();
        let (responses_tx, responses_rx) = mpsc::unbounded_channel();
        (
            Self {
                requests: requests_tx,
                responses: Mutex::new(responses_rx),
            },
            QuestionChannel {
                requests: Mutex::new(requests_rx),
                responses: responses_tx,
            },
        )
    }
}

#[async_trait]
impl QuestionSink for ChannelQuestionSink {
    async fn ask(
        &self,
        request: QuestionRequest,
        context: &ToolContext,
    ) -> Result<Answer, InteractionError> {
        if context.is_cancelled() {
            return Err(InteractionError::Cancelled);
        }
        self.requests
            .send(request)
            .map_err(|_| InteractionError::NoProvider)?;
        let mut responses = self.responses.lock().await;
        let cancellation = context.cancellation.clone();
        tokio::select! {
            biased;
            () = cancellation.cancelled() => Err(InteractionError::Cancelled),
            response = responses.recv() => response.ok_or(InteractionError::NoProvider)?,
        }
    }
}

/// Lado respondente do [`ChannelQuestionSink`].
pub struct QuestionChannel {
    requests: Mutex<mpsc::UnboundedReceiver<QuestionRequest>>,
    responses: mpsc::UnboundedSender<Result<Answer, InteractionError>>,
}

impl QuestionChannel {
    /// Aguarda o próximo lote de perguntas.
    pub async fn recv(&self) -> Option<QuestionRequest> {
        let mut requests = self.requests.lock().await;
        requests.recv().await
    }

    /// Responde às perguntas pendentes.
    pub fn respond(&self, answer: Answer) -> Result<(), InteractionError> {
        self.responses
            .send(Ok(answer))
            .map_err(|_| InteractionError::NoProvider)
    }

    /// Falha a pergunta pendente.
    pub fn fail(&self, error: InteractionError) -> Result<(), InteractionError> {
        self.responses
            .send(Err(error))
            .map_err(|_| InteractionError::NoProvider)
    }
}

/// Tool que pergunta algo ao usuário e devolve a resposta ao modelo.
#[derive(Clone)]
pub struct AskUserTool {
    sink: Arc<dyn QuestionSink>,
    mode: novidia_team::interaction::InteractionMode,
}

impl std::fmt::Debug for AskUserTool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AskUserTool")
            .field("mode", &self.mode)
            .finish_non_exhaustive()
    }
}

impl AskUserTool {
    /// Cria a tool sobre um respondente de perguntas.
    #[must_use]
    pub fn new(sink: Arc<dyn QuestionSink>) -> Self {
        Self {
            sink,
            mode: novidia_team::interaction::InteractionMode::Ask,
        }
    }

    /// Define o modo de interação vigente.
    ///
    /// Os modos somente leitura e de delegação não permitem perguntar ao
    /// usuário; nos demais a tool pergunta normalmente.
    #[must_use]
    pub fn with_interaction_mode(
        mut self,
        mode: novidia_team::interaction::InteractionMode,
    ) -> Self {
        self.mode = mode;
        self
    }

    /// Registra a tool `ask_user` no registro de ferramentas.
    ///
    /// Devolve o número de tools registradas (1) ou o erro do registro.
    pub fn register_tools(&self, registry: &ToolRegistry) -> Result<usize, InteractionError> {
        registry
            .register(Arc::new(self.clone()))
            .map_err(|error| InteractionError::ToolRegistration(error.to_string()))?;
        Ok(1)
    }
}

#[async_trait]
impl Tool for AskUserTool {
    fn name(&self) -> &str {
        "ask_user"
    }

    fn description(&self) -> &str {
        "Ask the user a concise question when you need confirmation, a choice, or missing information before proceeding."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "questions": {
                    "type": "array",
                    "description": "Questions to ask the user before continuing.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "id": {
                                "type": "string",
                                "description": "Stable id for this question; echoed in the answer."
                            },
                            "question": {
                                "type": "string",
                                "description": "The specific question to ask the user."
                            },
                            "header": {
                                "type": "string",
                                "description": "Optional short heading for the question."
                            },
                            "options": {
                                "type": "array",
                                "description": "Optional choices to show the user.",
                                "items": {
                                    "type": "object",
                                    "properties": {
                                        "label": {
                                            "type": "string",
                                            "description": "Short user-facing option label."
                                        },
                                        "description": {
                                            "type": "string",
                                            "description": "One sentence explaining the tradeoff or impact."
                                        }
                                    },
                                    "required": ["label"]
                                }
                            },
                            "multi_select": {
                                "type": "boolean",
                                "description": "Whether the user may select more than one option. Defaults to false."
                            }
                        },
                        "required": ["id", "question"]
                    }
                },
                "timeout": {
                    "type": "integer",
                    "description": "Seconds to wait for the whole batch. Omit or use -1 to wait until the user answers or the turn is cancelled."
                }
            },
            "required": ["questions"]
        })
    }

    async fn execute(
        &self,
        arguments: Value,
        context: ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        if matches!(
            self.mode,
            novidia_team::interaction::InteractionMode::ReadOnly
                | novidia_team::interaction::InteractionMode::Delegate
        ) {
            return Err(ToolError::new(
                InteractionError::ModeNotAllowed(self.mode.as_str().to_string()).to_string(),
            ));
        }
        let questions =
            parse_questions(&arguments).map_err(|error| ToolError::new(error.to_string()))?;
        let timeout = arguments
            .get("timeout")
            .and_then(Value::as_i64)
            .filter(|seconds| *seconds != 0);
        let request = QuestionRequest {
            questions: questions.clone(),
            timeout,
        };
        let answer = self
            .sink
            .ask(request, &context)
            .await
            .map_err(|error| ToolError::new(error.to_string()))?;
        validate_answer(&answer, &questions).map_err(|error| ToolError::new(error.to_string()))?;
        let payload = json!({
            "answers": answer.answers.iter().map(answer_item_to_json).collect::<Vec<Value>>()
        });
        let text = serde_json::to_string(&payload).map_err(|error| {
            ToolError::new(format!("não foi possível serializar a resposta: {error}"))
        })?;
        Ok(ToolOutput::text(text))
    }
}

/// Alias do nome mais descritivo usado pelo runtime.
pub type InteractionTools = AskUserTool;

/// Pergunta ao usuário se uma operação pode acontecer.
///
/// Reaproveita o pedido de aprovação do `novidia-team` e traduz a resposta
/// em [`ApprovalOutcome`].
pub async fn ask_approval(
    sink: &dyn QuestionSink,
    request: ApprovalRequest,
    context: &ToolContext,
) -> Result<ApprovalOutcome, InteractionError> {
    let question = Question::new(
        "approval",
        format!("Permitir a operação da ferramenta {}?", request.tool),
    )
    .with_options(vec![
        QuestionOption::new(APPROVE_LABEL),
        QuestionOption::new(REJECT_LABEL),
    ]);
    let answer = sink
        .ask(
            QuestionRequest {
                questions: vec![question],
                timeout: None,
            },
            context,
        )
        .await?;
    let Some(item) = answer.answers.first() else {
        return Err(InteractionError::InvalidQuestion(
            "a resposta não traz nenhuma alternativa".to_string(),
        ));
    };
    if item.selected.iter().any(|label| label == APPROVE_LABEL) {
        Ok(ApprovalOutcome::Allowed)
    } else if item.selected.iter().any(|label| label == REJECT_LABEL) {
        Ok(ApprovalOutcome::Denied)
    } else {
        Ok(ApprovalOutcome::Unavailable)
    }
}

fn answer_item_to_json(item: &AnswerItem) -> Value {
    let mut entry = serde_json::Map::new();
    entry.insert("id".to_string(), json!(item.id));
    entry.insert("selected".to_string(), json!(item.selected));
    if let Some(custom) = &item.custom {
        entry.insert("custom".to_string(), json!(custom));
    }
    Value::Object(entry)
}

fn parse_questions(arguments: &Value) -> Result<Vec<Question>, InteractionError> {
    let items = arguments
        .get("questions")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            InteractionError::InvalidQuestion("o campo \"questions\" é obrigatório".to_string())
        })?;
    if items.is_empty() {
        return Err(InteractionError::InvalidQuestion(
            "é necessária ao menos uma pergunta".to_string(),
        ));
    }
    items.iter().map(parse_question).collect()
}

fn parse_question(value: &Value) -> Result<Question, InteractionError> {
    let id = required_string(value, "id")?;
    let question = required_string(value, "question")?;
    let header = optional_string(value, "header")?;
    let multi_select = match value.get("multi_select") {
        Some(Value::Bool(flag)) => *flag,
        None | Some(Value::Null) => false,
        Some(_) => {
            return Err(InteractionError::InvalidQuestion(
                "o campo \"multi_select\" deve ser booleano".to_string(),
            ));
        }
    };
    let options = match value.get("options") {
        Some(Value::Array(items)) => items
            .iter()
            .map(parse_option)
            .collect::<Result<Vec<QuestionOption>, InteractionError>>()?,
        None | Some(Value::Null) => Vec::new(),
        Some(_) => {
            return Err(InteractionError::InvalidQuestion(
                "o campo \"options\" deve ser uma lista".to_string(),
            ));
        }
    };
    Ok(Question {
        id,
        question,
        header,
        options,
        multi_select,
    })
}

fn parse_option(value: &Value) -> Result<QuestionOption, InteractionError> {
    let label = required_string(value, "label")?;
    let description = optional_string(value, "description")?;
    Ok(QuestionOption { label, description })
}

fn required_string(value: &Value, field: &str) -> Result<String, InteractionError> {
    let text = value.get(field).and_then(Value::as_str).ok_or_else(|| {
        InteractionError::InvalidQuestion(format!("o campo \"{field}\" é obrigatório"))
    })?;
    if text.trim().is_empty() {
        return Err(InteractionError::InvalidQuestion(format!(
            "o campo \"{field}\" não pode ser vazio"
        )));
    }
    Ok(text.to_string())
}

fn optional_string(value: &Value, field: &str) -> Result<Option<String>, InteractionError> {
    match value.get(field) {
        Some(Value::String(text)) => Ok(Some(text.clone())),
        None | Some(Value::Null) => Ok(None),
        Some(_) => Err(InteractionError::InvalidQuestion(format!(
            "o campo \"{field}\" deve ser um texto"
        ))),
    }
}

fn validate_answer(answer: &Answer, questions: &[Question]) -> Result<(), InteractionError> {
    if answer.answers.len() != questions.len() {
        return Err(InteractionError::InvalidQuestion(format!(
            "a resposta deve trazer um item por pergunta ({} esperadas, {} recebidas)",
            questions.len(),
            answer.answers.len()
        )));
    }
    for question in questions {
        let matches = answer
            .answers
            .iter()
            .filter(|item| item.id == question.id)
            .count();
        if matches != 1 {
            return Err(InteractionError::InvalidQuestion(format!(
                "a resposta deve nomear a pergunta \"{}\" exatamente uma vez",
                question.id
            )));
        }
    }
    Ok(())
}
