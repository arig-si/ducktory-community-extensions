use std::hash::{DefaultHasher, Hash, Hasher};

use base64::{Engine, engine::general_purpose::STANDARD};
use dom_smoothie::{Config, Readability, TextMode, dom_query::Document};
use ducktory_extension_sdk::{Matara, RpcError, WebPage, WebPageContent};
use url::Url;

use crate::moli::Rendered;

/// The longest text answered in the message. A longer one goes into a file in the Workbench.
/// The Ducktory Harness shows its agent only the start and end of a tool result over 1,500
/// tokens, which it counts as 6,000 characters, the title and JSON escaping included.
pub(crate) const LONGEST_ANSWERED: usize = 4_000;

pub(crate) async fn answer(
    matara: &Matara,
    workbench_id: &str,
    rendered: Rendered,
) -> Result<WebPage, RpcError> {
    let (title, text) = read(&rendered).ok_or_else(|| {
        RpcError::internal(format!(
            "Could not read {}: the page has no text.",
            rendered.url
        ))
    })?;
    let content = if text.len() <= LONGEST_ANSWERED {
        WebPageContent::Text(text)
    } else {
        let path = path(&rendered.url);
        matara
            .write_data(workbench_id, &path, &STANDARD.encode(text))
            .await?;
        WebPageContent::Path(path)
    };
    Ok(WebPage { title, content })
}

/// The page's title and its main content as markdown. A page too small to have a main part is
/// read whole.
fn read(rendered: &Rendered) -> Option<(String, String)> {
    let config = Config {
        text_mode: TextMode::Markdown,
        ..Config::default()
    };
    let article = Readability::new(rendered.html.as_str(), Some(&rendered.url), Some(config))
        .and_then(|mut readability| readability.parse())
        .ok();
    let main = article
        .as_ref()
        .map(|article| article.text_content.trim().to_string())
        .filter(|text| !text.is_empty());
    let text = main
        .or_else(|| {
            Some(
                Document::from(rendered.html.as_str())
                    .md(None)
                    .trim()
                    .to_string(),
            )
        })
        .filter(|text| !text.is_empty())?;
    let title = [
        rendered.title.trim(),
        article.as_ref().map_or("", |article| article.title.trim()),
        &rendered.url,
    ]
    .into_iter()
    .find(|title| !title.is_empty())?
    .to_string();
    Some((title, text))
}

/// The same file for the same address, so reading a page again replaces its file.
fn path(url: &str) -> String {
    let host: String = Url::parse(url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned))
        .unwrap_or_default()
        .chars()
        .filter(|character| character.is_ascii_alphanumeric() || matches!(character, '.' | '-'))
        .collect();
    let mut hasher = DefaultHasher::new();
    url.hash(&mut hasher);
    format!("web/{host}-{:08x}.md", hasher.finish() as u32)
}

#[cfg(test)]
mod tests;
