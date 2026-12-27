use ducktory_extension_sdk::{Matara, RpcError, Tool, ToolCall};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use time::{Date, format_description::well_known::Iso8601};

use crate::{Service, session, web};

const NAME: &str = "x_search";
/// xAI's limit for each list of handles.
const MAX_HANDLES: usize = 20;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Arguments {
    #[serde(skip_serializing)]
    query: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    allowed_x_handles: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    excluded_x_handles: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    from_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    to_date: Option<String>,
}

/// Offered only while somebody is signed in.
pub(crate) async fn tools(service: &Service, matara: &Matara) -> Result<Vec<Tool>, RpcError> {
    let signed_in = session::current(service, matara).await?.is_some();
    Ok(signed_in.then(tool).into_iter().collect())
}

fn tool() -> Tool {
    let handles = |description| {
        json!({
            "type": "array",
            "items": {"type": "string"},
            "maxItems": MAX_HANDLES,
            "description": description,
        })
    };
    let date =
        |description| json!({"type": "string", "format": "date", "description": description});
    Tool {
        name: NAME.into(),
        description: "Searches the posts on X. Gives an answer written from what it found, \
            and `citations` with the addresses of the posts. When `citations` is empty, \
            no post supports the answer. It cannot post or act on X."
            .into(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "query": {"type": "string", "description": "What to look up on X."},
                "allowed_x_handles": handles(
                    "Only posts from these handles. Not together with excluded_x_handles."
                ),
                "excluded_x_handles": handles("No posts from these handles."),
                "from_date": date("The first day to search, as YYYY-MM-DD."),
                "to_date": date("The end of the dates to search, as YYYY-MM-DD."),
            },
            "required": ["query"],
            "additionalProperties": false,
        }),
    }
}

pub(crate) async fn call(
    service: &Service,
    matara: &Matara,
    call: ToolCall,
) -> Result<Value, RpcError> {
    if call.name != NAME {
        return Err(RpcError::invalid_params(format!(
            "Grok has no tool {}.",
            call.name
        )));
    }
    let arguments: Arguments = serde_json::from_value(call.arguments)
        .map_err(|error| RpcError::invalid_params(format!("Unreadable arguments: {error}.")))?;
    // xAI takes a date it cannot read without a word and then finds no posts.
    for date in [&arguments.from_date, &arguments.to_date]
        .into_iter()
        .flatten()
    {
        Date::parse(date, &Iso8601::DATE).map_err(|_| {
            RpcError::invalid_params(format!("{date} is not a date written as YYYY-MM-DD."))
        })?;
    }
    let mut tool = json!(arguments);
    tool["type"] = json!(NAME);
    let answer = web::ask(service, matara, tool, &arguments.query).await?;
    let text = web::text(&answer);
    // X search also cites the profiles of the users it looked at.
    let citations: Vec<String> = web::sources(&answer, usize::MAX)
        .into_iter()
        .map(|source| source.url)
        .filter(|url| url.contains("/status/"))
        .collect();
    if text.is_empty() && citations.is_empty() {
        return Err(RpcError::internal(
            "xAI answered without a text or a source.",
        ));
    }
    Ok(json!({"answer": text, "citations": citations}))
}
