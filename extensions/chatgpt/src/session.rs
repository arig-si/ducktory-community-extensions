use ducktory_extension_sdk::{Failure, HttpResult, Matara};
use serde::{Deserialize, Serialize};
use serde_json::json;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::{
    Service,
    chatgpt::{self, Attempt},
};

const HOST_ID: &str = "host_id";
const ACCOUNT: &str = "account";
const SESSION: &str = "session";

/// Seconds before the access token expires.
const RENEW_BEFORE: i64 = 10 * 60;
/// Longer than `RENEW_BEFORE`, for when Matara's clock runs ahead of this one.
const STALE_BEFORE: i64 = 15 * 60;

#[derive(Deserialize, Serialize)]
pub(crate) struct Account {
    pub client_id: String,
    pub subject: String,
    pub email: Option<String>,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct Session {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_at: i64,
}

pub(crate) async fn host_id(matara: &Matara) -> HttpResult<String> {
    if let Some(id) = matara.stored(HOST_ID).await? {
        return Ok(id);
    }
    let id = Uuid::new_v4().urn().to_string();
    matara.store(HOST_ID, json!(id), false).await?;
    Ok(id)
}

pub(crate) async fn account(matara: &Matara) -> HttpResult<Option<Account>> {
    Ok(matara.stored(ACCOUNT).await?)
}

pub(crate) async fn sign_in(
    service: &Service,
    matara: &Matara,
    attempt: Attempt,
    code: String,
    issued: Option<String>,
) -> HttpResult<()> {
    let _changing = service.session.lock().await;
    let (new, session) = service.chatgpt.finish(attempt, code, issued).await?;
    if account(matara)
        .await?
        .is_some_and(|known| known.subject != new.subject)
    {
        return Err(chatgpt::another_account());
    }
    matara.store(ACCOUNT, json!(new), false).await?;
    keep(matara, &session).await
}

/// The session, renewed when its access token is about to expire. `None` when there is none.
pub(crate) async fn current(service: &Service, matara: &Matara) -> HttpResult<Option<Session>> {
    let _changing = service.session.lock().await;
    let (Some(account), Some(session)) = (
        account(matara).await?,
        matara.stored::<Session>(SESSION).await?,
    ) else {
        return Ok(None);
    };
    if OffsetDateTime::now_utc().unix_timestamp() < session.expires_at - STALE_BEFORE {
        return Ok(Some(session));
    }
    let renewed = service.chatgpt.renew(&account, &session).await?;
    match &renewed {
        Some(session) => keep(matara, session).await?,
        None => matara.forget(SESSION).await?,
    }
    Ok(renewed)
}

/// Whether OpenAI confirmed that the session has ended there too.
pub(crate) async fn sign_out(service: &Service, matara: &Matara) -> HttpResult<bool> {
    let _changing = service.session.lock().await;
    let confirmed = match (
        account(matara).await?,
        matara.stored::<Session>(SESSION).await?,
    ) {
        (Some(account), Some(session)) => service.chatgpt.revoke(&account, &session).await.is_ok(),
        _ => true,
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
