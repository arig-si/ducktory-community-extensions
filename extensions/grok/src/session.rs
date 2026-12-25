use std::sync::Arc;

use ducktory_extension_sdk::{Failure, HttpResult, Matara};
use openidconnect::core::CoreDeviceAuthorizationResponse;
use serde::{Deserialize, Serialize};
use serde_json::json;
use time::OffsetDateTime;
use tokio::task::AbortHandle;

use crate::{Service, State};

const ACCOUNT: &str = "account";
const SESSION: &str = "session";

/// Seconds before the access token expires.
const RENEW_BEFORE: i64 = 5 * 60;
/// Longer than `RENEW_BEFORE`, for when Matara's clock runs ahead of this one.
const STALE_BEFORE: i64 = 10 * 60;

#[derive(Deserialize, Serialize)]
pub(crate) struct Account {
    pub subject: String,
    pub email: Option<String>,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct Session {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_at: i64,
}

/// A sign-in that waits for the owner's approval at xAI, or why it failed.
pub(crate) struct Attempt {
    pub code: String,
    pub address: String,
    pub failure: Option<String>,
    waiting: AbortHandle,
}

impl Drop for Attempt {
    fn drop(&mut self) {
        self.waiting.abort();
    }
}

pub(crate) async fn account(matara: &Matara) -> HttpResult<Option<Account>> {
    Ok(matara.stored(ACCOUNT).await?)
}

pub(crate) async fn begin(service: &State) -> HttpResult<()> {
    let device = service.grok.begin().await?;
    let mut attempt = service.attempt.lock().await;
    let address = match device.verification_uri_complete() {
        Some(address) => address.secret().clone(),
        None => device.verification_uri().to_string(),
    };
    *attempt = Some(Attempt {
        code: device.user_code().secret().clone(),
        address,
        failure: None,
        waiting: tokio::spawn(finish(service.clone(), device)).abort_handle(),
    });
    Ok(())
}

async fn finish(service: State, device: CoreDeviceAuthorizationResponse) {
    let outcome = sign_in(&service, &device).await;
    let mut attempt = service.attempt.lock().await;
    match outcome {
        Ok(()) => *attempt = None,
        Err(failure) => {
            if let Some(attempt) = attempt.as_mut() {
                attempt.failure = Some(failure.1);
            }
        }
    }
}

async fn sign_in(service: &Service, device: &CoreDeviceAuthorizationResponse) -> HttpResult<()> {
    let (account, session) = service.grok.finish(device).await?;
    let _changing = service.session.lock().await;
    let matara: Arc<Matara> = service.matara()?;
    match account {
        Some(account) => matara.store(ACCOUNT, json!(account), false).await?,
        None => matara.forget(ACCOUNT).await?,
    }
    keep(&matara, &session).await
}

/// The session, renewed when its access token is about to expire. `None` when there is none.
pub(crate) async fn current(service: &Service, matara: &Matara) -> HttpResult<Option<Session>> {
    let _changing = service.session.lock().await;
    let Some(session) = matara.stored::<Session>(SESSION).await? else {
        return Ok(None);
    };
    if OffsetDateTime::now_utc().unix_timestamp() < session.expires_at - STALE_BEFORE {
        return Ok(Some(session));
    }
    let renewed = service.grok.renew(&session).await?;
    match &renewed {
        Some(session) => keep(matara, session).await?,
        None => matara.forget(SESSION).await?,
    }
    Ok(renewed)
}

/// Whether xAI confirmed that the session has ended there too.
pub(crate) async fn sign_out(service: &Service, matara: &Matara) -> HttpResult<bool> {
    *service.attempt.lock().await = None;
    let _changing = service.session.lock().await;
    let confirmed = match matara.stored::<Session>(SESSION).await? {
        Some(session) => service.grok.revoke(&session).await.is_ok(),
        None => true,
    };
    matara.forget(SESSION).await?;
    matara.forget(ACCOUNT).await?;
    Ok(confirmed)
}

async fn keep(matara: &Matara, session: &Session) -> HttpResult<()> {
    matara.store(SESSION, json!(session), true).await?;
    let renew_at = OffsetDateTime::from_unix_timestamp(session.expires_at - RENEW_BEFORE)
        .map_err(|_| Failure::internal())?;
    matara.create_timer(renew_at, json!({})).await?;
    Ok(())
}
