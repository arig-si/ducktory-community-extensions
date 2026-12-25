use ducktory_extension_sdk::{
    GeneratedMedia, Matara, MediaFile, MediaKind, MediaRequest, RpcError,
};
use serde_json::{Value, json};

use crate::{Service, models::Model, session};

pub(crate) fn model(name: &str) -> Result<&'static Model, RpcError> {
    Model::named(name)
        .ok_or_else(|| RpcError::invalid_params(format!("Grok has no media model {name}.")))
}

pub(crate) async fn generate(
    service: &Service,
    matara: &Matara,
    request: MediaRequest,
) -> Result<GeneratedMedia, RpcError> {
    let model = model(&request.model)?;
    let session = session::current(service, matara).await?.ok_or_else(|| {
        RpcError::internal("Not signed in to Grok. An Owner signs in on Matara's Settings page.")
    })?;
    let edits_image = ["image", "images"]
        .iter()
        .any(|field| request.input.get(field).is_some());
    let mut body = request.input;
    body["model"] = json!(model.model);

    let (answer, made) = match model.kind {
        MediaKind::Image => {
            let endpoint = if edits_image {
                "images/edits"
            } else {
                model.endpoint
            };
            let answer = service.grok.images(&session, endpoint, &body).await?;
            let made = images(&answer);
            (answer, made)
        }
        _ => {
            let answer = service.grok.video(&session, model.endpoint, &body).await?;
            let made = video(&answer)?;
            (answer, made)
        }
    };
    if made.is_empty() {
        return Err(RpcError::internal("xAI answered without a file."));
    }

    let mut files = Vec::new();
    for (name, media_type, url) in made {
        let path = format!("{}/{name}", request.folder);
        matara
            .write_file(&request.workbench_id, &path, &url)
            .await?;
        files.push(MediaFile { path, media_type });
    }
    let data = match answer {
        Value::Object(data) => data,
        _ => Default::default(),
    };
    Ok(GeneratedMedia { files, data })
}

/// The name, media type and address of each image.
fn images(answer: &Value) -> Vec<(String, String, String)> {
    let images: Vec<_> = answer["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|image| Some((image["url"].as_str()?, image["mime_type"].as_str())))
        .collect();
    let one = images.len() == 1;
    images
        .into_iter()
        .enumerate()
        .map(|(index, (url, media_type))| {
            let media_type = media_type.unwrap_or("image/jpeg");
            let extension = match media_type.trim_start_matches("image/") {
                "jpeg" => "jpg",
                other => other,
            };
            let name = if one {
                format!("image.{extension}")
            } else {
                format!("image-{}.{extension}", index + 1)
            };
            (name, media_type.into(), url.into())
        })
        .collect()
}

fn video(answer: &Value) -> Result<Vec<(String, String, String)>, RpcError> {
    let video = &answer["video"];
    if video["respect_moderation"] == json!(false) {
        return Err(RpcError::internal(
            "xAI withheld the video because of its moderation rules.",
        ));
    }
    let url = video["url"].as_str().filter(|url| !url.is_empty());
    Ok(url
        .map(|url| ("video.mp4".into(), "video/mp4".into(), url.into()))
        .into_iter()
        .collect())
}
