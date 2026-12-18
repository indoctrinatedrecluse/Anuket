//! Provider-agnostic request pacing and transient rate-limit retry.
//!
//! Wraps any [`ModelProvider`] with a minimum interval between requests
//! (derived from the per-provider `rate_limit_rpm` guardrail) and a bounded
//! retry with backoff when an endpoint answers 429 / "too many requests".
//! This keeps users from burning quota in tight agent loops even when the
//! upstream endpoint has no rate limiting of its own.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use tokio_util::sync::CancellationToken;

use crate::{
    ModelCapabilities, ModelError, ModelProvider, ModelRequest, ModelResponse, ModelStreamEvent,
};

pub struct RateLimitedProvider<P> {
    inner: P,
    min_interval: Duration,
    max_retries: u32,
    next_allowed: Mutex<Option<Instant>>,
}

impl<P> RateLimitedProvider<P> {
    /// Wrap `inner`, pacing requests to at most `requests_per_minute`.
    /// `0` disables pacing entirely.
    pub fn new(inner: P, requests_per_minute: u32) -> Self {
        let min_interval = if requests_per_minute == 0 {
            Duration::ZERO
        } else {
            Duration::from_millis((60_000 / u64::from(requests_per_minute)).max(1))
        };
        Self {
            inner,
            min_interval,
            max_retries: 2,
            next_allowed: Mutex::new(None),
        }
    }

    pub fn with_max_retries(mut self, max_retries: u32) -> Self {
        self.max_retries = max_retries;
        self
    }

    pub fn inner(&self) -> &P {
        &self.inner
    }

    pub fn min_interval(&self) -> Duration {
        self.min_interval
    }

    async fn wait_for_slot(&self, cancel: &CancellationToken) -> Result<(), ModelError> {
        if self.min_interval.is_zero() {
            return Ok(());
        }
        let wait = {
            let mut guard = self
                .next_allowed
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let now = Instant::now();
            let start = guard.filter(|slot| *slot > now).unwrap_or(now);
            *guard = Some(start + self.min_interval);
            start.saturating_duration_since(now)
        };
        if wait.is_zero() {
            return Ok(());
        }
        tokio::select! {
            _ = cancel.cancelled() => Err(ModelError::Cancelled),
            _ = tokio::time::sleep(wait) => Ok(()),
        }
    }

    async fn backoff(&self, attempt: u32, cancel: &CancellationToken) -> Result<(), ModelError> {
        let wait = Duration::from_secs(1u64 << attempt.min(4));
        tokio::select! {
            _ = cancel.cancelled() => Err(ModelError::Cancelled),
            _ = tokio::time::sleep(wait) => Ok(()),
        }
    }
}

fn is_rate_limit_error(err: &ModelError) -> bool {
    match err {
        ModelError::Provider(message) => {
            let lower = message.to_ascii_lowercase();
            lower.contains("429")
                || lower.contains("rate limit")
                || lower.contains("rate_limit")
                || lower.contains("too many requests")
                || lower.contains("quota exceeded")
        }
        _ => false,
    }
}

#[async_trait]
impl<P> ModelProvider for RateLimitedProvider<P>
where
    P: ModelProvider,
{
    async fn complete(
        &self,
        request: ModelRequest,
        cancel: CancellationToken,
    ) -> Result<ModelResponse, ModelError> {
        let mut attempt = 0;
        loop {
            self.wait_for_slot(&cancel).await?;
            match self.inner.complete(request.clone(), cancel.clone()).await {
                Ok(response) => return Ok(response),
                Err(err) if attempt < self.max_retries && is_rate_limit_error(&err) => {
                    self.backoff(attempt, &cancel).await?;
                    attempt += 1;
                }
                Err(err) => return Err(err),
            }
        }
    }

    async fn complete_streaming(
        &self,
        request: ModelRequest,
        cancel: CancellationToken,
        sink: &(dyn Fn(ModelStreamEvent) + Send + Sync),
    ) -> Result<ModelResponse, ModelError> {
        let mut attempt = 0;
        loop {
            self.wait_for_slot(&cancel).await?;
            let emitted = AtomicBool::new(false);
            let tracking = |event: ModelStreamEvent| {
                emitted.store(true, Ordering::Relaxed);
                sink(event);
            };
            match self
                .inner
                .complete_streaming(request.clone(), cancel.clone(), &tracking)
                .await
            {
                Ok(response) => return Ok(response),
                Err(err)
                    if attempt < self.max_retries
                        && !emitted.load(Ordering::Relaxed)
                        && is_rate_limit_error(&err) =>
                {
                    self.backoff(attempt, &cancel).await?;
                    attempt += 1;
                }
                Err(err) => return Err(err),
            }
        }
    }

    async fn capabilities(&self) -> Result<ModelCapabilities, ModelError> {
        self.inner.capabilities().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::EchoProvider;
    use std::sync::atomic::AtomicUsize;

    struct FlakyProvider {
        failures_left: AtomicUsize,
        calls: AtomicUsize,
    }

    #[async_trait]
    impl ModelProvider for FlakyProvider {
        async fn complete(
            &self,
            request: ModelRequest,
            _cancel: CancellationToken,
        ) -> Result<ModelResponse, ModelError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if self.failures_left.load(Ordering::SeqCst) > 0 {
                self.failures_left.fetch_sub(1, Ordering::SeqCst);
                return Err(ModelError::Provider("HTTP 429 Too Many Requests".into()));
            }
            EchoProvider.complete(request, CancellationToken::new()).await
        }

        async fn capabilities(&self) -> Result<ModelCapabilities, ModelError> {
            Ok(ModelCapabilities::default())
        }
    }

    #[test]
    fn rpm_maps_to_min_interval() {
        let provider = RateLimitedProvider::new(EchoProvider, 120);
        assert_eq!(provider.min_interval(), Duration::from_millis(500));
        let provider = RateLimitedProvider::new(EchoProvider, 0);
        assert_eq!(provider.min_interval(), Duration::ZERO);
    }

    #[test]
    fn recognises_rate_limit_messages() {
        assert!(is_rate_limit_error(&ModelError::Provider(
            "HTTP 429: Too Many Requests".into()
        )));
        assert!(!is_rate_limit_error(&ModelError::Provider(
            "invalid api key".into()
        )));
        assert!(!is_rate_limit_error(&ModelError::Cancelled));
    }

    #[tokio::test]
    async fn retries_transient_rate_limit_then_succeeds() {
        let inner = FlakyProvider {
            failures_left: AtomicUsize::new(1),
            calls: AtomicUsize::new(0),
        };
        // Build a wrapper that retries quickly: 0 is fine, backoff is 1s.
        let provider = RateLimitedProvider::new(inner, 0);
        let request = ModelRequest {
            messages: vec![crate::ChatMessage::user("hi")],
            ..Default::default()
        };
        let response = provider
            .complete(request, CancellationToken::new())
            .await
            .unwrap();
        assert!(response.text.starts_with("echo:"));
        assert_eq!(
            provider.inner().calls.load(std::sync::atomic::Ordering::SeqCst),
            2
        );
    }
}
