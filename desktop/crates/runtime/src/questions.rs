//! Perguntas ao usuário durante a execução do agente.
//!
//! A tool `ask_user` publica a pergunta como evento da sessão e fica
//! esperando a resposta. A resposta chega pela rota `POST /questions/:id/answer`
//! do host, que entrega o payload ao [`QuestionBus`].

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use novidia_agent::ToolContext;
use novidia_host::{
    AnswerQuestionRequest, EventPublisher, HostError, PendingQuestion, QuestionSummary,
};
use novidia_interaction_tools::{
    Answer, AnswerItem, InteractionError, Question, QuestionRequest, QuestionSink,
};
use serde_json::Value;
use tokio::sync::oneshot;

/// Prazo de espera das perguntas, derivado do pedido da tool.
///
/// `None` significa espera bloqueante: a pergunta só termina quando o
/// usuário responde ou quando o turno é cancelado — é o comportamento padrão
/// da tool de perguntas do harness original.
fn request_timeout(request: &QuestionRequest) -> Option<Duration> {
    request.timeout.and_then(|seconds| {
        if seconds <= 0 {
            None
        } else {
            Some(Duration::from_secs(seconds as u64))
        }
    })
}

/// Canal de perguntas em espera.
#[derive(Clone, Default)]
pub struct QuestionBus {
    inner: Arc<Mutex<HashMap<String, PendingEntry>>>,
}

struct PendingEntry {
    sender: oneshot::Sender<Answer>,
    session_id: String,
    questions: Vec<QuestionSummary>,
}

impl QuestionBus {
    /// Registra uma pergunta em espera e devolve o receptor da resposta.
    pub fn register(
        &self,
        id: &str,
        session_id: &str,
        questions: Vec<QuestionSummary>,
    ) -> Result<oneshot::Receiver<Answer>, HostError> {
        let (sender, receiver) = oneshot::channel();
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if inner.contains_key(id) {
            return Err(HostError::Conflict("pergunta já registrada".to_owned()));
        }
        inner.insert(
            id.to_owned(),
            PendingEntry {
                sender,
                session_id: session_id.to_owned(),
                questions,
            },
        );
        Ok(receiver)
    }

    /// Entrega a resposta de uma pergunta.
    pub fn answer(&self, id: &str, answer: Answer) -> Result<(), HostError> {
        let sender = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(id)
            .ok_or_else(|| HostError::NotFound("pergunta pendente".to_owned()))?
            .sender;
        sender
            .send(answer)
            .map_err(|_| HostError::Conflict("a pergunta já foi respondida".to_owned()))
    }

    /// Remove a pergunta em espera (quando o turno termina ou é cancelado).
    pub fn cancel(&self, id: &str) {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(id);
    }

    /// Identidades das perguntas em espera.
    pub fn pending_ids(&self) -> Vec<String> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .keys()
            .cloned()
            .collect()
    }

    /// Perguntas em espera, prontas para a UI.
    pub fn pending_questions(&self) -> Vec<PendingQuestion> {
        let inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut questions: Vec<PendingQuestion> = inner
            .iter()
            .map(|(id, entry)| PendingQuestion {
                id: id.clone(),
                session_id: entry.session_id.clone(),
                questions: entry.questions.clone(),
            })
            .collect();
        questions.sort_by(|left, right| left.id.cmp(&right.id));
        questions
    }
}

/// Sink que publica a pergunta na sessão e espera a resposta do usuário.
#[derive(Clone)]
pub struct SessionQuestionSink {
    session_id: String,
    bus: QuestionBus,
    publisher: Option<Arc<dyn EventPublisher>>,
    counter: Arc<Mutex<u64>>,
}

impl SessionQuestionSink {
    pub fn new(
        session_id: impl Into<String>,
        bus: QuestionBus,
        publisher: Option<Arc<dyn EventPublisher>>,
    ) -> Self {
        Self {
            session_id: session_id.into(),
            bus,
            publisher,
            counter: Arc::new(Mutex::new(0)),
        }
    }

    fn next_id(&self) -> String {
        let mut counter = self
            .counter
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *counter += 1;
        format!("{}-q{counter}", self.session_id)
    }
}

