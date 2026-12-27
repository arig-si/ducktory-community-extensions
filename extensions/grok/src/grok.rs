use std::time::Duration;

use ducktory_extension_sdk::{Failure, HttpResult, RpcError};
use openidconnect::{
    AdditionalProviderMetadata, ClientId, DeviceAuthorizationUrl, DeviceCodeErrorResponseType,
    EndpointMaybeSet, EndpointNotSet, EndpointSet, ErrorResponseType, IssuerUrl, Nonce,
    OAuth2TokenResponse, ProviderMetadata, RefreshToken, RequestTokenError, RevocationUrl, Scope,
    StandardErrorResponse, TokenResponse,
    core::{
        CoreAuthDisplay, CoreClaimName, CoreClaimType, CoreClient, CoreClientAuthMethod,
        CoreDeviceAuthorizationResponse, CoreErrorResponseType, CoreGrantType, CoreJsonWebKey,
        CoreJweContentEncryptionAlgorithm, CoreJweKeyManagementAlgorithm, CoreResponseMode,
        CoreResponseType, CoreSubjectIdentifierType, CoreTokenResponse,
    },
};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use time::OffsetDateTime;

use crate::session::{Account, Session};

pub(crate) const ISSUER: &str = "https://auth.x.ai";
pub(crate) const API: &str = "https://api.x.ai/v1";
/// The Grok command line's public client.
const CLIENT_ID: &str = "b1a00492-073a-47ea-816f-4c329264a828";
const SCOPES: [&str; 5] = [
    "profile",
    "email",
    "offline_access",
    "grok-cli:access",
    "api:access",
];
const USER_AGENT: &str = concat!("ducktory-grok/", env!("CARGO_PKG_VERSION"));
const DEFAULT_LIFETIME: Duration = Duration::from_secs(60 * 60);
const IMAGE_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const SEARCH_TIMEOUT: Duration = Duration::from_secs(2 * 60);
const ASK_AGAIN_AFTER: Duration = Duration::from_secs(1);
pub(crate) const POLL_EVERY: Duration = Duration::from_secs(5);
/// Leaves time to put the video in the Workbench before Matara stops waiting, at 10 minutes.
const VIDEO_TIMEOUT: Duration = Duration::from_secs(8 * 60);

#[derive(Clone, Debug, Deserialize, Serialize)]
struct Endpoints {
    device_authorization_endpoint: DeviceAuthorizationUrl,
    revocation_endpoint: RevocationUrl,
}

impl AdditionalProviderMetadata for Endpoints {}

type Metadata = ProviderMetadata<
    Endpoints,
    CoreAuthDisplay,
    CoreClientAuthMethod,
    CoreClaimName,
    CoreClaimType,
    CoreGrantType,
    CoreJweContentEncryptionAlgorithm,
    CoreJweKeyManagementAlgorithm,
    CoreJsonWebKey,
    CoreResponseMode,
    CoreResponseType,
    CoreSubjectIdentifierType,
>;

type Client = CoreClient<
    EndpointSet,
    EndpointSet,
    EndpointNotSet,
    EndpointNotSet,
    EndpointMaybeSet,
    EndpointMaybeSet,
>;

pub(crate) struct Grok {
    http: reqwest::Client,
    issuer: IssuerUrl,
    api: String,
    poll_every: Duration,
    /// Without a limit on the whole answer, which streams for as long as the model works.
    streaming: reqwest::Client,
}

#[derive(Deserialize)]
struct Catalog {
    data: Vec<Value>,
}

/// A model that answers with text. xAI's list names media models too, which have no such prices.
#[derive(Deserialize)]
pub(crate) struct ChatModel {
    pub id: String,
    aliases: Vec<String>,
    created: i64,
    pub context_length: u64,
    pub prompt_text_token_price: f64,
    pub cached_prompt_text_token_price: f64,
    pub completion_text_token_price: f64,
}

impl ChatModel {
    pub fn is(&self, name: &str) -> bool {
        self.id == name || self.aliases.iter().any(|alias| alias == name)
    }
}

