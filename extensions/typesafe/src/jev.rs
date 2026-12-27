use std::{collections::BTreeMap, time::Duration};

use base64::{Engine, engine::general_purpose::STANDARD};
use ducktory_extension_sdk::{Failure, HttpResult};
use reqwest::{Client, Response, StatusCode};
use serde::{Deserialize, Serialize, Serializer};
use serde_json::Value;

pub(crate) const API: &str = "https://api.typesafe.ai/v1";
const MODEL: &str = "jev-latest";
const IMAGES_HEADER: &str = "TypeSafe-Danger-Zone-Images";
const TIMEOUT: Duration = Duration::from_secs(60);

pub(crate) struct Jev {
    client: Client,
    api: String,
}

#[derive(Serialize)]
pub(crate) struct Request {
    pub state: Value,
    pub questions: BTreeMap<String, Question>,
    #[serde(rename = "assets", skip_serializing_if = "BTreeMap::is_empty")]
    pub images: BTreeMap<String, Image>,
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub(crate) enum Question {
    Noul {
        #[serde(skip_serializing_if = "Option::is_none")]
        instructions: Option<Value>,
        #[serde(skip_serializing_if = "Option::is_none")]
        criteria: Option<NoulCriteria>,
    },
    Choice {
        #[serde(skip_serializing_if = "Option::is_none")]
        instructions: Option<Value>,
        criteria: BTreeMap<String, Value>,
    },
    Score {
        #[serde(skip_serializing_if = "Option::is_none")]
        instructions: Option<Value>,
        criteria: Vec<Value>,
    },
    Box {
        #[serde(skip_serializing_if = "Option::is_none")]
        instructions: Option<Value>,
    },
}

#[derive(Serialize)]
pub(crate) struct NoulCriteria {
    #[serde(rename = "true", skip_serializing_if = "Option::is_none")]
    pub yes: Option<Value>,
    #[serde(rename = "false", skip_serializing_if = "Option::is_none")]
    pub no: Option<Value>,
}

pub(crate) struct Image {
    pub format: ImageFormat,
    pub data: Vec<u8>,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ImageFormat {
    Png,
    Jpg,
}

impl Serialize for Image {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Asset {
            format: ImageFormat,
            data_base64: String,
        }
        Asset {
            format: self.format,
            data_base64: STANDARD.encode(&self.data),
        }
        .serialize(serializer)
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct Answers {
    pub model: String,
    pub answers: BTreeMap<String, Answer>,
    pub usage: Usage,
}

#[derive(Debug, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "lowercase")]
pub(crate) enum Answer {
    Noul {
        noul: f64,
    },
    Choice {
        choice: String,
        confidence: f64,
        probabilities: BTreeMap<String, f64>,
    },
    Score {
        score: f64,
        confidence: f64,
        legend: BTreeMap<String, Value>,
        probabilities: BTreeMap<String, f64>,
    },
    Box {
        r#box: Edges,
        confidence: Option<f64>,
    },
}

#[derive(Debug, Deserialize, PartialEq)]
pub(crate) struct Edges {
    pub top: f64,
    pub bottom: f64,
    pub left: f64,
    pub right: f64,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
}

impl Jev {
    pub fn new(api: &str) -> anyhow::Result<Self> {
        let client = Client::builder()
            .user_agent(concat!("ducktory-typesafe/", env!("CARGO_PKG_VERSION")))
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

    pub async fn accepts(&self, key: &str) -> HttpResult<bool> {
        let request = self
            .client
            .get(format!("{}/models", self.api))
            .bearer_auth(key)
            .build();
        let Ok(request) = request else {
            return Ok(false);
        };
        let response = self.client.execute(request).await.map_err(|_| upstream())?;
        match response.status() {
            status if status.is_success() => Ok(true),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Ok(false),
            status => {
                tracing::warn!("TypeSafe answered the key check with {status}");
                Err(upstream())
            }
        }
    }

    pub async fn ask(&self, key: &str, request: &Request) -> HttpResult<Answers> {
        #[derive(Serialize)]
        struct Body<'a> {
            model: &'a str,
            #[serde(flatten)]
            request: &'a Request,
        }
        let mut post = self
            .client
            .post(format!("{}/systemone", self.api))
            .bearer_auth(key)
            .timeout(TIMEOUT)
            .json(&Body {
                model: MODEL,
                request,
            });
        let boxes = |question: &Question| matches!(question, Question::Box { .. });
        if !request.images.is_empty() || request.questions.values().any(boxes) {
            post = post.header(IMAGES_HEADER, "true");
        }
        let response = post.send().await.map_err(|_| upstream())?;
        if response.status().is_success() {
            return response.json().await.map_err(|_| upstream());
        }
        Err(refused(response, key).await)
    }
}

async fn refused(response: Response, key: &str) -> Failure {
    let status = response.status();
    tracing::warn!("TypeSafe did not answer: {status}");
    let detail = response
        .json::<Value>()
        .await
        .ok()
        .and_then(|answer| answer.get("detail").cloned())
        .unwrap_or_default();
    let reason = reason(&detail)
        .filter(|reason| {
            status != StatusCode::UNAUTHORIZED
                && status != StatusCode::FORBIDDEN
                && !reason.contains(key)
        })
        .unwrap_or_else(|| status.to_string());
    Failure::conflict(format!("TypeSafe did not answer: {reason}"))
}

fn reason(detail: &Value) -> Option<String> {
    let problem = |problem: &Value| {
        let location = problem["loc"]
            .as_array()?
            .iter()
            .map(|part| {
                part.as_str()
                    .map_or_else(|| part.to_string(), str::to_owned)
            })
            .collect::<Vec<_>>()
            .join(".");
        Some(format!("{location}: {}", problem["msg"].as_str()?))
    };
    match detail {
        Value::String(text) => Some(text.clone()),
        Value::Array(problems) => {
            let problems: Vec<_> = problems.iter().filter_map(problem).collect();
            (!problems.is_empty()).then(|| problems.join("; "))
        }
        _ => detail["message"].as_str().map(str::to_owned),
    }
}

fn upstream() -> Failure {
    Failure::upstream("TypeSafe")
}

#[cfg(test)]
mod tests;