#[async_trait]
impl QuestionSink for SessionQuestionSink {
    async fn ask(
        &self,
        request: QuestionRequest,
        context: &ToolContext,
    ) -> Result<Answer, InteractionError> {
        if context.is_cancelled() {
            return Err(InteractionError::Cancelled);
        }
        let id = self.next_id();
        let summaries: Vec<QuestionSummary> = request
            .questions
            .iter()
            .map(|question| QuestionSummary {
                id: question.id.clone(),
                question: question.question.clone(),
                header: question.header.clone(),
                options: question
                    .options
                    .iter()
                    .map(|option| option.label.clone())
                    .collect(),
                multi_select: question.multi_select,
            })
            .collect();
        let receiver = self
            .bus
            .register(&id, &self.session_id, summaries.clone())
            .map_err(|error| InteractionError::Sink(error.to_string()))?;
        if let Some(publisher) = &self.publisher {
            let payload = serde_json::json!({
                "id": id,
                "questions": summaries,
            });
            publisher
                .publish(&self.session_id, "question.requested", payload)
                .await
                .map_err(|error| InteractionError::Sink(error.to_string()))?;
        }
        let answer = match request_timeout(&request) {
            Some(limit) => match tokio::time::timeout(limit, receiver).await {
                Ok(Ok(answer)) => answer,
                Ok(Err(_)) => {
                    self.bus.cancel(&id);
                    return Err(InteractionError::Sink(
                        "a pergunta foi respondida fora do fluxo esperado".to_owned(),
                    ));
                }
                Err(_) => {
                    self.bus.cancel(&id);
                    return Err(InteractionError::Cancelled);
                }
            },
            None => {
                tokio::select! {
                    result = receiver => match result {
                        Ok(answer) => answer,
                        Err(_) => {
                            self.bus.cancel(&id);
                            return Err(InteractionError::Sink(
                                "a pergunta foi respondida fora do fluxo esperado".to_owned(),
                            ));
                        }
                    },
                    _ = context.cancellation.cancelled() => {
                        self.bus.cancel(&id);
                        return Err(InteractionError::Cancelled);
                    }
                }
            }
        };
        Ok(answer)
    }
}

/// Converte o payload JSON da rota de resposta em [`Answer`].
pub fn answer_from_payload(payload: &Value) -> Result<Answer, HostError> {
    let raw = payload
        .get("answers")
        .cloned()
        .unwrap_or_else(|| payload.clone());
    let items: Vec<AnswerItem> = serde_json::from_value(raw)
        .map_err(|error| HostError::Invalid(format!("resposta inválida: {error}")))?;
    Ok(Answer::new(items))
}

/// Provider das perguntas do agente para o host.
#[derive(Clone, Default)]
pub struct Questions {
    bus: QuestionBus,
}

impl Questions {
    pub fn new(bus: QuestionBus) -> Self {
        Self { bus }
    }

    /// Canal compartilhado com as tools que perguntam ao usuário.
    pub fn bus(&self) -> &QuestionBus {
        &self.bus
    }
}

#[async_trait]
impl novidia_host::QuestionProvider for Questions {
    async fn pending(&self) -> Vec<PendingQuestion> {
        self.bus.pending_questions()
    }

    async fn answer(&self, id: &str, request: AnswerQuestionRequest) -> Result<(), HostError> {
        let answer = Answer::new(
            request
                .answers
                .into_iter()
                .map(|item| AnswerItem {
                    id: item.id,
                    selected: item.selected,
                    custom: item.custom,
                })
                .collect(),
        );
        self.bus.answer(id, answer)
    }
}

/// Converte as perguntas do crate de interação nos resumos publicados.
pub fn summarize_questions(questions: &[Question]) -> Vec<QuestionSummary> {
    questions
        .iter()
        .map(|question| QuestionSummary {
            id: question.id.clone(),
            question: question.question.clone(),
            header: question.header.clone(),
            options: question
                .options
                .iter()
                .map(|option| option.label.clone())
                .collect(),
            multi_select: question.multi_select,
        })
        .collect()
}