impl Grok {
    pub fn new(issuer: &str, api: &str, poll_every: Duration) -> anyhow::Result<Self> {
        let http = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(15))
            .build()?;
        Ok(Self {
            http,
            issuer: IssuerUrl::new(issuer.into())?,
            api: api.into(),
            poll_every,
            streaming: reqwest::Client::builder()
                .user_agent(USER_AGENT)
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(5))
                .build()?,
        })
    }

    pub async fn begin(&self) -> HttpResult<CoreDeviceAuthorizationResponse> {
        self.client()
            .await?
            .exchange_device_code()
            .add_scopes(SCOPES.map(|scope| Scope::new(scope.into())))
            .request_async(&self.http)
            .await
            .map_err(|error| {
                tracing::warn!("xAI gave no device code: {}", reason(&error));
                upstream()
            })
    }

    /// Waits until the owner has answered at xAI, or the code expires.
    pub async fn finish(
        &self,
        device: &CoreDeviceAuthorizationResponse,
    ) -> HttpResult<(Option<Account>, Session)> {
        let client = self.client().await?;
        let tokens = client
            .exchange_device_access_token(device)
            .map_err(|_| upstream())?
            .request_async(&self.http, tokio::time::sleep, None)
            .await
            .map_err(|error| {
                tracing::warn!("The Grok sign-in failed: {}", reason(&error));
                match &error {
                    RequestTokenError::ServerResponse(answer) => match answer.error() {
                        DeviceCodeErrorResponseType::AccessDenied => {
                            Failure::conflict("The sign-in was not approved at xAI.")
                        }
                        DeviceCodeErrorResponseType::ExpiredToken => {
                            Failure::conflict("The code has expired.")
                        }
                        _ => upstream(),
                    },
                    _ => upstream(),
                }
            })?;
        let account = tokens.id_token().and_then(|token| {
            token
                .claims(&client.id_token_verifier(), |_: Option<&Nonce>| Ok(()))
                .map_err(|error| tracing::warn!("Could not read xAI's ID token: {error}"))
                .ok()
                .map(|claims| Account {
                    subject: claims.subject().to_string(),
                    email: claims.email().map(|email| email.to_string()),
                })
        });
        Ok((account, session(&tokens, None)?))
    }

    /// `None` when the session has ended and the owner has to sign in again.
    pub async fn renew(&self, old: &Session) -> HttpResult<Option<Session>> {
        let renewed = self
            .client()
            .await?
            .exchange_refresh_token(&RefreshToken::new(old.refresh_token.clone()))
            .map_err(|_| upstream())?
            .request_async(&self.http)
            .await;
        match renewed {
            Ok(tokens) => session(&tokens, Some(old)).map(Some),
            Err(error) => {
                tracing::warn!("The Grok session was not renewed: {}", reason(&error));
                match error {
                    RequestTokenError::ServerResponse(answer)
                        if *answer.error() == CoreErrorResponseType::InvalidGrant =>
                    {
                        Ok(None)
                    }
                    _ => Err(upstream()),
                }
            }
        }
    }

    pub async fn revoke(&self, session: &Session) -> HttpResult<()> {
        let endpoints = self.metadata().await?.additional_metadata().clone();
        self.http
            .post(endpoints.revocation_endpoint.url().clone())
            .form(&[
                ("token", session.refresh_token.as_str()),
                ("token_type_hint", "refresh_token"),
                ("client_id", CLIENT_ID),
            ])
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|_| upstream())?;
        Ok(())
    }

    /// The chat models of the subscription, the newest first.
    pub async fn chat_models(&self, session: &Session) -> Result<Vec<ChatModel>, RpcError> {
        let ask = || send(self.http.get(format!("{}/models", self.api)), session);
        let mut answer = ask().await?;
        // xAI answers 503 now and then, and a refusal here stops a Work Item until someone acts.
        for _ in 0..2 {
            if !answer.status().is_server_error() {
                break;
            }
            tokio::time::sleep(ASK_AGAIN_AFTER).await;
            answer = ask().await?;
        }
        let catalog: Catalog = serde_json::from_value(read(answer).await?)
            .map_err(|_| RpcError::internal("xAI's list of models could not be read."))?;
        let mut models: Vec<ChatModel> = catalog
            .data
            .into_iter()
            .filter_map(|model| serde_json::from_value(model).ok())
            .collect();
        models.sort_by_key(|model| std::cmp::Reverse(model.created));
        Ok(models)
    }

    pub async fn respond(
        &self,
        session: &Session,
        request: &Value,
    ) -> HttpResult<reqwest::Response> {
        self.streaming
            .post(format!("{}/responses", self.api))
            .bearer_auth(&session.access_token)
            .json(request)
            .send()
            .await
            .map_err(|_| upstream())
    }

    /// xAI's answer to `query`, written after it has searched with `tool` itself.
    pub async fn web_search(
        &self,
        session: &Session,
        model: &str,
        tool: &str,
        query: &str,
    ) -> Result<Value, RpcError> {
        let request = self.http.post(format!("{}/responses", self.api));
        let body = json!({
            "model": model,
            "input": [{"role": "user", "content": query}],
            "tools": [{"type": tool}],
            "store": false,
        });
        answer(request.timeout(SEARCH_TIMEOUT).json(&body), session).await
    }

    pub async fn images(
        &self,
        session: &Session,
        endpoint: &str,
        body: &Value,
    ) -> Result<Value, RpcError> {
        let request = self.http.post(format!("{}/{endpoint}", self.api));
        answer(request.timeout(IMAGE_TIMEOUT).json(body), session).await
    }

    /// Starts the video and waits until xAI has made it.
    pub async fn video(
        &self,
        session: &Session,
        endpoint: &str,
        body: &Value,
    ) -> Result<Value, RpcError> {
        let request = self.http.post(format!("{}/{endpoint}", self.api));
        let started = answer(request.json(body), session).await?;
        let id = started["request_id"]
            .as_str()
            .ok_or_else(|| RpcError::internal("xAI did not say which video it started."))?;
        tokio::time::timeout(VIDEO_TIMEOUT, self.finished(session, id))
            .await
            .unwrap_or_else(|_| {
                Err(RpcError::internal(format!(
                    "xAI was still making the video after {} minutes. Its request id is {id}.",
                    VIDEO_TIMEOUT.as_secs() / 60
                )))
            })
    }

    async fn finished(&self, session: &Session, id: &str) -> Result<Value, RpcError> {
        loop {
            tokio::time::sleep(self.poll_every).await;
            let request = self
                .http
                .get(format!("{}/videos/{id}", self.api))
                .bearer_auth(&session.access_token);
            // The video goes on at xAI, so a poll that fails on the way is asked again.
            let polled = match request.send().await {
                Ok(polled)
                    if !polled.status().is_server_error()
                        && polled.status() != StatusCode::TOO_MANY_REQUESTS =>
                {
                    polled
                }
                _ => continue,
            };
            let video = read(polled).await?;
            match video["status"].as_str() {
                Some("pending") => {}
                Some("failed") => {
                    let reason = video["error"]["message"]
                        .as_str()
                        .unwrap_or("no reason given");
                    return Err(refused(format!("xAI could not make the video: {reason}")));
                }
                _ => return Ok(video),
            }
        }
    }

    async fn client(&self) -> HttpResult<Client> {
        let metadata = self.metadata().await?;
        let device = metadata
            .additional_metadata()
            .device_authorization_endpoint
            .clone();
        Ok(
            CoreClient::from_provider_metadata(metadata, ClientId::new(CLIENT_ID.into()), None)
                .set_device_authorization_url(device),
        )
    }

    async fn metadata(&self) -> HttpResult<Metadata> {
        Metadata::discover_async(self.issuer.clone(), &self.http)
            .await
            .map_err(|error| {
                tracing::warn!("Could not read xAI's sign-in configuration: {error}");
                upstream()
            })
    }
}

