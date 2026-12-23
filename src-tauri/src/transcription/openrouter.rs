use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::{Duration, Instant};

use crate::error::AppError;
use crate::transcription::limits::MAX_MULTIPART_AUDIO_FILE_BYTES;
use crate::transcription::retry::{
    classify_http, classify_http_status, classify_io, classify_reqwest, error_category,
    error_chain, parse_retry_after, AttemptDecision, ClassifiedError, RetryClass, RetryPolicy,
    RetryScheduler,
};
use crate::transcription::{TranscriptionProvider, OPENAI_MODEL};

const DEFAULT_BASE: &str = "https://openrouter.ai/api/v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SttHttpOptions {
    pub http1_only: bool,
    pub pool_max_idle_per_host: usize,
}

pub fn stt_http_options() -> SttHttpOptions {
    SttHttpOptions {
        http1_only: true,
        pool_max_idle_per_host: 2,
    }
}

pub fn build_stt_client(connect_timeout: Duration) -> Result<reqwest::Client, AppError> {
    let opts = stt_http_options();
    let mut builder = reqwest::Client::builder()
        .tls_backend_rustls()
        .pool_max_idle_per_host(opts.pool_max_idle_per_host)
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(connect_timeout);
    if opts.http1_only {
        builder = builder.http1_only();
    }
    builder
        .build()
        .map_err(|e| AppError::ConnectionFailed(e.to_string()))
}

pub struct OpenRouterTransport {
    client: reqwest::Client,
    connect_timeout: Duration,
}

impl OpenRouterTransport {
    pub fn new(connect_timeout: Duration) -> Result<Self, AppError> {
        Ok(Self {
            client: build_stt_client(connect_timeout)?,
            connect_timeout,
        })
    }

    pub fn sync(&mut self, connect_timeout: Duration) -> Result<(), AppError> {
        if self.connect_timeout != connect_timeout {
            self.client = build_stt_client(connect_timeout)?;
            self.connect_timeout = connect_timeout;
        }
        Ok(())
    }

    pub fn client(&self) -> reqwest::Client {
        self.client.clone()
    }

    pub fn connect_timeout(&self) -> Duration {
        self.connect_timeout
    }
}

const PREWARM_BODY_LIMIT: usize = 256 * 1024;
const STT_BODY_LIMIT: usize = 4 * 1024 * 1024;
const ERROR_BODY_LIMIT: usize = 64 * 1024;
const MODEL_CATALOG_BODY_LIMIT: usize = 8 * 1024 * 1024;

#[derive(Debug)]
enum ResponseBodyError {
    Transport(reqwest::Error),
    TooLarge,
}

