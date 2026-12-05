use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use novidia_agent::{CancellationToken, ToolContext};
use novidia_host::{EventPublisher, HostError, QuestionProvider, SessionEvent};
use novidia_interaction_tools::{Question, QuestionOption, QuestionRequest, QuestionSink};
use novidia_runtime::questions::{
    QuestionBus, Questions, SessionQuestionSink, answer_from_payload,
};
use serde_json::{Value, json};

type PublishedEvents = Arc<Mutex<Vec<(String, String, Value)>>>;

struct FakePublisher {
    events: PublishedEvents,
}

impl FakePublisher {
    fn new() -> (Arc<Self>, PublishedEvents) {
        let events = Arc::new(Mutex::new(Vec::new()));
        (
            Arc::new(Self {
                events: Arc::clone(&events),
            }),
            events,
        )
    }
}

#[async_trait]
impl EventPublisher for FakePublisher {
    async fn publish(
        &self,
        session_id: &str,
        kind: &str,
        data: Value,
    ) -> Result<SessionEvent, HostError> {
        self.events
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push((session_id.to_owned(), kind.to_owned(), data.clone()));
        Ok(SessionEvent {
            id: 1,
            session_id: session_id.to_owned(),
            kind: kind.to_owned(),
            data,
            created_at: "2026-01-01T00:00:00Z".to_owned(),
        })
    }
}

/// Aguarda a pergunta ser registrada (sem `sleep`, só cedendo o controle).
async fn wait_for_question(bus: &QuestionBus) -> novidia_host::PendingQuestion {
    for _ in 0..1000 {
        if let Some(pending) = bus.pending_questions().into_iter().next() {
            return pending;
        }
        tokio::task::yield_now().await;
    }
    panic!("a pergunta não foi registrada");
}

fn request() -> QuestionRequest {
    QuestionRequest {
        questions: vec![Question {
            id: "q1".to_owned(),
            question: "Qual modelo devo usar?".to_owned(),
            header: Some("Modelo".to_owned()),
            options: vec![QuestionOption {
                label: "rápido".to_owned(),
                description: None,
            }],
            multi_select: false,
        }],
        timeout: None,
    }
}

#[tokio::test]
async fn a_pergunta_publicada_espera_a_resposta_do_usuario() {
    let bus = QuestionBus::default();
    let (publisher, events) = FakePublisher::new();
    let sink = SessionQuestionSink::new("session-1", bus.clone(), Some(publisher));
    let context = ToolContext::new("call-1", CancellationToken::new());

    let answering = {
        let sink = sink.clone();
        tokio::spawn(async move { sink.ask(request(), &context).await })
    };

    // A pergunta fica pendente até o usuário responder.
    let pending = wait_for_question(&bus).await;
    assert_eq!(pending.session_id, "session-1");
    assert_eq!(pending.questions[0].id, "q1");
    assert_eq!(pending.questions[0].options, vec!["rápido".to_owned()]);

    bus.answer(
        &pending.id,
        novidia_interaction_tools::Answer::new(vec![novidia_interaction_tools::AnswerItem {
            id: "q1".to_owned(),
            selected: vec!["rápido".to_owned()],
            custom: None,
        }]),
    )
    .expect("a resposta é entregue");

    let answer = answering
        .await
        .expect("a task da pergunta termina")
        .expect("a pergunta é respondida");
    assert_eq!(answer.answers[0].selected, vec!["rápido".to_owned()]);

    let published = events
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    assert_eq!(published.len(), 1);
    assert_eq!(published[0].1, "question.requested");
    assert_eq!(published[0].0, "session-1");
}

#[tokio::test]
async fn uma_pergunta_ja_respondida_nao_fica_pendente() {
    let bus = QuestionBus::default();
    let sink = SessionQuestionSink::new("session-1", bus.clone(), None);
    let context = ToolContext::new("call-1", CancellationToken::new());
    let asking = {
        let sink = sink.clone();
        tokio::spawn(async move { sink.ask(request(), &context).await })
    };
    let pending = wait_for_question(&bus).await;
    bus.answer(
        &pending.id,
        novidia_interaction_tools::Answer::new(Vec::new()),
    )
    .expect("a primeira resposta é aceita");
    assert!(bus.pending_questions().is_empty());
    assert!(
        bus.answer(
            &pending.id,
            novidia_interaction_tools::Answer::new(Vec::new())
        )
        .is_err(),
        "a segunda resposta é recusada"
    );
    let _ = asking.await;
}