async fn answer(request: reqwest::RequestBuilder, session: &Session) -> Result<Value, RpcError> {
    read(send(request, session).await?).await
}

async fn send(
    request: reqwest::RequestBuilder,
    session: &Session,
) -> Result<reqwest::Response, RpcError> {
    let request = request.bearer_auth(&session.access_token);
    request.send().await.map_err(|error| {
        RpcError::internal(if error.is_timeout() {
            "xAI did not answer in time."
        } else {
            "xAI could not be reached."
        })
    })
}

async fn read(answer: reqwest::Response) -> Result<Value, RpcError> {
    let status = answer.status();
    let body = answer.json::<Value>().await;
    if !status.is_success() {
        return Err(refused(match body.as_ref().map(|body| &body["error"]) {
            Ok(Value::String(error)) => format!("xAI refused ({status}): {error}"),
            Ok(error) if !error.is_null() => format!("xAI refused ({status}): {error}"),
            _ => format!("xAI refused ({status})."),
        }));
    }
    body.map_err(|_| RpcError::internal("xAI's answer could not be read."))
}

fn refused(reason: String) -> RpcError {
    tracing::warn!("{reason}");
    RpcError::internal(reason)
}

/// A renewal may leave the refresh token out, which then stays the `old` one.
fn session(tokens: &CoreTokenResponse, old: Option<&Session>) -> HttpResult<Session> {
    let refresh_token = tokens
        .refresh_token()
        .map(|token| token.secret().clone())
        .or_else(|| old.map(|old| old.refresh_token.clone()))
        .ok_or_else(upstream)?;
    let lifetime = tokens.expires_in().unwrap_or(DEFAULT_LIFETIME);
    Ok(Session {
        access_token: tokens.access_token().secret().clone(),
        refresh_token,
        expires_at: OffsetDateTime::now_utc().unix_timestamp() + lifetime.as_secs() as i64,
    })
}

/// xAI's error code, or the kind of failure. Never the response, which may hold a token.
fn reason<E, T>(error: &RequestTokenError<E, StandardErrorResponse<T>>) -> String
where
    E: std::error::Error,
    T: ErrorResponseType + std::fmt::Display,
{
    match error {
        RequestTokenError::ServerResponse(response) => response.error().to_string(),
        RequestTokenError::Request(_) => "no answer".into(),
        RequestTokenError::Parse(..) | RequestTokenError::Other(_) => "unreadable answer".into(),
    }
}

fn upstream() -> Failure {
    Failure::upstream("xAI")
}