async fn bounded_response_body(
    mut response: reqwest::Response,
    limit: usize,
) -> Result<Vec<u8>, ResponseBodyError> {
    if response
        .content_length()
        .is_some_and(|length| length > limit as u64)
    {
        return Err(ResponseBodyError::TooLarge);
    }
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(ResponseBodyError::Transport)?
    {
        if chunk.len() > limit.saturating_sub(body.len()) {
            return Err(ResponseBodyError::TooLarge);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrewarmOutcome {
    Ready {
        status: u16,
        latency_ms: u64,
    },
    Failed {
        category: &'static str,
        latency_ms: u64,
    },
}

pub async fn prewarm_connection(client: &reqwest::Client) {
    match prewarm_connection_at(client, DEFAULT_BASE).await {
        PrewarmOutcome::Ready { status, latency_ms } => {
            tracing::debug!(status, latency_ms, "openrouter prewarm ready");
        }
        PrewarmOutcome::Failed {
            category,
            latency_ms,
        } => {
            tracing::debug!(category, latency_ms, "openrouter prewarm failed");
        }
    }
}

pub async fn prewarm_connection_at(client: &reqwest::Client, base_url: &str) -> PrewarmOutcome {
    let started = Instant::now();
    let base = base_url.trim_end_matches('/');
    let models = format!("{base}/models");
    let filtered = format!("{base}/models?output_modalities=transcription");
    match send_prewarm(client, &models, reqwest::Method::HEAD).await {
        Ok(status) if status != 405 && status != 501 => {
            return PrewarmOutcome::Ready {
                status,
                latency_ms: elapsed_ms(started),
            };
        }
        Ok(_) | Err(_) => {}
    }
    match send_prewarm(client, &filtered, reqwest::Method::GET).await {
        Ok(status) => PrewarmOutcome::Ready {
            status,
            latency_ms: elapsed_ms(started),
        },
        Err(err) => PrewarmOutcome::Failed {
            category: error_category(&classify_reqwest(&err).error),
            latency_ms: elapsed_ms(started),
        },
    }
}

fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

async fn send_prewarm(
    client: &reqwest::Client,
    url: &str,
    method: reqwest::Method,
) -> Result<u16, reqwest::Error> {
    let response = client
        .request(method, url)
        .timeout(Duration::from_secs(8))
        .send()
        .await?;
    let status = response.status().as_u16();
    finish_prewarm_body(response).await;
    Ok(status)
}

async fn finish_prewarm_body(response: reqwest::Response) {
    // Draining a small response permits connection reuse. A response of unknown
    // length is still bounded; discard its connection as soon as it exceeds it.
    let _ = bounded_response_body(response, PREWARM_BODY_LIMIT).await;
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TranscriptionSuccess {
    pub text: String,
    pub usage_json: Option<String>,
    pub cost: Option<f64>,
    pub estimated_openai_cost_usd: Option<f64>,
    pub generation_id: Option<String>,
    pub latency_ms: u128,
    pub attempt: u32,
    pub model: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SttModel {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SttProgress {
    Attempt(u32),
    Waiting {
        attempt: u32,
        delay: Duration,
    },
    Finished {
        attempt: u32,
        outcome: &'static str,
        http_status: Option<u16>,
        latency_ms: u128,
        category: Option<String>,
        cost_usd: Option<f64>,
        estimated_openai_cost_usd: Option<f64>,
    },
}

fn successful_http_attempt_progress(
    attempt: u32,
    latency_ms: u128,
    cost_usd: Option<f64>,
    estimated_openai_cost_usd: Option<f64>,
    cancelled_after_response: bool,
) -> SttProgress {
    SttProgress::Finished {
        attempt,
        outcome: if cancelled_after_response {
            "cancelled"
        } else {
            "success"
        },
        http_status: Some(200),
        latency_ms,
        category: cancelled_after_response.then(|| "cancelled".into()),
        cost_usd,
        estimated_openai_cost_usd,
    }
}

pub async fn transcribe_file(
    client: &reqwest::Client,
    base_url: &str,
    api_key: &str,
    model: &str,
    language: Option<&str>,
    path: &Path,
    policy: RetryPolicy,
    audio_duration: Duration,
    cancel: tokio::sync::watch::Receiver<bool>,
) -> Result<TranscriptionSuccess, AppError> {
    transcribe_file_with_progress(
        client,
        base_url,
        api_key,
        model,
        language,
        path,
        policy,
        audio_duration,
        cancel,
        |_| {},
    )
    .await
}

pub async fn transcribe_file_with_progress(
    client: &reqwest::Client,
    base_url: &str,
    api_key: &str,
    model: &str,
    language: Option<&str>,
    path: &Path,
    policy: RetryPolicy,
    audio_duration: Duration,
    cancel: tokio::sync::watch::Receiver<bool>,
    on_progress: impl FnMut(SttProgress) + Send,
) -> Result<TranscriptionSuccess, AppError> {
    transcribe_provider_file_with_progress(
        client,
        TranscriptionProvider::OpenRouter,
        base_url,
        api_key,
        model,
        language,
        path,
        policy,
        audio_duration,
        cancel,
        on_progress,
    )
    .await
}

pub(crate) async fn transcribe_provider_file_with_progress(
    client: &reqwest::Client,
    provider: TranscriptionProvider,
    base_url: &str,
    api_key: &str,
    model: &str,
    language: Option<&str>,
    path: &Path,
    policy: RetryPolicy,
    audio_duration: Duration,
    cancel: tokio::sync::watch::Receiver<bool>,
    mut on_progress: impl FnMut(SttProgress) + Send,
) -> Result<TranscriptionSuccess, AppError> {
    if !path.exists() {
        return Err(AppError::StorageFailed("processed audio missing".into()));
    }
    let meta = std::fs::metadata(path).map_err(|e| AppError::StorageFailed(e.to_string()))?;
    if meta.len() > MAX_MULTIPART_AUDIO_FILE_BYTES {
        return Err(AppError::RecordingTooLarge);
    }
    let mut scheduler = RetryScheduler::new(policy.clone(), Instant::now());
    let mut cancel = cancel;
    loop {
        if *cancel.borrow() {
            return Err(AppError::Cancelled);
        }
        match scheduler.start_attempt(Instant::now(), audio_duration) {
            AttemptDecision::GiveUp(err) => return Err(err),
            AttemptDecision::Wait { delay, attempt } => {
                on_progress(SttProgress::Waiting { attempt, delay });
                if wait_or_cancel(&mut cancel, delay).await {
                    return Err(AppError::Cancelled);
                }
            }
            AttemptDecision::Run { attempt, timeout } => {
                on_progress(SttProgress::Attempt(attempt));
                tracing::info!(
                    attempt,
                    timeout_ms = timeout.as_millis() as u64,
                    "stt attempt"
                );
                let started = Instant::now();
                let mut executing = false;
                let outcome = tokio::select! {
                    biased;
                    _ = cancelled(&mut cancel) => None,
                    result = one_attempt(
                        client,
                        provider,
                        base_url,
                        api_key,
                        model,
                        language,
                        path,
                        policy.connect_timeout,
                        timeout,
                        &mut executing,
                    ) => Some(result),
                };
                match outcome {
                    // Cancellation during WAV loading or the progress callback
                    // has no provider attempt to include in usage statistics.
                    None if !executing => return Err(AppError::Cancelled),
                    None => {
                        on_progress(SttProgress::Finished {
                            attempt,
                            outcome: "cancelled",
                            http_status: None,
                            latency_ms: started.elapsed().as_millis(),
                            category: Some("cancelled".into()),
                            cost_usd: None,
                            estimated_openai_cost_usd: None,
                        });
                        return Err(AppError::Cancelled);
                    }
                    Some(Ok(mut success)) => {
                        let cancelled_after_response = *cancel.borrow();
                        let latency_ms = started.elapsed().as_millis();
                        success.attempt = attempt;
                        success.latency_ms = latency_ms;
                        success.model = model.to_string();
                        on_progress(successful_http_attempt_progress(
                            attempt,
                            latency_ms,
                            success.cost,
                            success.estimated_openai_cost_usd,
                            cancelled_after_response,
                        ));
                        if cancelled_after_response {
                            return Err(AppError::Cancelled);
                        }
                        return Ok(success);
                    }
                    Some(Err(classified)) => {
                        tracing::warn!(
                            attempt,
                            status = classified.http_status,
                            category = error_category(&classified.error),
                            retryable = classified.class == RetryClass::Retryable,
                            latency_ms = started.elapsed().as_millis() as u64,
                            error = %classified.error,
                            "stt attempt failed"
                        );
                        match scheduler.after_failure(&classified, Instant::now(), 0.08) {
                            AttemptDecision::GiveUp(err) => {
                                on_progress(SttProgress::Finished {
                                    attempt,
                                    outcome: "error",
                                    http_status: classified.http_status,
                                    latency_ms: started.elapsed().as_millis(),
                                    category: Some(error_category(&classified.error).into()),
                                    cost_usd: classified.cost_usd,
                                    estimated_openai_cost_usd: classified.estimated_openai_cost_usd,
                                });
                                return Err(err);
                            }
                            AttemptDecision::Wait {
                                delay,
                                attempt: wait_attempt,
                            } => {
                                on_progress(SttProgress::Finished {
                                    attempt,
                                    outcome: "error",
                                    http_status: classified.http_status,
                                    latency_ms: started.elapsed().as_millis(),
                                    category: Some(error_category(&classified.error).into()),
                                    cost_usd: classified.cost_usd,
                                    estimated_openai_cost_usd: classified.estimated_openai_cost_usd,
                                });
                                tracing::warn!(
                                    attempt,
                                    delay_ms = delay.as_millis() as u64,
                                    status = classified.http_status,
                                    "retrying transcription"
                                );
                                on_progress(SttProgress::Waiting {
                                    attempt: wait_attempt,
                                    delay,
                                });
                                if wait_or_cancel(&mut cancel, delay).await {
                                    return Err(AppError::Cancelled);
                                }
                            }
                            AttemptDecision::Run { .. } => {}
                        }
                    }
                }
            }
        }
    }
}

async fn cancelled(cancel: &mut tokio::sync::watch::Receiver<bool>) {
    loop {
        if *cancel.borrow() {
            return;
        }
        if cancel.changed().await.is_err() {
            return;
        }
    }
}

async fn wait_or_cancel(cancel: &mut tokio::sync::watch::Receiver<bool>, delay: Duration) -> bool {
    tokio::select! {
        biased;
        _ = cancelled(cancel) => true,
        _ = tokio::time::sleep(delay) => *cancel.borrow(),
    }
}

async fn one_attempt(
    client: &reqwest::Client,
    provider: TranscriptionProvider,
    base_url: &str,
    api_key: &str,
    model: &str,
    language: Option<&str>,
    path: &Path,
    connect_timeout: Duration,
    timeout: Duration,
    executing: &mut bool,
) -> Result<TranscriptionSuccess, ClassifiedError> {
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("audio.wav")
        .to_string();
    let bytes = tokio::fs::read(path)
        .await
        .map_err(|e| classify_io(&e.to_string()))?;
    let part = reqwest::multipart::Part::bytes(bytes)
        .file_name(file_name)
        .mime_str("audio/wav")
        .map_err(|e| classify_io(&e.to_string()))?;
    let mut form = reqwest::multipart::Form::new()
        .text("model", model.to_string())
        .part("file", part);
    if let Some(lang) = language {
        if lang != "auto" {
            let field = match provider {
                TranscriptionProvider::OpenRouter => "language",
                TranscriptionProvider::OpenAi => "languages[]",
            };
            form = form.text(field, lang.to_string());
        }
    }
    let url = format!("{}/audio/transcriptions", base_url.trim_end_matches('/'));
    let attempt_started = Instant::now();
    let request = client.post(url).bearer_auth(api_key);
    let request = if provider == TranscriptionProvider::OpenRouter {
        request
            .header("HTTP-Referer", crate::app::lifecycle::GITHUB_REPO_URL)
            .header("X-Title", "Voxely")
    } else {
        request
    };
    let request = request
        .multipart(form)
        .timeout(timeout)
        .build()
        .map_err(|e| classify_reqwest(&e))?;
    tracing::debug!(
        connect_timeout_ms = connect_timeout.as_millis() as u64,
        request_timeout_ms = timeout.as_millis() as u64,
        "stt http execute"
    );
    *executing = true;
    let response = client.execute(request).await.map_err(|e| {
        let classified = classify_reqwest(&e);
        tracing::info!(
            latency_ms = attempt_started.elapsed().as_millis() as u64,
            category = error_category(&classified.error),
            retryable = classified.class == RetryClass::Retryable,
            "stt transport attempt failed"
        );
        classified
    })?;
    let status = response.status().as_u16();
    let generation_id = response
        .headers()
        .get("x-generation-id")
        .and_then(|v| v.to_str().ok())
        .map(ToOwned::to_owned);
    let retry_after = response
        .headers()
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| parse_retry_after(v, chrono::Utc::now()));
    let successful = (200..300).contains(&status);
    let bytes = match bounded_response_body(
        response,
        if successful {
            STT_BODY_LIMIT
        } else {
            ERROR_BODY_LIMIT
        },
    )
    .await
    {
        Ok(bytes) => bytes,
        Err(ResponseBodyError::Transport(_)) if !successful => {
            // Headers already establish whether a retry is allowed and when.
            return Err(classify_http_status(status, retry_after));
        }
        Err(ResponseBodyError::Transport(error)) => {
            // Response::chunk failed before the complete payload arrived. This
            // is a broken stream, unlike a complete but malformed JSON response.
            let mut failure = classify_reqwest(&error);
            failure.http_status = Some(status);
            failure.class = RetryClass::Retryable;
            return Err(failure);
        }
        Err(ResponseBodyError::TooLarge) if !successful => {
            return Err(classify_http(status, retry_after, ""));
        }
        Err(ResponseBodyError::TooLarge) => {
            return Err(ClassifiedError {
                class: RetryClass::Terminal,
                error: AppError::ResponseMalformed,
                http_status: Some(status),
                retry_after: None,
                cost_usd: None,
                estimated_openai_cost_usd: None,
            });
        }
    };
    let body = String::from_utf8_lossy(&bytes);
    if !(200..300).contains(&status) {
        tracing::warn!(status, "stt http error");
        return Err(match provider {
            TranscriptionProvider::OpenRouter => classify_http(status, retry_after, &body),
            TranscriptionProvider::OpenAi => classify_openai_http(status, retry_after, &body),
        });
    }
    let parsed: serde_json::Value = serde_json::from_str(&body).map_err(|_| ClassifiedError {
        class: crate::transcription::retry::RetryClass::Terminal,
        error: AppError::ResponseMalformed,
        http_status: Some(status),
        retry_after: None,
        cost_usd: None,
        estimated_openai_cost_usd: None,
    })?;
    let usage = parsed.get("usage");
    // Only OpenRouter provides a confirmed USD cost in the transcription response.
    let cost = usage
        .filter(|_| provider == TranscriptionProvider::OpenRouter)
        .and_then(|u| u.get("cost"))
        .and_then(|v| v.as_f64())
        .filter(|cost| cost.is_finite() && *cost >= 0.0);
    let estimated_openai_cost_usd = usage
        .filter(|_| provider == TranscriptionProvider::OpenAi)
        .and_then(|usage| super::estimate_openai_cost_usd(model, usage));
    let text = parsed
        .get("text")
        .and_then(|v| v.as_str())
        .ok_or(ClassifiedError {
            class: crate::transcription::retry::RetryClass::Terminal,
            error: AppError::ResponseMalformed,
            http_status: Some(status),
            retry_after: None,
            cost_usd: cost,
            estimated_openai_cost_usd,
        })?
        .to_string();
    Ok(TranscriptionSuccess {
        text,
        usage_json: usage.map(|u| u.to_string()),
        cost,
        estimated_openai_cost_usd,
        generation_id,
        latency_ms: 0,
        attempt: 1,
        model: model.to_string(),
    })
}

fn classify_openai_http(status: u16, retry_after: Option<Duration>, body: &str) -> ClassifiedError {
    if status == 429
        && serde_json::from_str::<serde_json::Value>(body)
            .ok()
            .is_some_and(|value| value["error"]["code"] == "insufficient_quota")
    {
        return ClassifiedError {
            class: RetryClass::Terminal,
            error: AppError::QuotaExceeded,
            http_status: Some(status),
            retry_after: None,
            cost_usd: None,
            estimated_openai_cost_usd: None,
        };
    }
    classify_http_status(status, retry_after)
}

pub(crate) async fn check_openai_model(
    client: &reqwest::Client,
    key: &str,
) -> Result<String, AppError> {
    let response = client
        .get(format!(
            "{}/models/{OPENAI_MODEL}",
            TranscriptionProvider::OpenAi.base_url()
        ))
        .bearer_auth(key)
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .map_err(|error| classify_reqwest(&error).error)?;
    let status = response.status().as_u16();
    if !response.status().is_success() {
        return Err(classify_http(status, None, "").error);
    }
    let body = bounded_response_body(response, ERROR_BODY_LIMIT)
        .await
        .map_err(|_| AppError::ResponseMalformed)?;
    let value: serde_json::Value =
        serde_json::from_slice(&body).map_err(|_| AppError::ResponseMalformed)?;
    if value.get("id").and_then(serde_json::Value::as_str) != Some(OPENAI_MODEL) {
        return Err(AppError::ResponseMalformed);
    }
    Ok(OPENAI_MODEL.into())
}

pub async fn list_transcription_models(
    client: &reqwest::Client,
    api_key: &str,
) -> Result<Vec<SttModel>, AppError> {
    let response = client
        .get(format!(
            "{DEFAULT_BASE}/models?output_modalities=transcription"
        ))
        .bearer_auth(api_key)
        .header("HTTP-Referer", crate::app::lifecycle::GITHUB_REPO_URL)
        .header("X-Title", "Voxely")
        .timeout(Duration::from_secs(8))
        .send()
        .await
        .map_err(|e| AppError::ConnectionFailed(error_chain(&e)))?;
    if !response.status().is_success() {
        return Err(AppError::ProviderUnavailable);
    }
    parse_model_catalog(response).await
}

async fn parse_model_catalog(response: reqwest::Response) -> Result<Vec<SttModel>, AppError> {
    let body = bounded_response_body(response, MODEL_CATALOG_BODY_LIMIT)
        .await
        .map_err(|error| match error {
            ResponseBodyError::Transport(error) => AppError::ConnectionFailed(error_chain(&error)),
            ResponseBodyError::TooLarge => AppError::ResponseMalformed,
        })?;
    let json: serde_json::Value =
        serde_json::from_slice(&body).map_err(|_| AppError::ResponseMalformed)?;
    let mut models = Vec::new();
    if let Some(data) = json.get("data").and_then(|d| d.as_array()) {
        for item in data {
            if let Some(id) = item.get("id").and_then(|v| v.as_str()) {
                models.push(SttModel {
                    id: id.to_string(),
                    name: item
                        .get("name")
                        .and_then(|v| v.as_str())
                        .unwrap_or(id)
                        .to_string(),
                });
            }
        }
    }
    Ok(models)
}

pub fn ensure_transcription_model_available(
    selected_model: &str,
    models: &[SttModel],
) -> Result<(), AppError> {
    if models.iter().any(|model| model.id == selected_model) {
        Ok(())
    } else {
        Err(AppError::InvalidModel(selected_model.to_string()))
    }
}

pub fn default_base_url() -> &'static str {
    DEFAULT_BASE
}

#[cfg(test)]
mod tests {
    use super::*;
    use httpmock::prelude::*;
    use std::io::Write;

    fn wav_fixture(dir: &std::path::Path) -> std::path::PathBuf {
        let path = dir.join("a.wav");
        crate::audio::capture::write_pcm16_wav(&path, 48_000, &[0.1; 4800]).unwrap();
        path
    }

    #[tokio::test]
    async fn openai_uses_only_its_contract_and_estimates_duration_separately() {
        let server = MockServer::start_async().await;
        let expected_body = "name=\"languages[]\"";
        let service = server.mock(|when, then| {
            when.method(POST)
                .path("/v1/audio/transcriptions")
                .header("authorization", "Bearer openai-fixture-key")
                .header_missing("http-referer")
                .header_missing("x-title")
                .body_includes(expected_body)
                .body_includes(OPENAI_MODEL)
                .body_includes("ru");
            then.status(200).json_body(serde_json::json!({
                "text": "Привет",
                "usage": { "type": "duration", "seconds": 15, "cost": 99.0 }
            }));
        });
        let dir = tempfile::tempdir().unwrap();
        let path = wav_fixture(dir.path());
        let (_tx, rx) = tokio::sync::watch::channel(false);
        let mut progress = Vec::new();
        let result = transcribe_provider_file_with_progress(
            &build_stt_client(Duration::from_secs(2)).unwrap(),
            TranscriptionProvider::OpenAi,
            &format!("{}/v1", server.base_url()),
            "openai-fixture-key",
            OPENAI_MODEL,
            Some("ru"),
            &path,
            RetryPolicy::default(),
            Duration::from_millis(100),
            rx,
            |event| progress.push(event),
        )
        .await
        .unwrap();
        service.assert();
        assert_eq!(result.text, "Привет");
        assert_eq!(result.cost, None);
        let expected_estimate = 0.001125;
        assert!((result.estimated_openai_cost_usd.unwrap() - expected_estimate).abs() < 1e-12);
        assert!(result.usage_json.unwrap().contains("seconds"));
        assert!(progress.iter().any(|event| matches!(
            event,
            SttProgress::Finished {
                outcome: "success",
                cost_usd: None,
                estimated_openai_cost_usd: Some(estimate),
                ..
            } if (estimate - expected_estimate).abs() < 1e-12
        )));
    }

    #[test]
    fn openai_quota_exhaustion_is_terminal_but_throttling_can_retry() {
        let quota = classify_openai_http(429, None, r#"{"error":{"code":"insufficient_quota"}}"#);
        assert_eq!(quota.class, RetryClass::Terminal);
        assert_eq!(quota.error, AppError::QuotaExceeded);
        let throttle = classify_openai_http(429, Some(Duration::from_secs(2)), "");
        assert_eq!(throttle.class, RetryClass::Retryable);
        assert_eq!(throttle.retry_after, Some(Duration::from_secs(2)));
    }

    #[tokio::test]
    async fn transcription_transport_refuses_redirects() {
        let server = MockServer::start_async().await;
        let redirect = server.mock(|when, then| {
            when.method(POST).path("/v1/audio/transcriptions");
            then.status(303).header("location", "/unexpected");
        });
        let unexpected = server.mock(|when, then| {
            when.path("/unexpected");
            then.status(200).body("{}");
        });
        let dir = tempfile::tempdir().unwrap();
        let result = one_attempt(
            &build_stt_client(Duration::from_secs(2)).unwrap(),
            TranscriptionProvider::OpenAi,
            &format!("{}/v1", server.base_url()),
            "fixture-key",
            OPENAI_MODEL,
            None,
            &wav_fixture(dir.path()),
            Duration::from_secs(2),
            Duration::from_secs(2),
            &mut false,
        )
        .await
        .unwrap_err();
        assert_eq!(result.http_status, Some(303));
        redirect.assert_calls(1);
        unexpected.assert_calls(0);
    }

    #[test]
    fn selected_model_must_be_in_transcription_catalog() {
        let models = vec![SttModel {
            id: "openai/gpt-transcribe".into(),
            name: "GPT Transcribe".into(),
        }];
        assert!(ensure_transcription_model_available("openai/gpt-transcribe", &models).is_ok());
        assert!(matches!(
            ensure_transcription_model_available("custom/unavailable", &models),
            Err(AppError::InvalidModel(model)) if model == "custom/unavailable"
        ));
    }

    #[test]
    fn cancelled_success_response_keeps_provider_cost_and_http_status() {
        assert_eq!(
            successful_http_attempt_progress(2, 125, Some(0.031), None, true),
            SttProgress::Finished {
                attempt: 2,
                outcome: "cancelled",
                http_status: Some(200),
                latency_ms: 125,
                category: Some("cancelled".into()),
                cost_usd: Some(0.031),
                estimated_openai_cost_usd: None,
            }
        );
    }

    #[tokio::test]
    async fn success_200() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(POST).path("/audio/transcriptions");
            then.status(200)
                .header("x-generation-id", "gen_1")
                .json_body(serde_json::json!({"text":"hello","usage":{"seconds":1.0,"cost":0.01}}));
        });
        let dir = tempfile::tempdir().unwrap();
        let path = wav_fixture(dir.path());
        let client = reqwest::Client::new();
        let (_tx, rx) = tokio::sync::watch::channel(false);
        let result = transcribe_file(
            &client,
            &server.base_url(),
            "test-key",
            "openai/gpt-transcribe",
            None,
            &path,
            RetryPolicy::default(),
            Duration::from_secs(1),
            rx,
        )
        .await
        .unwrap();
        assert_eq!(result.text, "hello");
        assert_eq!(result.generation_id.as_deref(), Some("gen_1"));
    }

    #[tokio::test]
    async fn reports_attempt_progress() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(POST).path("/audio/transcriptions");
            then.status(200).json_body(serde_json::json!({"text":"ok"}));
        });
        let dir = tempfile::tempdir().unwrap();
        let path = wav_fixture(dir.path());
        let client = reqwest::Client::new();
        let (_tx, rx) = tokio::sync::watch::channel(false);
        let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let events_for_cb = events.clone();
        transcribe_file_with_progress(
            &client,
            &server.base_url(),
            "test-key",
            "openai/gpt-transcribe",
            None,
            &path,
            RetryPolicy::default(),
            Duration::from_secs(1),
            rx,
            move |progress| events_for_cb.lock().unwrap().push(progress),
        )
        .await
        .unwrap();
        let recorded = events.lock().unwrap().clone();
        assert!(matches!(recorded.first(), Some(SttProgress::Attempt(1))));
        assert!(recorded.iter().any(|event| matches!(
            event,
            SttProgress::Finished {
                attempt: 1,
                outcome: "success",
                ..
            }
        )));
    }

    #[tokio::test]
    async fn reports_waiting_then_second_attempt_after_retryable_failure() {
        let server = MockServer::start();
        let mut busy = server.mock(|when, then| {
            when.method(POST).path("/audio/transcriptions");
            then.status(503).body("busy");
        });
        let dir = tempfile::tempdir().unwrap();
        let path = wav_fixture(dir.path());
        let client = reqwest::Client::new();
        let (_tx, rx) = tokio::sync::watch::channel(false);
        let mut policy = RetryPolicy::default();
        policy.additional_retries = 3;
        policy.initial_retry_delay = Duration::from_millis(20);
        policy.max_retry_delay = Duration::from_millis(50);
        let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let events_for_cb = events.clone();
        let base = server.base_url();
        let transcribe = transcribe_file_with_progress(
            &client,
            &base,
            "k",
            "openai/gpt-transcribe",
            None,
            &path,
            policy,
            Duration::from_millis(200),
            rx,
            move |progress| events_for_cb.lock().unwrap().push(progress),
        );
        let switch = async {
            loop {
                if busy.calls() >= 1 {
                    busy.delete();
                    server.mock(|when, then| {
                        when.method(POST).path("/audio/transcriptions");
                        then.status(200)
                            .json_body(serde_json::json!({"text": "ok"}));
                    });
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        let (result, _) = tokio::join!(transcribe, switch);
        assert_eq!(result.unwrap().text, "ok");
        let recorded = events.lock().unwrap().clone();
        assert!(matches!(recorded.first(), Some(SttProgress::Attempt(1))));
        assert!(recorded
            .iter()
            .any(|event| matches!(event, SttProgress::Waiting { attempt: 1, .. })));
        assert!(recorded
            .iter()
            .any(|event| matches!(event, SttProgress::Attempt(2))));
    }

    #[tokio::test]
    async fn no_retry_on_401() {
        let server = MockServer::start();
        let mock = server.mock(|when, then| {
            when.method(POST).path("/audio/transcriptions");
            then.status(401).body("nope");
        });
        let dir = tempfile::tempdir().unwrap();
        let path = wav_fixture(dir.path());
        let client = reqwest::Client::new();
        let (_tx, rx) = tokio::sync::watch::channel(false);
        let err = transcribe_file(
            &client,
            &server.base_url(),
            "bad",
            "openai/gpt-transcribe",
            None,
            &path,
            RetryPolicy::default(),
            Duration::from_secs(1),
            rx,
        )
        .await
        .unwrap_err();
        assert_eq!(err, AppError::InvalidApiKey);
        mock.assert_calls(1);
    }

    #[tokio::test]
    async fn retries_503_then_success() {
        let server = MockServer::start();
        let mut busy = server.mock(|when, then| {
            when.method(POST).path("/audio/transcriptions");
            then.status(503).body("busy");
        });
        let dir = tempfile::tempdir().unwrap();
        let path = wav_fixture(dir.path());
        let client = reqwest::Client::new();
        let (_tx, rx) = tokio::sync::watch::channel(false);
        let mut policy = RetryPolicy::default();
        policy.additional_retries = 2;
        policy.initial_retry_delay = Duration::from_millis(20);
        policy.max_retry_delay = Duration::from_millis(50);
        policy.total_operation_timeout = Duration::from_secs(5);
        let base = server.base_url();
        let transcribe = transcribe_file(
            &client,
            &base,
            "k",
            "openai/gpt-transcribe",
            None,
            &path,
            policy,
            Duration::from_millis(200),
            rx,
        );
        let switch = async {
            loop {
                if busy.calls() >= 1 {
                    busy.delete();
                    server.mock(|when, then| {
                        when.method(POST).path("/audio/transcriptions");
                        then.status(200)
                            .json_body(serde_json::json!({"text": "ok"}));
                    });
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        let (result, _) = tokio::join!(transcribe, switch);
        let result = result.unwrap();
        assert_eq!(result.text, "ok");
        assert!(result.attempt >= 2);
    }

    #[test]
    fn stt_client_reuses_idle_http1_pool() {
        let opts = stt_http_options();
        assert!(opts.http1_only);
        assert_eq!(opts.pool_max_idle_per_host, 2);
        let client = build_stt_client(Duration::from_secs(8)).expect("production STT client");
        drop(client);
    }

    #[test]
    fn transport_rebuilds_only_when_connect_timeout_changes() {
        let mut transport = OpenRouterTransport::new(Duration::from_secs(8)).unwrap();
        transport.sync(Duration::from_secs(8)).unwrap();
        assert_eq!(transport.connect_timeout(), Duration::from_secs(8));
        transport.sync(Duration::from_secs(3)).unwrap();
        assert_eq!(transport.connect_timeout(), Duration::from_secs(3));
    }

    async fn serve_keep_alive_http(
        listener: tokio::net::TcpListener,
        accepted: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    ) {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                continue;
            };
            accepted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            tokio::spawn(handle_keep_alive_conn(stream));
        }
    }

    async fn handle_keep_alive_conn(mut stream: tokio::net::TcpStream) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut buf = Vec::new();
        let mut tmp = [0u8; 2048];
        loop {
            let n = match stream.read(&mut tmp).await {
                Ok(0) => return,
                Ok(n) => n,
                Err(_) => return,
            };
            buf.extend_from_slice(&tmp[..n]);
            while let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                let header = String::from_utf8_lossy(&buf[..end]);
                let is_head = header.starts_with("HEAD ");
                buf.drain(..end + 4);
                let body = b"{\"data\":[]}";
                let mut response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n",
                    body.len()
                );
                if !is_head {
                    response.push_str(std::str::from_utf8(body).unwrap());
                }
                if stream.write_all(response.as_bytes()).await.is_err() {
                    return;
                }
            }
        }
    }

    #[tokio::test]
    async fn prewarm_and_follow_up_reuse_one_http1_socket() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let accepted = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let accepted_for_server = accepted.clone();
        tokio::spawn(serve_keep_alive_http(listener, accepted_for_server));
        let client = build_stt_client(Duration::from_secs(2)).unwrap();
        let base = format!("http://{addr}");
        let outcome = prewarm_connection_at(&client, &base).await;
        assert!(
            matches!(outcome, PrewarmOutcome::Ready { status: 200, .. }),
            "prewarm outcome {outcome:?}"
        );
        let follow = client.get(format!("{base}/models")).send().await.unwrap();
        assert_eq!(follow.status().as_u16(), 200);
        let _ = follow.bytes().await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(
            accepted.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "prewarm and follow-up must share one HTTP/1 socket"
        );
    }

    #[tokio::test]
    async fn cancel_aborts_in_flight_http() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(POST).path("/audio/transcriptions");
            then.status(200)
                .delay(Duration::from_secs(8))
                .json_body(serde_json::json!({"text":"late"}));
        });
        let dir = tempfile::tempdir().unwrap();
        let path = wav_fixture(dir.path());
        let client = reqwest::Client::new();
        let base = server.base_url();
        let (tx, rx) = tokio::sync::watch::channel(false);
        let transcribe = transcribe_file(
            &client,
            &base,
            "k",
            "openai/gpt-transcribe",
            None,
            &path,
            RetryPolicy::default(),
            Duration::from_secs(1),
            rx,
        );
        let cancel = async {
            tokio::time::sleep(Duration::from_millis(80)).await;
            let _ = tx.send(true);
        };
        let (result, _) = tokio::join!(transcribe, cancel);
        assert_eq!(result.unwrap_err(), AppError::Cancelled);
    }

    #[tokio::test]
    async fn malformed_200_is_terminal() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(POST).path("/audio/transcriptions");
            then.status(200).body("{}");
        });
        let dir = tempfile::tempdir().unwrap();
        let path = wav_fixture(dir.path());
        let client = reqwest::Client::new();
        let (_tx, rx) = tokio::sync::watch::channel(false);
        let err = transcribe_file(
            &client,
            &server.base_url(),
            "k",
            "openai/gpt-transcribe",
            None,
            &path,
            RetryPolicy {
                automatic_retries: false,
                ..RetryPolicy::default()
            },
            Duration::from_millis(100),
            rx,
        )
        .await
        .unwrap_err();
        assert_eq!(err, AppError::ResponseMalformed);
    }

    #[tokio::test]
    async fn malformed_openai_transcript_retains_reported_duration_estimate() {
        let server = MockServer::start_async().await;
        let service = server.mock(|when, then| {
            when.method(POST).path("/audio/transcriptions");
            then.status(200).json_body(serde_json::json!({
                "usage": { "type": "duration", "seconds": 60 }
            }));
        });
        let dir = tempfile::tempdir().unwrap();
        let (_tx, rx) = tokio::sync::watch::channel(false);
        let mut progress = Vec::new();
        let result = transcribe_provider_file_with_progress(
            &build_stt_client(Duration::from_secs(2)).unwrap(),
            TranscriptionProvider::OpenAi,
            &server.base_url(),
            "openai-fixture-key",
            OPENAI_MODEL,
            None,
            &wav_fixture(dir.path()),
            RetryPolicy::default(),
            Duration::from_secs(1),
            rx,
            |event| progress.push(event),
        )
        .await;
        service.assert();
        assert_eq!(result.unwrap_err(), AppError::ResponseMalformed);
        assert!(progress.iter().any(|event| matches!(
            event,
            SttProgress::Finished {
                outcome: "error",
                http_status: Some(200),
                cost_usd: None,
                estimated_openai_cost_usd: Some(estimate),
                ..
            } if (estimate - 0.0045).abs() < 1e-12
        )));
    }

    #[tokio::test]
    async fn malformed_200_keeps_confirmed_cost_in_progress_and_usage_journal() {
        use crate::history::repository::{new_recording, HistoryRepo, TranscriptionAttempt};
        for body in [
            serde_json::json!({"usage":{"cost":0.01}}),
            serde_json::json!({"text":null,"usage":{"cost":0.01}}),
            serde_json::json!({"text":42,"usage":{"cost":0.01}}),
        ] {
            let server = MockServer::start();
            let mock = server.mock(|when, then| {
                when.method(POST).path("/audio/transcriptions");
                then.status(200).json_body(body);
            });
            let dir = tempfile::tempdir().unwrap();
            let path = wav_fixture(dir.path());
            let client = reqwest::Client::new();
            let (_tx, rx) = tokio::sync::watch::channel(false);
            let mut events = Vec::new();
            let result = transcribe_file_with_progress(
                &client,
                &server.base_url(),
                "test-key",
                "vendor/model",
                None,
                &path,
                RetryPolicy {
                    automatic_retries: false,
                    ..Default::default()
                },
                Duration::from_secs(1),
                rx,
                |progress| events.push(progress),
            )
            .await;
            assert_eq!(result.unwrap_err(), AppError::ResponseMalformed);
            mock.assert_calls(1);
            let finished = events
                .iter()
                .find_map(|event| match event {
                    SttProgress::Finished {
                        outcome,
                        http_status,
                        cost_usd,
                        ..
                    } => Some((*outcome, *http_status, *cost_usd)),
                    _ => None,
                })
                .unwrap();
            assert_eq!(finished, ("error", Some(200), Some(0.01)));
            let repo = HistoryRepo::open(&dir.path().join("usage.db")).unwrap();
            let rec = new_recording("vendor/model".into());
            repo.insert(&rec).unwrap();
            repo.record_attempt(
                &TranscriptionAttempt {
                    id: "malformed-cost".into(),
                    recording_id: rec.id.clone(),
                    attempt_number: 1,
                    started_at: rec.created_at,
                    ended_at: Some(rec.created_at),
                    outcome: finished.0.into(),
                    error_category: Some("response_malformed".into()),
                    http_status: finished.1.map(i64::from),
                    latency_ms: Some(1),
                },
                finished.2,
            )
            .unwrap();
            let stats = repo
                .get_usage_statistics(
                    rec.created_at,
                    rec.created_at + chrono::Duration::seconds(1),
                )
                .unwrap();
            assert_eq!(stats.api_requests, 1);
            assert_eq!(stats.unpriced_attempts, 0);
            assert_eq!(stats.reported_cost_usd, 0.01);
        }
    }

    #[tokio::test]
    async fn malformed_200_does_not_invent_or_accept_invalid_cost() {
        for cost in [
            serde_json::Value::Null,
            serde_json::json!(-1),
            serde_json::json!("0.01"),
        ] {
            let server = MockServer::start();
            server.mock(|when, then| {
                when.method(POST).path("/audio/transcriptions");
                then.status(200)
                    .json_body(serde_json::json!({"usage":{"cost":cost}}));
            });
            let dir = tempfile::tempdir().unwrap();
            let path = wav_fixture(dir.path());
            let error = one_attempt(
                &reqwest::Client::new(),
                TranscriptionProvider::OpenRouter,
                &server.base_url(),
                "test-key",
                "vendor/model",
                None,
                &path,
                Duration::from_secs(1),
                Duration::from_secs(1),
                &mut false,
            )
            .await
            .err()
            .unwrap();
            assert_eq!(error.error, AppError::ResponseMalformed);
            assert_eq!(error.cost_usd, None);
        }
    }

    #[test]
    fn fixture_writer() {
        let mut f = tempfile::NamedTempFile::new().unwrap();
        writeln!(f, "ok").unwrap();
    }

    async fn body_response_server(
        body: Vec<u8>,
        chunked: bool,
        finish: bool,
    ) -> (
        String,
        tokio::task::JoinHandle<()>,
        tokio::sync::oneshot::Receiver<()>,
    ) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (sent, received) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut headers = Vec::new();
            let mut buffer = [0; 2048];
            while !headers.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                let count = stream.read(&mut buffer).await.unwrap();
                if count == 0 {
                    return;
                }
                headers.extend_from_slice(&buffer[..count]);
            }
            let length = if chunked {
                "Transfer-Encoding: chunked".to_owned()
            } else {
                format!("Content-Length: {}", body.len() + usize::from(!finish))
            };
            let header = format!("HTTP/1.1 200 OK\r\n{length}\r\nConnection: close\r\n\r\n");
            if stream.write_all(header.as_bytes()).await.is_err() {
                return;
            }
            if chunked
                && stream
                    .write_all(format!("{:x}\r\n", body.len()).as_bytes())
                    .await
                    .is_err()
            {
                return;
            }
            if stream.write_all(&body).await.is_err() {
                return;
            }
            if chunked {
                if stream.write_all(b"\r\n").await.is_err() {
                    return;
                }
                if finish {
                    let _ = stream.write_all(b"0\r\n\r\n").await;
                }
            }
            let _ = sent.send(());
            if !finish {
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        });
        (format!("http://{address}"), task, received)
    }

    async fn accept_upload(listener: &tokio::net::TcpListener) -> tokio::net::TcpStream {
        use tokio::io::AsyncReadExt;
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = vec![0; 16 * 1024];
        let mut read = 0;
        loop {
            let n = socket.read(&mut request[read..]).await.unwrap();
            assert!(n > 0);
            read += n;
            if request[..read].ends_with(b"--\r\n") {
                return socket;
            }
        }
    }

    #[tokio::test]
    async fn cancel_before_http_execution_does_not_report_a_billable_attempt() {
        let server = MockServer::start_async().await;
        let upload = server.mock(|when, then| {
            when.method(POST).path("/audio/transcriptions");
            then.status(200).body("{}");
        });
        let (tx, rx) = tokio::sync::watch::channel(false);
        let dir = tempfile::tempdir().unwrap();
        let mut events = Vec::new();
        let result = transcribe_file_with_progress(
            &build_stt_client(Duration::from_secs(8)).unwrap(),
            &server.base_url(),
            "fixture-key",
            "model",
            None,
            &wav_fixture(dir.path()),
            RetryPolicy::default(),
            Duration::from_secs(1),
            rx,
            |event| {
                if matches!(event, SttProgress::Attempt(1)) {
                    tx.send_replace(true);
                }
                events.push(event);
            },
        )
        .await;
        assert_eq!(result.unwrap_err(), AppError::Cancelled);
        upload.assert_calls(0);
        assert!(matches!(events.as_slice(), [SttProgress::Attempt(1)]));
    }

    #[tokio::test]
    async fn stalled_first_upload_retries_on_a_new_connection() {
        use tokio::io::AsyncWriteExt;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let dir = tempfile::tempdir().unwrap();
        let client = build_stt_client(Duration::from_secs(8)).unwrap();
        let (_tx, rx) = tokio::sync::watch::channel(false);
        let mut events = Vec::new();
        let path = wav_fixture(dir.path());
        let request = transcribe_provider_file_with_progress(
            &client,
            TranscriptionProvider::OpenAi,
            &url,
            "fixture-key",
            OPENAI_MODEL,
            None,
            &path,
            RetryPolicy::default(),
            Duration::from_secs(30),
            rx,
            |event| events.push(event),
        );
        let serve = async {
            let _silent = accept_upload(&listener).await;
            // Advance only after the actual HTTP request reached the local server.
            tokio::time::pause();
            tokio::time::advance(Duration::from_secs(11)).await;
            tokio::time::resume();
            let mut next = accept_upload(&listener).await;
            next.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 13\r\n\r\n{\"text\":\"ok\"}")
                .await
                .unwrap();
        };
        let (result, ()) = tokio::time::timeout(Duration::from_secs(16), async {
            tokio::join!(request, serve)
        })
        .await
        .expect("retry never arrived after 11s without headers");
        assert_eq!(result.unwrap().text, "ok");
        assert!(matches!(events.as_slice(), [
            SttProgress::Attempt(1),
            SttProgress::Finished { outcome: "error", category: Some(category), .. },
            SttProgress::Waiting { attempt: 1, .. },
            SttProgress::Attempt(2),
            SttProgress::Finished { outcome: "success", .. },
        ] if category == "timeout"));
    }

    #[tokio::test]
    async fn interrupted_response_preserves_status_and_retry_policy() {
        use tokio::io::AsyncWriteExt;
        let dir = tempfile::tempdir().unwrap();
        let path = wav_fixture(dir.path());
        let client = build_stt_client(Duration::from_secs(2)).unwrap();
        for (status, class) in [
            (200, RetryClass::Retryable),
            (401, RetryClass::Terminal),
            (503, RetryClass::Retryable),
        ] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let task = tokio::spawn(async move {
                let mut socket = accept_upload(&listener).await;
                let header = format!(
                    "HTTP/1.1 {status} Test\r\nRetry-After: 30\r\nContent-Length: 100\r\n\r\n{{"
                );
                socket.write_all(header.as_bytes()).await.unwrap();
                socket.shutdown().await.unwrap();
            });
            let failure = one_attempt(
                &client,
                TranscriptionProvider::OpenRouter,
                &url,
                "fixture-key",
                "model",
                None,
                &path,
                Duration::from_secs(2),
                Duration::from_secs(3),
                &mut false,
            )
            .await
            .unwrap_err();
            tokio::time::timeout(Duration::from_secs(3), task)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(failure.class, class, "{failure:?}");
            assert_eq!(failure.http_status, Some(status));
            if status == 503 {
                assert_eq!(failure.retry_after, Some(Duration::from_secs(30)));
            }
        }
    }

    #[tokio::test]
    async fn response_body_limits_cover_known_unknown_exact_and_truncated_lengths() {
        for chunked in [false, true] {
            let (url, task, _) = body_response_server(b"abcd".to_vec(), chunked, true).await;
            let response = reqwest::get(url).await.unwrap();
            assert_eq!(bounded_response_body(response, 4).await.unwrap(), b"abcd");
            task.await.unwrap();
            let (url, task, _) = body_response_server(vec![b'x'; 32], chunked, false).await;
            let response = reqwest::get(url).await.unwrap();
            let result =
                tokio::time::timeout(Duration::from_secs(1), bounded_response_body(response, 16))
                    .await;
            assert!(matches!(result, Ok(Err(ResponseBodyError::TooLarge))));
            task.abort();
            let _ = task.await;
        }
        let (url, task, _) = body_response_server(vec![b'x'; 3], false, false).await;
        let response = reqwest::get(url).await.unwrap();
        task.abort();
        let _ = task.await;
        assert!(matches!(
            bounded_response_body(response, 32).await,
            Err(ResponseBodyError::Transport(_))
        ));
    }

    #[tokio::test]
    async fn prewarm_stops_at_cap_without_waiting_for_chunked_eof() {
        let (url, task, _) =
            body_response_server(vec![0; PREWARM_BODY_LIMIT + 1], true, false).await;
        let response = reqwest::get(url).await.unwrap();
        tokio::time::timeout(Duration::from_secs(1), finish_prewarm_body(response))
            .await
            .unwrap();
        task.abort();
        let _ = task.await;
    }

    #[tokio::test]
    async fn stt_bounds_preserve_http_error_classification_and_reject_oversized_success() {
        let dir = tempfile::tempdir().unwrap();
        let path = wav_fixture(dir.path());
        for (status, length) in [(503, ERROR_BODY_LIMIT + 1), (200, STT_BODY_LIMIT + 1)] {
            let server = MockServer::start();
            server.mock(|when, then| {
                when.method(POST).path("/audio/transcriptions");
                then.status(status).body(vec![b'x'; length]);
            });
            let result = one_attempt(
                &reqwest::Client::new(),
                TranscriptionProvider::OpenRouter,
                &server.base_url(),
                "fixture-key",
                "model",
                None,
                &path,
                Duration::from_secs(1),
                Duration::from_secs(2),
                &mut false,
            )
            .await
            .unwrap_err();
            assert_eq!(result.http_status, Some(status));
            assert_eq!(result.cost_usd, None);
            if status == 503 {
                assert_eq!(result.class, RetryClass::Retryable);
            } else {
                assert_eq!(result.error, AppError::ResponseMalformed);
                assert_eq!(result.class, RetryClass::Terminal);
            }
        }
    }

    #[tokio::test]
    async fn cancelling_transcription_aborts_an_unfinished_chunked_body() {
        let (url, task, body_sent) =
            body_response_server(b"{\"text\":\"pending\"}".to_vec(), true, false).await;
        let dir = tempfile::tempdir().unwrap();
        let path = wav_fixture(dir.path());
        let (cancel, receiver) = tokio::sync::watch::channel(false);
        let client = reqwest::Client::new();
        let request = transcribe_file(
            &client,
            &url,
            "fixture-key",
            "model",
            None,
            &path,
            RetryPolicy::default(),
            Duration::from_millis(100),
            receiver,
        );
        let trigger = async {
            body_sent.await.unwrap();
            cancel.send_replace(true);
        };
        let (result, _) = tokio::time::timeout(Duration::from_secs(1), async {
            tokio::join!(request, trigger)
        })
        .await
        .unwrap();
        assert_eq!(result.unwrap_err(), AppError::Cancelled);
        task.abort();
        let _ = task.await;
    }

    #[tokio::test]
    async fn catalog_parsing_bounds_response_and_rejects_malformed_json() {
        for (body, valid) in [
            (
                br#"{"data":[{"id":"model","name":"Model"}]}"#.to_vec(),
                true,
            ),
            (b"{".to_vec(), false),
            (vec![b'x'; MODEL_CATALOG_BODY_LIMIT + 1], false),
        ] {
            let (url, task, _) = body_response_server(body, true, true).await;
            let response = reqwest::get(url).await.unwrap();
            let result = parse_model_catalog(response).await;
            if valid {
                assert_eq!(
                    result.unwrap(),
                    [SttModel {
                        id: "model".into(),
                        name: "Model".into()
                    }]
                );
            } else {
                assert_eq!(result.unwrap_err(), AppError::ResponseMalformed);
            }
            task.abort();
            let _ = task.await;
        }
    }
}
