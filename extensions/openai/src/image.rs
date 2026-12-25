use std::time::Duration;

use ducktory_extension_sdk::{
    GeneratedMedia, Matara, MediaFile, MediaKind, MediaModel, MediaModelDetails, MediaRequest,
    RpcError,
};
use serde_json::json;
use uuid::Uuid;

use crate::openai::OpenAi;

/// The best first, with OpenAI's own words for what each is for.
const MODELS: [(&str, &str); 4] = [
    (
        "gpt-image-2.6-sunburst",
        "Images from text, for detailed visual work. OpenAI's latest.",
    ),
    (
        "gpt-image-2.6-flare",
        "Images from text, for fast iteration. OpenAI's latest.",
    ),
    (
        "gpt-image-2.5-sunburst",
        "Images from text, for workflows where precision matters most. The generation before 2.6.",
    ),
    (
        "gpt-image-2.5-flare",
        "Images from text, for fast, high-quality everyday images. The generation before 2.6.",
    ),
];
/// `CreateImageRequest` of OpenAI's OpenAPI document, without `model`, what only its retired
/// models take, `null` for a left-out value, what identifies an end user, and streaming.
const INPUT_SCHEMA: &str = include_str!("image/input.json");
const RETURNS: &str = "One image file for each of `n`, in `output_format`. `data` has the size, quality, background and format OpenAI used, and the tokens it counted.";

/// Base64 characters in one message to Matara, which takes 8 MB. A multiple of 4, so each part
/// decodes on its own.
const PART: usize = 6_000_000;
const EXEC_TIMEOUT: Duration = Duration::from_secs(60);
const ANSWER_MARGIN: Duration = Duration::from_secs(10);

pub(crate) fn models(kind: Option<MediaKind>) -> Vec<MediaModel> {
    if kind.is_some_and(|kind| kind != MediaKind::Image) {
        return Vec::new();
    }
    MODELS
        .map(|(name, description)| MediaModel {
            name: name.into(),
            kind: MediaKind::Image,
            description: description.into(),
        })
        .to_vec()
}

pub(crate) fn model(name: &str) -> Result<MediaModelDetails, RpcError> {
    if !MODELS.iter().any(|(known, _)| *known == name) {
        return Err(RpcError::invalid_params(format!(
            "OpenAI has no image model named {name}."
        )));
    }
    Ok(MediaModelDetails {
        input_schema: serde_json::from_str(INPUT_SCHEMA).expect("the input schema is JSON"),
        returns: RETURNS.into(),
    })
}

pub(crate) async fn generate(
    openai: &OpenAi,
    key: &str,
    matara: &Matara,
    request: MediaRequest,
) -> Result<GeneratedMedia, RpcError> {
    let mut body = request.input;
    body["model"] = json!(request.model);
    let mut answer = openai.generate_image(key, &body).await?;
    let format = answer["output_format"]
        .as_str()
        .or(body["output_format"].as_str())
        .unwrap_or("png");
    let media_type = match format {
        "svg" => "image/svg+xml".into(),
        format => format!("image/{format}"),
    };
    let images = answer["data"].as_array().map(Vec::as_slice);
    let mut files = Vec::new();
    for image in images.unwrap_or_default() {
        let data = image["b64_json"].as_str().ok_or_else(no_image)?;
        // The agent may name the same folder again.
        let id = Uuid::new_v4().simple().to_string();
        let path = format!("{}/image-{}.{format}", request.folder, &id[..8]);
        write(matara, &request.workbench_id, &path, data).await?;
        files.push(MediaFile {
            path,
            media_type: media_type.clone(),
        });
    }
    if files.is_empty() {
        return Err(no_image());
    }
    let mut data = answer
        .as_object_mut()
        .map(std::mem::take)
        .unwrap_or_default();
    data.retain(|name, value| !matches!(name.as_str(), "data" | "created") && !value.is_null());
    Ok(GeneratedMedia { files, data })
}

fn no_image() -> RpcError {
    RpcError::internal("OpenAI answered without image data.")
}

async fn write(
    matara: &Matara,
    workbench_id: &str,
    path: &str,
    data: &str,
) -> Result<(), RpcError> {
    let mut script = r#"mkdir -p -- "$(dirname -- "$1")" && base64 -d > "$1.part""#;
    let mut rest = data;
    while !rest.is_empty() {
        let (part, after) = rest
            .split_at_checked(PART.min(rest.len()))
            .ok_or_else(|| RpcError::internal("OpenAI answered with unreadable image data."))?;
        exec(matara, workbench_id, script, path, part).await?;
        script = r#"base64 -d >> "$1.part""#;
        rest = after;
    }
    exec(matara, workbench_id, r#"mv -f -- "$1.part" "$1""#, path, "").await
}

async fn exec(
    matara: &Matara,
    workbench_id: &str,
    script: &str,
    path: &str,
    stdin: &str,
) -> Result<(), RpcError> {
    let params = json!({
        "workbenchId": workbench_id,
        "command": ["sh", "-c", script, "sh", path],
        "stdin": stdin,
        "timeoutMs": EXEC_TIMEOUT.as_millis() as u64,
    });
    let failed = |reason: &str| format!("Could not write the image into the Workbench: {reason}");
    let answer = matara
        .request("workbench/exec", params, EXEC_TIMEOUT + ANSWER_MARGIN)
        .await
        .map_err(|error| RpcError {
            code: error.code,
            message: failed(&error.message),
        })?;
    if answer["exitCode"] != 0 {
        let stderr = answer["stderr"].as_str().unwrap_or_default();
        return Err(RpcError::internal(failed(stderr.trim())));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
