use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One entry of the answer to `tool/list`: a tool of the Extension's own that agents can call.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Tool {
    /// The tool's name within the Extension, such as `x_search`. Agents see it after the
    /// Extension's short name, as `grok__x_search`.
    pub name: String,
    /// What the agent reads to decide whether to call the tool.
    pub description: String,
    /// The JSON Schema of the tool's arguments.
    pub input_schema: Value,
}

/// The answer to `tool/list`.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct Tools {
    pub tools: Vec<Tool>,
}

/// The params of `tool/call`.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCall {
    pub workbench_id: String,
    /// The name of one of the Extension's own tools, as it listed it.
    pub name: String,
    pub arguments: Value,
}

/// The answer to `tool/call`.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct ToolResult {
    pub result: Value,
}
