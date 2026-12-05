use async_trait::async_trait;

use crate::error::LlmResult;
use crate::http::AdapterConfig;
use crate::openai::OpenAiAdapter;
use crate::types::{ChatRequest, ModelInfo, StreamEvent};
use crate::{BoxStream, LlmAdapter};

/// Adapter for the local NVIDIA Playground proxy.
///
/// The proxy speaks the OpenAI-compatible protocol on `/v1/chat/completions`
/// and exposes `/v1/models`. Requests are serialized deterministically, so an
/// identical request sent while another one is still in flight is answered by
/// the proxy with the generation already running instead of a second one.
#[derive(Debug, Clone)]
pub struct NvidiaPlaygroundAdapter {
    inner: OpenAiAdapter,
}

impl NvidiaPlaygroundAdapter {
    pub const DEFAULT_BASE_URL: &'static str = "http://127.0.0.1:8788";
    pub const DEFAULT_ID: &'static str = "nvidia-playground";

    /// Adapter pointing at the default local proxy address.
    pub fn new() -> LlmResult<Self> {
        Self::with_config(Self::DEFAULT_BASE_URL, None, AdapterConfig::default())
    }

    pub fn with_config(
        base_url: impl Into<String>,
        api_key: Option<String>,
        config: AdapterConfig,
    ) -> LlmResult<Self> {
        let inner = OpenAiAdapter::with_config(base_url, api_key, config)?
            .with_adapter_id(Self::DEFAULT_ID);
        Ok(Self { inner })
    }

    pub fn base_url(&self) -> &str {
        self.inner.base_url()
    }

    pub fn config(&self) -> &AdapterConfig {
        self.inner.config()
    }
}

#[async_trait]
impl LlmAdapter for NvidiaPlaygroundAdapter {
    fn id(&self) -> &str {
        self.inner.id()
    }

    async fn models(&self) -> LlmResult<Vec<ModelInfo>> {
        self.inner.models().await
    }

    async fn stream(&self, request: ChatRequest) -> LlmResult<BoxStream<'static, StreamEvent>> {
        self.inner.stream(request).await
    }
}
