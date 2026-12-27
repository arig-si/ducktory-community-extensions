use std::time::Duration;

use axum::http::StatusCode;
use ducktory_extension_sdk::{Failure, HttpResult};
use openidconnect::{
    AdditionalProviderMetadata, AuthenticationFlow, AuthorizationCode, ClientId, CsrfToken,
    EndpointMaybeSet, EndpointNotSet, EndpointSet, IssuerUrl, Nonce, OAuth2TokenResponse,
    PkceCodeChallenge, PkceCodeVerifier, ProviderMetadata, RedirectUrl, RefreshToken,
    RequestTokenError, RevocationUrl, Scope, TokenResponse,
    core::{
        CoreAuthDisplay, CoreClaimName, CoreClaimType, CoreClient, CoreClientAuthMethod,
        CoreErrorResponseType, CoreGrantType, CoreJsonWebKey, CoreJweContentEncryptionAlgorithm,
        CoreJweKeyManagementAlgorithm, CoreResponseMode, CoreResponseType,
        CoreSubjectIdentifierType, CoreTokenResponse,
    },
    url::Url,
};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::{
    search::{self, Found},
    session::{Account, Session},
};

pub(crate) const ISSUER: &str = "https://auth.openai.com";
const REGISTRATION: &str = "dynamic_agent_client";
const AGENT_NAME: &str = "Ducktory";
pub(crate) const API: &str = "https://api.openai.com/v1";
const RESOURCE: &str = API;
const PLAN_USE: &str = "chatgpt.tokens.use.direct";
const SCOPES: [&str; 5] = [
    "profile",
    "email",
    "offline_access",
    "resource.invoke",
    PLAN_USE,
];
const SEARCH_TIMEOUT: Duration = Duration::from_secs(120);
/// The codes OpenAI documents for a refresh token that no longer works.
const SESSION_ENDED: [&str; 6] = [
    "invalid_grant",
    "invalid_refresh_token",
    "token_expired",
    "refresh_token_expired",
    "refresh_token_invalidated",
    "refresh_token_reused",
];

#[derive(Clone, Debug, Deserialize, Serialize)]
struct Revocation {
    revocation_endpoint: RevocationUrl,
}

impl AdditionalProviderMetadata for Revocation {}

type Metadata = ProviderMetadata<
    Revocation,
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
    EndpointNotSet,
    EndpointNotSet,
    EndpointNotSet,
    EndpointMaybeSet,
    EndpointMaybeSet,
>;

pub(crate) struct ChatGpt {
    http: reqwest::Client,
    issuer: IssuerUrl,
    api: String,
    /// Without a limit on the whole answer, which streams for as long as the model works.
    streaming: reqwest::Client,
}

#[derive(Deserialize)]
struct Catalog {
    models: Vec<Model>,
}

#[derive(Deserialize)]
pub(crate) struct Model {
    pub slug: String,
    pub context_window: Option<u64>,
    visibility: String,
}

/// A sign-in on its way through the owner's browser.
pub(crate) struct Attempt {
    pub state: CsrfToken,
    redirect: RedirectUrl,
    client_id: Option<String>,
    nonce: Nonce,
    verifier: PkceCodeVerifier,
}

