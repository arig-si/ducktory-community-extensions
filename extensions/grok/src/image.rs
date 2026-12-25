use ducktory_extension_sdk::{
    GeneratedImage, ImageRequest, Matara, Model, Output, Parameters, RpcError,
};

use crate::{Service, session};

const ASPECT_RATIOS: [&str; 13] = [
    "1:1", "3:4", "4:3", "9:16", "16:9", "2:3", "3:2", "9:19.5", "19.5:9", "9:20", "20:9", "1:2",
    "2:1",
];
const WIDE_ASPECT_RATIOS: [&str; 2] = ["21:9", "5:2"];
const RESOLUTIONS: [&str; 2] = ["1k", "2k"];

pub(crate) fn models() -> Vec<Model> {
    vec![
        model("grok-imagine-image", &ASPECT_RATIOS),
        model(
            "grok-imagine-image-2.0",
            &[&ASPECT_RATIOS[..], &WIDE_ASPECT_RATIOS].concat(),
        ),
    ]
}

fn model(name: &str, aspect_ratios: &[&str]) -> Model {
    Model {
        name: name.into(),
        output: Output::Image,
        parameters: Parameters {
            aspect_ratio: aspect_ratios.iter().map(ToString::to_string).collect(),
            resolution: RESOLUTIONS.map(String::from).into(),
        },
    }
}

pub(crate) async fn generate(
    service: &Service,
    matara: &Matara,
    request: ImageRequest,
) -> Result<GeneratedImage, RpcError> {
    let session = session::current(service, matara).await?.ok_or_else(|| {
        RpcError::internal("Not signed in to Grok. An Owner signs in on Matara's Settings page.")
    })?;
    let image = service.grok.image(&session, &request).await?;
    let extension = match image.mime_type.as_str() {
        "image/jpeg" => "jpg",
        "image/png" => "png",
        "image/webp" => "webp",
        other => {
            return Err(RpcError::internal(format!(
                "xAI made an image of an unknown format, {other}."
            )));
        }
    };
    let path = format!("{}.{extension}", request.path);
    matara
        .write_file(&request.workbench_id, &path, &image.url)
        .await?;
    Ok(GeneratedImage {
        path,
        media_type: image.mime_type,
        warnings: Vec::new(),
    })
}
