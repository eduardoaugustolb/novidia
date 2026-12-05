use std::collections::VecDeque;
use std::time::Duration;

use reqwest::Response;

use crate::error::{LlmError, LlmResult};
use crate::sse::{SseDecoder, SseEvent};

/// Reads a response body as a stream of Server-Sent Events.
pub(crate) struct SseSource {
    response: Response,
    decoder: SseDecoder,
    pending: VecDeque<SseEvent>,
    adapter: String,
    idle_timeout: Option<Duration>,
    finished: bool,
}

impl SseSource {
    pub fn new(
        response: Response,
        adapter: impl Into<String>,
        idle_timeout: Option<Duration>,
    ) -> Self {
        Self {
            response,
            decoder: SseDecoder::new(),
            pending: VecDeque::new(),
            adapter: adapter.into(),
            idle_timeout,
            finished: false,
        }
    }

    /// Returns the next decoded event, or `None` once the body ended.
    pub async fn next_event(&mut self) -> LlmResult<Option<SseEvent>> {
        loop {
            if let Some(event) = self.pending.pop_front() {
                return Ok(Some(event));
            }
            if self.finished {
                return Ok(None);
            }

            let chunk = match self.idle_timeout {
                Some(idle) => tokio::time::timeout(idle, self.response.chunk())
                    .await
                    .map_err(|_| LlmError::timeout(&self.adapter, idle))?,
                None => self.response.chunk().await,
            };

            let chunk = chunk.map_err(|error| LlmError::transport(&self.adapter, error))?;
            let Some(chunk) = chunk else {
                self.finished = true;
                for event in self.decoder.finish()? {
                    self.pending.push_back(event);
                }
                continue;
            };

            for event in self.decoder.push(&chunk)? {
                self.pending.push_back(event);
            }
        }
    }
}