impl ChatGpt {
    pub fn new(issuer: &str, api: &str) -> anyhow::Result<Self> {
        let http = reqwest::Client::builder()
            .user_agent(concat!("ducktory-chatgpt/", env!("CARGO_PKG_VERSION")))
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(15))
            .build()?;
        Ok(Self {
            http,
            issuer: IssuerUrl::new(issuer.into())?,
            api: api.into(),
            streaming: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(5))
                .build()?,
        })
    }

    /// The models the plan offers, in OpenAI's order.
    pub async fn models(&self, session: &Session) -> HttpResult<Vec<Model>> {
        let answer = self
            .http
            .get(format!("{}/models", self.api))
            .bearer_auth(&session.access_token)
            .send()
            .await
            .map_err(|_| upstream())?;
        if !answer.status().is_success() {
            return Err(refusal(session, answer).await);
        }
        let catalog: Catalog = answer.json().await.map_err(|_| upstream())?;
        Ok(catalog
            .models
            .into_iter()
            .filter(|model| model.visibility == "list")
            .collect())
    }

    pub async fn respond(
        &self,
        session: &Session,
        request: &serde_json::Value,
    ) -> HttpResult<reqwest::Response> {
        self.streaming
            .post(format!("{}/responses", self.api))
            .bearer_auth(&session.access_token)
            .json(request)
            .send()
            .await
            .map_err(|_| upstream())
    }

    /// Searches the web with OpenAI's hosted tool. `model` writes the answer.
    pub async fn search(&self, session: &Session, model: &str, query: &str) -> HttpResult<Found> {
        let answer = self
            .streaming
            .post(format!("{}/responses", self.api))
            .timeout(SEARCH_TIMEOUT)
            .bearer_auth(&session.access_token)
            .json(&search::request(model, query))
            .send()
            .await
            .map_err(|_| upstream())?;
        if !answer.status().is_success() {
            return Err(refusal(session, answer).await);
        }
        let events = answer.text().await.map_err(|_| upstream())?;
        search::found(&events).map_err(|message| said(session, &message))
    }

    pub async fn begin(
        &self,
        host_id: &str,
        client_id: Option<String>,
        redirect: RedirectUrl,
    ) -> HttpResult<(Url, Attempt)> {
        let client = self
            .client(client_id.as_deref().unwrap_or(REGISTRATION))
            .await?
            .set_redirect_uri(redirect.clone());
        let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
        let mut request = client
            .authorize_url(
                AuthenticationFlow::<CoreResponseType>::AuthorizationCode,
                CsrfToken::new_random,
                Nonce::new_random,
            )
            .add_scopes(SCOPES.map(|scope| Scope::new(scope.into())))
            .set_pkce_challenge(challenge)
            .add_extra_param("resource", RESOURCE)
            .add_extra_param("ext_agent_host_id", host_id);
        if client_id.is_none() {
            request = request.add_extra_param("agent_name_hint", AGENT_NAME);
        }
        let (url, state, nonce) = request.url();
        let attempt = Attempt {
            state,
            redirect,
            client_id,
            nonce,
            verifier,
        };
        Ok((url, attempt))
    }

    /// `issued` is the client ID of a new registration.
    pub async fn finish(
        &self,
        attempt: Attempt,
        code: String,
        issued: Option<String>,
    ) -> HttpResult<(Account, Session)> {
        let client_id = match (attempt.client_id, issued) {
            (Some(known), Some(other)) if known != other => return Err(another_account()),
            (known, issued) => known.or(issued).ok_or_else(upstream)?,
        };
        let client = self
            .client(&client_id)
            .await?
            .set_redirect_uri(attempt.redirect);
        let tokens = client
            .exchange_code(AuthorizationCode::new(code))
            .map_err(|_| upstream())?
            .set_pkce_verifier(attempt.verifier)
            .add_extra_param("resource", RESOURCE)
            .request_async(&self.http)
            .await
            .map_err(|error| {
                tracing::warn!("The code exchange failed: {}", reason(&error));
                upstream()
            })?;
        let account = {
            let claims = tokens
                .id_token()
                .ok_or_else(upstream)?
                .claims(&client.id_token_verifier(), &attempt.nonce)
                .map_err(|error| {
                    tracing::warn!("Refused OpenAI's ID token: {error}");
                    upstream()
                })?;
            Account {
                client_id,
                subject: claims.subject().to_string(),
                email: claims.email().map(|email| email.to_string()),
            }
        };
        let plan_use = Scope::new(PLAN_USE.into());
        if !tokens
            .scopes()
            .is_some_and(|scopes| scopes.contains(&plan_use))
        {
            return Err(not_granted());
        }
        Ok((account, session(&tokens)?))
    }

    /// `None` when the session has ended and the owner has to sign in again.
    pub async fn renew(&self, account: &Account, old: &Session) -> HttpResult<Option<Session>> {
        let renewed = self
            .client(&account.client_id)
            .await?
            .exchange_refresh_token(&RefreshToken::new(old.refresh_token.clone()))
            .map_err(|_| upstream())?
            .add_extra_param("resource", RESOURCE)
            .request_async(&self.http)
            .await;
        match renewed {
            Ok(tokens) => session(&tokens).map(Some),
            Err(error) => {
                let reason = reason(&error);
                tracing::warn!("The ChatGPT session was not renewed: {reason}");
                if SESSION_ENDED.contains(&reason.as_str()) {
                    Ok(None)
                } else {
                    Err(upstream())
                }
            }
        }
    }

    pub async fn revoke(&self, account: &Account, session: &Session) -> HttpResult<()> {
        let endpoint = self.metadata().await?.additional_metadata().clone();
        self.http
            .post(endpoint.revocation_endpoint.url().clone())
            .form(&[
                ("token", session.refresh_token.as_str()),
                ("token_type_hint", "refresh_token"),
                ("client_id", &account.client_id),
            ])
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|_| upstream())?;
        Ok(())
    }

    async fn client(&self, client_id: &str) -> HttpResult<Client> {
        let client_id = ClientId::new(client_id.into());
        let metadata = self.metadata().await?;
        Ok(CoreClient::from_provider_metadata(
            metadata, client_id, None,
        ))
    }

    async fn metadata(&self) -> HttpResult<Metadata> {
        Metadata::discover_async(self.issuer.clone(), &self.http)
            .await
            .map_err(|error| {
                tracing::warn!("Could not read OpenAI's sign-in configuration: {error}");
                upstream()
            })
    }
}

