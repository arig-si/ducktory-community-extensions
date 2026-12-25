use std::time::Duration;

use ducktory_extension_sdk::{
    GeneratedImage, ImageRequest, Matara, Model, Output, Parameters, RpcError,
};
use serde_json::{Value, json};

use crate::openai::OpenAi;

const MODELS: [&str; 4] = [
    "gpt-image-2.6-flare",
    "gpt-image-2.6-sunburst",
    "gpt-image-2.5-flare",
    "gpt-image-2.5-sunburst",
];
const ASPECT_RATIOS: [(&str, u32, u32); 11] = [
    ("1:1", 1, 1),
    ("3:2", 3, 2),
    ("2:3", 2, 3),
    ("4:3", 4, 3),
    ("3:4", 3, 4),
    ("16:9", 16, 9),
    ("9:16", 9, 16),
    ("2:1", 2, 1),
    ("1:2", 1, 2),
    ("3:1", 3, 1),
    ("1:3", 1, 3),
];
/// With the most pixels an image of that resolution has. For 4K it is OpenAI's own limit.
const RESOLUTIONS: [(&str, u32); 3] = [
    ("1K", 1024 * 1024),
    ("2K", 2048 * 2048),
    ("4K", 3840 * 2160),
];
/// OpenAI takes edges that are multiples of this.
const EDGE_STEP: u32 = 16;
const LONGEST_EDGE: u32 = 3840;

/// Base64 characters in one message to Matara, which takes 8 MB. A multiple of 4, so each part
/// decodes on its own.
const PART: usize = 6_000_000;
const EXEC_TIMEOUT: Duration = Duration::from_secs(60);
const ANSWER_MARGIN: Duration = Duration::from_secs(10);

pub(crate) fn models() -> Vec<Model> {
    MODELS
        .map(|name| Model {
            name: name.into(),
            output: Output::Image,
            parameters: Parameters {
                aspect_ratio: ASPECT_RATIOS.map(|(name, ..)| name.into()).to_vec(),
                resolution: RESOLUTIONS.map(|(name, _)| name.into()).to_vec(),
            },
        })
        .to_vec()
}

pub(crate) async fn generate(
    openai: &OpenAi,
    key: &str,
    matara: &Matara,
    request: ImageRequest,
) -> Result<GeneratedImage, RpcError> {
    let size = size(
        request.aspect_ratio.as_deref(),
        request.resolution.as_deref(),
    )?;
    let answer = openai
        .generate_image(
            key,
            &json!({"model": request.model, "prompt": request.prompt, "size": size, "n": 1}),
        )
        .await?;
    let data = answer["data"][0]["b64_json"]
        .as_str()
        .ok_or_else(|| RpcError::internal("OpenAI answered without image data."))?;
    let (extension, media_type) = format(data)?;
    let path = format!("{}.{extension}", request.path);
    write(matara, &request.workbench_id, &path, data).await?;
    Ok(GeneratedImage {
        path,
        media_type: media_type.into(),
        warnings: ignored(&request, &size, &answer),
    })
}

/// The largest size of that aspect ratio within the resolution.
fn size(aspect_ratio: Option<&str>, resolution: Option<&str>) -> Result<String, RpcError> {
    if aspect_ratio.is_none() && resolution.is_none() {
        return Ok("auto".into());
    }
    let aspect_ratio = aspect_ratio.unwrap_or("1:1");
    let resolution = resolution.unwrap_or("1K");
    let Some((_, width, height)) = ASPECT_RATIOS
        .iter()
        .find(|(name, ..)| *name == aspect_ratio)
    else {
        let known = ASPECT_RATIOS.map(|(name, ..)| name).join(", ");
        return Err(RpcError::invalid_params(format!(
            "OpenAI's models have no aspect ratio {aspect_ratio}. Use one of {known}."
        )));
    };
    let Some((_, pixels)) = RESOLUTIONS.iter().find(|(name, _)| *name == resolution) else {
        let known = RESOLUTIONS.map(|(name, _)| name).join(", ");
        return Err(RpcError::invalid_params(format!(
            "OpenAI's models have no resolution {resolution}. Use one of {known}."
        )));
    };
    let (width, height) = (width * EDGE_STEP, height * EDGE_STEP);
    let scale = (pixels / (width * height))
        .isqrt()
        .min(LONGEST_EDGE / width.max(height));
    Ok(format!("{}x{}", width * scale, height * scale))
}

/// The options whose size OpenAI did not follow, by the size it says the image has.
fn ignored(request: &ImageRequest, size: &str, answer: &Value) -> Vec<String> {
    if size == "auto" || answer["size"].as_str().is_none_or(|made| made == size) {
        return Vec::new();
    }
    [
        ("aspectRatio", &request.aspect_ratio),
        ("resolution", &request.resolution),
    ]
    .into_iter()
    .filter(|(_, asked)| asked.is_some())
    .map(|(name, _)| name.into())
    .collect()
}

/// The file extension and media type, by the image's first bytes in base64.
fn format(data: &str) -> Result<(&'static str, &'static str), RpcError> {
    [
        ("iVBORw0KGgo", "png", "image/png"),
        ("/9j/", "jpg", "image/jpeg"),
        ("UklGR", "webp", "image/webp"),
    ]
    .into_iter()
    .find(|(start, ..)| data.starts_with(start))
    .map(|(_, extension, media_type)| (extension, media_type))
    .ok_or_else(|| RpcError::internal("OpenAI answered with an image of an unknown format."))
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
