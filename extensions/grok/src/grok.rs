use std::time::Duration;

use ducktory_extension_sdk::{Failure, HttpResult, ImageRequest, RpcError};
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
use serde::{Deserialize, Serialize};
use serde_json::json;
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
const DEFAULT_LIFETIME: Duration = Duration::from_secs(60 * 60);
const IMAGE_TIMEOUT: Duration = Duration::from_secs(120);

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
}

#[derive(Deserialize)]
struct Images {
    data: Vec<Image>,
}

/// An image xAI made, at an address that works for a short time.
#[derive(Deserialize)]
pub(crate) struct Image {
    pub url: String,
    pub mime_type: String,
}

#[derive(Deserialize)]
struct Refusal {
    error: String,
}

impl Grok {
    pub fn new(issuer: &str, api: &str) -> anyhow::Result<Self> {
        let http = reqwest::Client::builder()
            .user_agent(concat!("ducktory-grok/", env!("CARGO_PKG_VERSION")))
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(15))
            .build()?;
        Ok(Self {
            http,
            issuer: IssuerUrl::new(issuer.into())?,
            api: api.into(),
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

    pub async fn image(
        &self,
        session: &Session,
        request: &ImageRequest,
    ) -> Result<Image, RpcError> {
        let mut body = json!({"model": request.model, "prompt": request.prompt});
        if let Some(ratio) = &request.aspect_ratio {
            body["aspect_ratio"] = json!(ratio);
        }
        if let Some(resolution) = &request.resolution {
            body["resolution"] = json!(resolution.to_lowercase());
        }
        let answer = self
            .http
            .post(format!("{}/images/generations", self.api))
            .timeout(IMAGE_TIMEOUT)
            .bearer_auth(&session.access_token)
            .json(&body)
            .send()
            .await
            .map_err(|error| {
                RpcError::internal(if error.is_timeout() {
                    "xAI did not answer in time."
                } else {
                    "xAI could not be reached."
                })
            })?;
        let status = answer.status();
        if !status.is_success() {
            let reason = match answer.json::<Refusal>().await {
                Ok(refusal) => format!("xAI refused the image ({status}): {}", refusal.error),
                Err(_) => format!("xAI refused the image ({status})."),
            };
            tracing::warn!("{reason}");
            return Err(RpcError::internal(reason));
        }
        answer
            .json::<Images>()
            .await
            .ok()
            .and_then(|images| images.data.into_iter().next())
            .ok_or_else(|| RpcError::internal("xAI answered without an image."))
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
