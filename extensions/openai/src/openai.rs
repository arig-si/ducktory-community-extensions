use std::time::Duration;

use ducktory_extension_sdk::{Failure, HttpResult};
use reqwest::{Client, Response, StatusCode};
use serde::Deserialize;
use serde_json::Value;

pub(crate) const API: &str = "https://api.openai.com/v1";
/// OpenAI documents up to two minutes for a complex prompt. Matara waits 10 minutes in all.
const IMAGE_TIMEOUT: Duration = Duration::from_secs(9 * 60);
const SEARCH_TIMEOUT: Duration = Duration::from_secs(2 * 60);

pub(crate) struct OpenAi {
    client: Client,
    api: String,
}

#[derive(Default, Deserialize)]
struct ErrorAnswer {
    error: ErrorDetails,
}

#[derive(Default, Deserialize)]
struct ErrorDetails {
    code: Option<String>,
    message: Option<String>,
}

impl OpenAi {
    pub fn new(api: &str) -> anyhow::Result<Self> {
        let client = Client::builder()
            .user_agent(concat!("ducktory-openai/", env!("CARGO_PKG_VERSION")))
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(15))
            .build()?;
        Ok(Self {
            client,
            api: api.to_owned(),
        })
    }

    /// Whether OpenAI knows the key. One that may not list models is refused with 403 and is known.
    pub async fn accepts(&self, key: &str) -> HttpResult<bool> {
        let request = self
            .client
            .get(format!("{}/models", self.api))
            .bearer_auth(key)
            .build();
        // Characters that no key has.
        let Ok(request) = request else {
            return Ok(false);
        };
        let response = self.client.execute(request).await.map_err(|_| upstream())?;
        match response.status() {
            status if status.is_success() || status == StatusCode::FORBIDDEN => Ok(true),
            StatusCode::UNAUTHORIZED => Ok(false),
            status => {
                tracing::warn!("OpenAI answered the key check with {status}");
                Err(upstream())
            }
        }
    }

    /// Sends `request` to OpenAI's Responses API and returns its answer unchanged.
    pub async fn respond(&self, key: &str, request: &Value) -> HttpResult<Value> {
        let response = self
            .client
            .post(format!("{}/responses", self.api))
            .bearer_auth(key)
            .timeout(SEARCH_TIMEOUT)
            .json(request)
            .send()
            .await
            .map_err(|_| upstream())?;
        if response.status().is_success() {
            return response.json().await.map_err(|_| upstream());
        }
        Err(refused(response, "OpenAI did not search").await)
    }

    /// Sends `request` to OpenAI's image generation and returns its answer unchanged.
    pub async fn generate_image(&self, key: &str, request: &Value) -> HttpResult<Value> {
        let response = self
            .client
            .post(format!("{}/images/generations", self.api))
            .bearer_auth(key)
            .timeout(IMAGE_TIMEOUT)
            .json(request)
            .send()
            .await
            .map_err(|_| upstream())?;
        let status = response.status();
        if status.is_success() {
            return response.json().await.map_err(|_| upstream());
        }
        Err(refused(response, "OpenAI generated no image").await)
    }
}

/// OpenAI's refusal, in its own words unless they would repeat a part of the key.
async fn refused(response: Response, what: &str) -> Failure {
    let status = response.status();
    let ErrorDetails { code, message } = error(response).await;
    let code = code.unwrap_or(status.to_string());
    tracing::warn!("{what}: {code}");
    // OpenAI's message about a wrong key repeats a part of that key.
    let reason = message
        .filter(|_| status != StatusCode::UNAUTHORIZED)
        .unwrap_or(code);
    Failure::conflict(format!("{what}: {reason}"))
}

async fn error(response: Response) -> ErrorDetails {
    response
        .json::<ErrorAnswer>()
        .await
        .unwrap_or_default()
        .error
}

fn upstream() -> Failure {
    Failure::upstream("OpenAI")
}
