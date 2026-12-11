//! Shared test doubles: a fake chat provider and a fake approval resolver.

#![allow(dead_code)]

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use futures::StreamExt;
use futures::stream::BoxStream;
use novidia_agent::{
    ApprovalDecision, ApprovalError, ApprovalRequest, ApprovalResolver, ChatProvider, ChatRequest,
    ProviderError, ProviderEvent,
};

/// Provider that replays queued responses, one per request.
#[derive(Debug, Default)]
pub struct FakeProvider {
    responses: Mutex<VecDeque<Vec<Result<ProviderEvent, ProviderError>>>>,
    requests: Mutex<Vec<ChatRequest>>,
}

impl FakeProvider {
    pub fn new(responses: Vec<Vec<ProviderEvent>>) -> Self {
        let responses = responses
            .into_iter()
            .map(|events| events.into_iter().chain([ProviderEvent::Done]).map(Ok).collect())
            .collect();
        Self::scripted(responses)
    }

    pub fn scripted(responses: VecDeque<Vec<Result<ProviderEvent, ProviderError>>>) -> Self {
        Self {
            responses: Mutex::new(responses),
            requests: Mutex::new(Vec::new()),
        }
    }

    pub fn requests(&self) -> Vec<ChatRequest> {
        self.requests
            .lock()
            .expect("requests mutex poisoned")
            .clone()
    }

    pub fn request_count(&self) -> usize {
        self.requests.lock().expect("requests mutex poisoned").len()
    }
}

#[async_trait]
impl ChatProvider for FakeProvider {
    fn id(&self) -> &str {
        "fake"
    }

    async fn stream(
        &self,
        request: ChatRequest,
    ) -> Result<BoxStream<'static, Result<ProviderEvent, ProviderError>>, ProviderError> {
        self.requests
            .lock()
            .expect("requests mutex poisoned")
            .push(request);
        let events = self
            .responses
            .lock()
            .expect("responses mutex poisoned")
            .pop_front()
            .unwrap_or_default();
        Ok(futures::stream::iter(events).boxed())
    }
}

/// Provider whose streams never produce an event.
#[derive(Debug, Default)]
pub struct SilentProvider;

#[async_trait]
impl ChatProvider for SilentProvider {
    fn id(&self) -> &str {
        "silent"
    }

    async fn stream(
        &self,
        _request: ChatRequest,
    ) -> Result<BoxStream<'static, Result<ProviderEvent, ProviderError>>, ProviderError> {
        Ok(futures::stream::pending().boxed())
    }
}

/// Resolver with a fixed decision.
pub struct FixedResolver {
    decision: ApprovalDecision,
}

impl FixedResolver {
    pub fn approved() -> Arc<Self> {
        Arc::new(Self {
            decision: ApprovalDecision::approved(),
        })
    }

    pub fn denied() -> Arc<Self> {
        Arc::new(Self {
            decision: ApprovalDecision::denied("o usuário recusou"),
        })
    }
}

#[async_trait]
impl ApprovalResolver for FixedResolver {
    async fn resolve(&self, _request: ApprovalRequest) -> Result<ApprovalDecision, ApprovalError> {
        Ok(self.decision.clone())
    }
}

/// Resolver that never answers.
pub struct NeverResolver;

#[async_trait]
impl ApprovalResolver for NeverResolver {
    async fn resolve(&self, _request: ApprovalRequest) -> Result<ApprovalDecision, ApprovalError> {
        std::future::pending().await
    }
}
