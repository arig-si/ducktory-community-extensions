use std::time::Duration;

use ducktory_extension_sdk::{Failure, HttpResult};
use reqwest::{Client, Response, StatusCode};
use serde::Deserialize;
use serde_json::Value;

pub(crate) const API: &str = "https://api.openai.com/v1";
/// OpenAI documents up to two minutes for an image.
const IMAGE_TIMEOUT: Duration = Duration::from_secs(5 * 60);

pub(crate) struct OpenAi {
    client: Client,
    api: String,
    key: String,
}

pub(crate) enum KeyCheck {
    Accepted,
    /// With OpenAI's error code.
    Refused(String),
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
    pub fn new(api: &str, key: String) -> anyhow::Result<Self> {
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
            key,
        })
    }

    pub async fn check_key(&self) -> HttpResult<KeyCheck> {
        let response = self
            .client
            .get(format!("{}/models", self.api))
            .bearer_auth(&self.key)
            .send()
            .await
            .map_err(|_| upstream())?;
        match response.status() {
            status if status.is_success() => Ok(KeyCheck::Accepted),
            status @ (StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) => {
                let code = error(response).await.code;
                Ok(KeyCheck::Refused(code.unwrap_or(status.to_string())))
            }
            status => {
                tracing::warn!("OpenAI answered the key check with {status}");
                Err(upstream())
            }
        }
    }

    /// Sends `request` to OpenAI's image generation and returns its answer unchanged.
    #[allow(dead_code, reason = "agents have no tool for it yet")]
    pub async fn generate_image(&self, request: &Value) -> HttpResult<Value> {
        let response = self
            .client
            .post(format!("{}/images/generations", self.api))
            .bearer_auth(&self.key)
            .timeout(IMAGE_TIMEOUT)
            .json(request)
            .send()
            .await
            .map_err(|_| upstream())?;
        let status = response.status();
        if status.is_success() {
            return response.json().await.map_err(|_| upstream());
        }
        let ErrorDetails { code, message } = error(response).await;
        let code = code.unwrap_or(status.to_string());
        tracing::warn!("OpenAI generated no image: {code}");
        // OpenAI's message about a wrong key repeats a part of that key.
        let reason = message
            .filter(|_| status != StatusCode::UNAUTHORIZED)
            .unwrap_or(code);
        Err(Failure::conflict(format!(
            "OpenAI generated no image: {reason}"
        )))
    }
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
