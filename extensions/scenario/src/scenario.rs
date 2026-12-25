use std::time::Duration;

use ducktory_extension_sdk::{Failure, HttpResult, RpcError};
use reqwest::{Client, Method, RequestBuilder, Response, StatusCode, Url};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub(crate) const API: &str = "https://api.cloud.scenario.com/v1";
pub(crate) const POLL_EVERY: Duration = Duration::from_secs(3);
/// Leaves time to put the files in the Workbench before Matara stops waiting, at 10 minutes.
const JOB_TIMEOUT: Duration = Duration::from_secs(8 * 60);

#[derive(Deserialize, Serialize)]
pub(crate) struct ApiKey {
    pub key: String,
    pub secret: String,
}

pub(crate) struct Scenario {
    client: Client,
    api: Url,
    poll_every: Duration,
}

impl Scenario {
    pub fn new(api: &str, poll_every: Duration) -> anyhow::Result<Self> {
        let client = Client::builder()
            .user_agent(concat!("ducktory-scenario/", env!("CARGO_PKG_VERSION")))
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(25))
            .build()?;
        Ok(Self {
            client,
            api: api.parse()?,
            poll_every,
        })
    }

    /// Why Scenario refuses the key, or `None` when it accepts it.
    pub async fn refusal(&self, key: &ApiKey) -> HttpResult<Option<String>> {
        let request = self
            .request(Method::GET, &["models"], key)
            .query(&[("privacy", "private"), ("pageSize", "1")]);
        let response = request.send().await.map_err(|_| upstream())?;
        match response.status() {
            status if status.is_success() => Ok(None),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
                Ok(Some(reason(response, key).await))
            }
            status => {
                tracing::warn!("Scenario answered the key check with {status}");
                Err(upstream())
            }
        }
    }

    /// The name of the key's project. `None` for a key of several projects.
    pub async fn project(&self, key: &ApiKey) -> Option<String> {
        let answer = self.get(key, &["projects"], &[]).await.ok()?;
        match answer["projects"].as_array()?.as_slice() {
            [project] => Some(project["name"].as_str()?.into()),
            _ => None,
        }
    }

    pub async fn get(
        &self,
        key: &ApiKey,
        path: &[&str],
        query: &[(&str, &str)],
    ) -> Result<Value, RpcError> {
        answer(self.request(Method::GET, path, key).query(query), key).await
    }

    /// A page of what Scenario's search finds among `models` or `workflows`.
    pub async fn search(
        &self,
        key: &ApiKey,
        among: &str,
        search: &Value,
    ) -> Result<Value, RpcError> {
        let request = self.request(Method::POST, &["search", among], key);
        answer(request.json(search), key).await
    }

    /// Every entry of a list that Scenario gives in pages.
    pub async fn all(
        &self,
        key: &ApiKey,
        list: &str,
        query: &[(&str, &str)],
    ) -> Result<Vec<Value>, RpcError> {
        let mut entries = Vec::new();
        let mut page = self.get(key, &[list], query).await?;
        loop {
            if let Value::Array(more) = page[list].take() {
                entries.extend(more);
            }
            let Some(next) = page["nextPaginationToken"].as_str() else {
                return Ok(entries);
            };
            let mut query = query.to_vec();
            query.push(("paginationToken", next));
            page = self.get(key, &[list], &query).await?;
        }
    }

    /// Starts a job and waits until it has succeeded.
    pub async fn run(
        &self,
        key: &ApiKey,
        method: Method,
        path: &[&str],
        input: &Value,
    ) -> Result<Value, RpcError> {
        let started = answer(self.request(method, path, key).json(input), key).await?;
        let id = started["job"]["jobId"]
            .as_str()
            .ok_or_else(|| RpcError::internal("Scenario did not say which job it started."))?;
        tokio::time::timeout(JOB_TIMEOUT, self.finished(key, id))
            .await
            .unwrap_or_else(|_| {
                Err(RpcError::internal(format!(
                    "Scenario was still working after {} minutes. Its job id is {id}.",
                    JOB_TIMEOUT.as_secs() / 60
                )))
            })
    }

    async fn finished(&self, key: &ApiKey, id: &str) -> Result<Value, RpcError> {
        loop {
            tokio::time::sleep(self.poll_every).await;
            // The job goes on at Scenario, so a poll that fails on the way is asked again.
            let polled = match self.request(Method::GET, &["jobs", id], key).send().await {
                Ok(polled)
                    if !polled.status().is_server_error()
                        && polled.status() != StatusCode::TOO_MANY_REQUESTS =>
                {
                    polled
                }
                _ => continue,
            };
            let job = read(polled, key).await?["job"].take();
            match job["status"].as_str() {
                Some("success") => return Ok(job),
                Some(status @ ("failure" | "canceled")) => {
                    let reason = job["metadata"]["error"]
                        .as_str()
                        .unwrap_or("no reason given");
                    return Err(refused(format!(
                        "Scenario's job {id} ended with {status}: {reason}"
                    )));
                }
                _ => {}
            }
        }
    }

    fn request(&self, method: Method, path: &[&str], key: &ApiKey) -> RequestBuilder {
        let mut url = self.api.clone();
        url.path_segments_mut()
            .expect("the API has a path")
            .extend(path);
        self.client
            .request(method, url)
            .basic_auth(&key.key, Some(&key.secret))
    }
}

async fn answer(request: RequestBuilder, key: &ApiKey) -> Result<Value, RpcError> {
    let response = request.send().await.map_err(|error| {
        RpcError::internal(if error.is_timeout() {
            "Scenario did not answer in time."
        } else {
            "Scenario could not be reached."
        })
    })?;
    read(response, key).await
}

async fn read(response: Response, key: &ApiKey) -> Result<Value, RpcError> {
    let status = response.status();
    if !status.is_success() {
        let reason = reason(response, key).await;
        return Err(refused(format!("Scenario refused ({status}): {reason}")));
    }
    response
        .json()
        .await
        .map_err(|_| RpcError::internal("Scenario's answer could not be read."))
}

/// Scenario's own words, unless they repeat the key.
async fn reason(response: Response, key: &ApiKey) -> String {
    let body: Value = response.json().await.unwrap_or_default();
    body["reason"]
        .as_str()
        .or(body["message"].as_str())
        .filter(|reason| !reason.contains(&key.key) && !reason.contains(&key.secret))
        .unwrap_or("no reason given")
        .into()
}

fn refused(reason: String) -> RpcError {
    tracing::warn!("{reason}");
    RpcError::internal(reason)
}

fn upstream() -> Failure {
    Failure::upstream("Scenario")
}
