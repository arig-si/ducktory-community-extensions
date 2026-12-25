use std::time::Duration;

use ducktory_extension_sdk::{Failure, HttpResult};
use reqwest::{
    Client, Response, StatusCode, Url,
    header::{HeaderMap, HeaderValue},
};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Map, Value, json};

pub(crate) const API: &str = "https://api.elevenlabs.io";
/// Music can take minutes. Matara waits 10 minutes in all.
const AUDIO_TIMEOUT: Duration = Duration::from_secs(9 * 60);
/// What ElevenLabs says about a generation in the headers of its answer, under the names that its
/// inputs use.
const FACTS: [(&str, &str); 3] = [
    ("request-id", "request_id"),
    ("song-id", "song_id"),
    ("character-cost", "character_cost"),
];

pub(crate) struct ElevenLabs {
    client: Client,
    api: Url,
}

pub(crate) struct Audio {
    pub bytes: Vec<u8>,
    pub data: Map<String, Value>,
}

#[derive(Deserialize)]
pub(crate) struct Voice {
    pub voice_id: String,
    pub name: String,
    pub category: String,
    #[serde(default)]
    pub labels: Map<String, Value>,
}

#[derive(Deserialize)]
struct VoicePage {
    voices: Vec<Voice>,
    has_more: bool,
    next_page_token: Option<String>,
}

#[derive(Default, Deserialize)]
struct ErrorAnswer {
    #[serde(default)]
    detail: Value,
}

impl ElevenLabs {
    pub fn new(api: &str) -> anyhow::Result<Self> {
        let client = Client::builder()
            .user_agent(concat!("ducktory-elevenlabs/", env!("CARGO_PKG_VERSION")))
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(15))
            .build()?;
        Ok(Self {
            client,
            api: api.parse()?,
        })
    }

    /// Whether ElevenLabs knows the key. One that may not read the user is refused and is known.
    pub async fn accepts(&self, key: &str) -> HttpResult<bool> {
        // Characters that no key has.
        let Ok(headers) = authorization(key) else {
            return Ok(false);
        };
        let request = self.client.get(self.url(&["v1", "user"])).headers(headers);
        let response = request.send().await.map_err(|_| upstream())?;
        match response.status() {
            status if status.is_success() || status == StatusCode::FORBIDDEN => Ok(true),
            StatusCode::UNAUTHORIZED => {
                Ok(detail(response).await["status"] == "missing_permissions")
            }
            status => {
                tracing::warn!("ElevenLabs answered the key check with {status}");
                Err(upstream())
            }
        }
    }

    /// Every voice of the account, those of its own before the ones ElevenLabs gives everyone.
    pub async fn voices(&self, key: &str) -> HttpResult<Vec<Voice>> {
        let mut voices = Vec::new();
        let mut url = self.url(&["v2", "voices"]);
        url.query_pairs_mut().append_pair("page_size", "100");
        let first = url.clone();
        loop {
            let page: VoicePage = self.read(key, url).await?;
            voices.extend(page.voices);
            let Some(token) = page.next_page_token.filter(|_| page.has_more) else {
                break;
            };
            url = first.clone();
            url.query_pairs_mut().append_pair("next_page_token", &token);
        }
        voices.sort_by_key(|voice| voice.category == "premade");
        Ok(voices)
    }

    /// The sound filters, rooms and background noises that `audio_effects` takes.
    pub async fn audio_effects(&self, key: &str) -> HttpResult<Value> {
        self.read(key, self.url(&["v1", "audio-effects", "catalog"]))
            .await
    }

    /// Sends `body` to a generation endpoint and gives the audio of its answer unchanged.
    pub async fn generate(
        &self,
        key: &str,
        path: &[&str],
        query: &[(&str, Value)],
        body: &Value,
    ) -> HttpResult<Audio> {
        let response = self
            .client
            .post(self.url(path))
            .headers(authorization(key)?)
            .query(query)
            .timeout(AUDIO_TIMEOUT)
            .json(body)
            .send()
            .await
            .map_err(|_| upstream())?;
        let response = succeeded(response, "generated no audio").await?;
        let data = FACTS
            .iter()
            .filter_map(|(header, name)| {
                let value = response.headers().get(*header)?.to_str().ok()?;
                Some(((*name).into(), json!(value)))
            })
            .collect();
        let bytes = response.bytes().await.map_err(|_| upstream())?.into();
        Ok(Audio { bytes, data })
    }

    async fn read<T: DeserializeOwned>(&self, key: &str, url: Url) -> HttpResult<T> {
        let request = self.client.get(url).headers(authorization(key)?);
        let response = request.send().await.map_err(|_| upstream())?;
        let response = succeeded(response, "did not answer").await?;
        response.json().await.map_err(|_| upstream())
    }

    fn url(&self, path: &[&str]) -> Url {
        let mut url = self.api.clone();
        url.path_segments_mut()
            .expect("the API has an http address")
            .clear()
            .extend(path);
        url
    }
}

fn authorization(key: &str) -> HttpResult<HeaderMap> {
    let mut key = HeaderValue::from_str(key).map_err(|_| Failure::internal())?;
    key.set_sensitive(true);
    Ok(HeaderMap::from_iter([(
        "xi-api-key".parse().expect("a header name"),
        key,
    )]))
}

async fn succeeded(response: Response, failed: &str) -> HttpResult<Response> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let reason = reason(&detail(response).await).unwrap_or(status.to_string());
    tracing::warn!("ElevenLabs {failed}: {status}");
    Err(Failure::conflict(format!("ElevenLabs {failed}: {reason}")))
}

async fn detail(response: Response) -> Value {
    response
        .json::<ErrorAnswer>()
        .await
        .unwrap_or_default()
        .detail
}

/// One message, or one for each part of the input that does not fit.
fn reason(detail: &Value) -> Option<String> {
    if let Some(message) = detail["message"].as_str() {
        return Some(message.into());
    }
    let problems: Vec<_> = detail
        .as_array()?
        .iter()
        .filter_map(|problem| {
            let place: Vec<_> = problem["loc"]
                .as_array()?
                .iter()
                .map(|part| part.as_str().map_or(part.to_string(), Into::into))
                .collect();
            Some(format!("{}: {}", place.join("."), problem["msg"].as_str()?))
        })
        .collect();
    (!problems.is_empty()).then(|| problems.join("; "))
}

fn upstream() -> Failure {
    Failure::upstream("ElevenLabs")
}
