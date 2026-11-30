//! A small Claude Messages API client (raw HTTP: Rust has no official
//! Anthropic SDK). Used for structured-output calls: the response is
//! constrained to a JSON schema with `output_config.format`.

use std::time::Duration;

use serde::de::DeserializeOwned;
use serde_json::{json, Value};

pub const API_VERSION: &str = "2026-10-21";
/// Server-side refusal fallback: a declined request is re-run on Anthropic's
/// recommended fallback model inside the same call.
pub const FALLBACK_BETA: &str = "server-side-fallback-2026-07-01";

#[derive(Clone)]
pub struct Claude {
    http: reqwest::Client,
    base_url: String,
    api_key: String,
    pub model: String,
    /// `Some("fast")` runs the model in fast mode (higher output speed at a
    /// premium price). Off unless INK_READER_SPEED=fast.
    pub speed: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum ClaudeError {
    #[error("request failed: {0}")]
    Http(#[from] reqwest::Error),
    #[error("API returned {status}: {body}")]
    Status { status: u16, body: String },
    #[error("the model declined ({0})")]
    Refusal(String),
    #[error("response was cut off at max_tokens")]
    Truncated,
    #[error("no JSON in response: {0}")]
    BadOutput(String),
}

impl Claude {
    pub fn new(api_key: String, base_url: Option<String>, model: String, timeout: Duration) -> Claude {
        Claude {
            http: reqwest::Client::builder().timeout(timeout).build().expect("http client"),
            base_url: base_url.unwrap_or_else(|| "https://api.anthropic.com".into()).trim_end_matches('/').to_string(),
            api_key,
            model,
            speed: None,
        }
    }

    /// One structured-output request. `content` is the user turn's content
    /// blocks; the reply must match `schema` and is parsed into `T`.
    pub async fn json<T: DeserializeOwned>(&self, system: &str, content: Vec<Value>, schema: Value, effort: &str) -> Result<T, ClaudeError> {
        let mut body = json!({
            "model": self.model,
            "max_tokens": 16000,
            "system": system,
            "output_config": {
                "effort": effort,
                "format": { "type": "json_schema", "schema": schema }
            },
            "fallbacks": "default",
            "messages": [{ "role": "user", "content": content }]
        });
        if let Some(sp) = &self.speed {
            body["speed"] = json!(sp);
        }
        let res = self
            .http
            .post(format!("{}/v1/messages", self.base_url))
            .header("x-api-key", &self.api_key)
            .header("anthropic-version", API_VERSION)
            .header("anthropic-beta", FALLBACK_BETA)
            .json(&body)
            .send()
            .await?;
        let status = res.status();
        if !status.is_success() {
            let body = res.text().await.unwrap_or_default();
            return Err(ClaudeError::Status { status: status.as_u16(), body: body.chars().take(500).collect() });
        }
        let v: Value = res.json().await?;
        match v["stop_reason"].as_str() {
            Some("refusal") => {
                let cat = v["stop_details"]["category"].as_str().unwrap_or("unspecified").to_string();
                return Err(ClaudeError::Refusal(cat));
            }
            Some("max_tokens") => return Err(ClaudeError::Truncated),
            _ => {}
        }
        let text: String = v["content"]
            .as_array()
            .map(|blocks| blocks.iter().filter(|b| b["type"] == "text").filter_map(|b| b["text"].as_str()).collect())
            .unwrap_or_default();
        serde_json::from_str(&text).map_err(|e| ClaudeError::BadOutput(format!("{e}: {}", text.chars().take(200).collect::<String>())))
    }
}

pub fn image_block(png: &[u8]) -> Value {
    use base64::Engine;
    json!({
        "type": "image",
        "source": {
            "type": "base64",
            "media_type": "image/png",
            "data": base64::engine::general_purpose::STANDARD.encode(png)
        }
    })
}

pub fn text_block(t: impl Into<String>) -> Value {
    json!({ "type": "text", "text": t.into() })
}