#[tokio::test]
async fn o_cancelamento_impede_a_pergunta() {
    let bus = QuestionBus::default();
    let sink = SessionQuestionSink::new("session-1", bus.clone(), None);
    let cancellation = CancellationToken::new();
    cancellation.cancel();
    let context = ToolContext::new("call-1", cancellation);
    let failure = sink
        .ask(request(), &context)
        .await
        .expect_err("a pergunta cancelada falha");
    assert!(matches!(
        failure,
        novidia_interaction_tools::InteractionError::Cancelled
    ));
    assert!(bus.pending_questions().is_empty());
}

#[tokio::test]
async fn o_provider_do_host_lista_e_responde_as_perguntas() {
    let bus = QuestionBus::default();
    let questions = Questions::new(bus.clone());
    let sink = SessionQuestionSink::new("session-1", bus.clone(), None);
    let context = ToolContext::new("call-1", CancellationToken::new());
    let asking = {
        let sink = sink.clone();
        tokio::spawn(async move { sink.ask(request(), &context).await })
    };

    let pending = wait_for_question(&bus).await;
    assert_eq!(questions.pending().await.len(), 1);
    questions
        .answer(
            &pending.id,
            novidia_host::AnswerQuestionRequest {
                answers: vec![novidia_host::QuestionAnswer {
                    id: "q1".to_owned(),
                    selected: vec!["rápido".to_owned()],
                    custom: None,
                }],
            },
        )
        .await
        .expect("a resposta é aceita pelo host");
    let answer = asking
        .await
        .expect("a task da pergunta termina")
        .expect("a pergunta é respondida");
    assert_eq!(answer.answers[0].id, "q1");
}

#[tokio::test(start_paused = true)]
async fn a_pergunta_com_prazo_expira_e_sai_da_fila() {
    let bus = QuestionBus::default();
    let sink = SessionQuestionSink::new("session-1", bus.clone(), None);
    let context = ToolContext::new("call-1", CancellationToken::new());
    let asking = {
        let sink = sink.clone();
        let mut request = request();
        request.timeout = Some(30);
        tokio::spawn(async move { sink.ask(request, &context).await })
    };

    let pending = wait_for_question(&bus).await;
    tokio::time::advance(std::time::Duration::from_secs(31)).await;

    let failure = asking
        .await
        .expect("a task da pergunta termina")
        .expect_err("a pergunta expira");
    assert!(matches!(
        failure,
        novidia_interaction_tools::InteractionError::Cancelled
    ));
    assert!(bus.pending_questions().is_empty());
    assert!(
        bus.answer(
            &pending.id,
            novidia_interaction_tools::Answer::new(Vec::new())
        )
        .is_err()
    );
}

#[tokio::test(start_paused = true)]
async fn o_cancelamento_do_turno_interrompe_a_pergunta_bloqueante() {
    let bus = QuestionBus::default();
    let sink = SessionQuestionSink::new("session-1", bus.clone(), None);
    let cancellation = CancellationToken::new();
    let context = ToolContext::new("call-1", cancellation.clone());
    let asking = {
        let sink = sink.clone();
        tokio::spawn(async move { sink.ask(request(), &context).await })
    };

    wait_for_question(&bus).await;
    cancellation.cancel();

    let failure = asking
        .await
        .expect("a task da pergunta termina")
        .expect_err("a pergunta é cancelada");
    assert!(matches!(
        failure,
        novidia_interaction_tools::InteractionError::Cancelled
    ));
    assert!(bus.pending_questions().is_empty());
}

#[test]
fn o_payload_da_resposta_e_convertido_em_resposta_do_planner() {
    let payload = json!({
        "answers": [{ "id": "q1", "selected": ["rápido"], "custom": "vale a pena" }]
    });
    let answer = answer_from_payload(&payload).expect("o payload é válido");
    assert_eq!(answer.answers.len(), 1);
    assert_eq!(answer.answers[0].custom.as_deref(), Some("vale a pena"));

    let invalid =
        answer_from_payload(&json!({ "answers": "texto" })).expect_err("um payload inválido falha");
    assert!(invalid.to_string().contains("resposta inválida"));
}