fn session(tokens: &CoreTokenResponse) -> HttpResult<Session> {
    let refresh_token = tokens.refresh_token().ok_or_else(upstream)?;
    let lifetime = tokens.expires_in().ok_or_else(upstream)?;
    Ok(Session {
        access_token: tokens.access_token().secret().clone(),
        refresh_token: refresh_token.secret().clone(),
        expires_at: OffsetDateTime::now_utc().unix_timestamp() + lifetime.as_secs() as i64,
    })
}

/// OpenAI's error code, or the kind of failure. Never the response, which may hold a token.
fn reason<E: std::error::Error>(
    error: &RequestTokenError<E, openidconnect::StandardErrorResponse<CoreErrorResponseType>>,
) -> String {
    match error {
        RequestTokenError::ServerResponse(response) => response.error().to_string(),
        RequestTokenError::Request(_) => "no answer".into(),
        RequestTokenError::Parse(..) | RequestTokenError::Other(_) => "unreadable answer".into(),
    }
}

/// OpenAI's own words for why it refused a request.
async fn refusal(session: &Session, answer: reqwest::Response) -> Failure {
    let body = answer.text().await.unwrap_or_default();
    let message = serde_json::from_str::<serde_json::Value>(&body)
        .ok()
        .and_then(|body| body["error"]["message"].as_str().map(String::from));
    match message.unwrap_or(body) {
        message if message.is_empty() => upstream(),
        message => said(session, &message),
    }
}

fn said(session: &Session, message: &str) -> Failure {
    Failure(
        StatusCode::BAD_GATEWAY,
        message.replace(&session.access_token, "[token]"),
    )
}

fn upstream() -> Failure {
    Failure::upstream("OpenAI")
}

pub(crate) fn not_granted() -> Failure {
    Failure::conflict(
        "ChatGPT did not give Ducktory permission to use your plan. Start again from the Settings page.",
    )
}

pub(crate) fn another_account() -> Failure {
    Failure::conflict(
        "This is not the ChatGPT account that was signed in before. Sign out on the Settings page to use another one.",
    )
}
