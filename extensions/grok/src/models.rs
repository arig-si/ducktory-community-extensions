use ducktory_extension_sdk::{MediaKind, MediaModel, MediaModelDetails};
use serde_json::{Value, json};

/// A media model as an agent sees it. xAI edits and extends videos with bodies of their own,
/// so each of those is an entry of its own, named after its endpoint.
pub(crate) struct Model {
    pub name: &'static str,
    /// xAI's name for the model.
    pub model: &'static str,
    pub kind: MediaKind,
    pub endpoint: &'static str,
    description: &'static str,
    input: fn() -> Value,
}

const MODELS: [Model; 7] = [
    Model {
        name: "grok-imagine-image-2.0",
        model: "grok-imagine-image-2.0",
        kind: MediaKind::Image,
        endpoint: "images/generations",
        description: "xAI's best image model. Makes images from a prompt, or edits and combines up to five input images.",
        input: image_2,
    },
    Model {
        name: "grok-imagine-image",
        model: "grok-imagine-image",
        kind: MediaKind::Image,
        endpoint: "images/generations",
        description: "xAI's cheapest image model. Makes images from a prompt, or edits and combines input images.",
        input: image,
    },
    Model {
        name: "grok-imagine-video-1.5",
        model: "grok-imagine-video-1.5",
        kind: MediaKind::Video,
        endpoint: "videos/generations",
        description: "xAI's best video model, up to 15 seconds at 1080p with sound and lip-synced speech. Starts from a prompt, a first frame, a last frame, keyframes, reference images or preset voices.",
        input: video_1_5,
    },
    Model {
        name: "grok-imagine-video-1.5-lite",
        model: "grok-imagine-video-1.5-lite",
        kind: MediaKind::Video,
        endpoint: "videos/generations",
        description: "xAI's cheapest video model, up to 15 seconds with sound and lip-synced speech. For simple videos from a prompt or a first frame.",
        input: video_1_5_lite,
    },
    Model {
        name: "grok-imagine-video",
        model: "grok-imagine-video",
        kind: MediaKind::Video,
        endpoint: "videos/generations",
        description: "xAI's earlier video model, up to 720p with sound. Starts from a prompt, a first frame or reference images.",
        input: video,
    },
    Model {
        name: "grok-imagine-video/edits",
        model: "grok-imagine-video",
        kind: MediaKind::Video,
        endpoint: "videos/edits",
        description: "Changes what a prompt says in an existing video of up to 8.7 seconds and keeps the rest.",
        input: video_edit,
    },
    Model {
        name: "grok-imagine-video/extensions",
        model: "grok-imagine-video",
        kind: MediaKind::Video,
        endpoint: "videos/extensions",
        description: "Continues an existing video of 2 to 15 seconds from its last frame, by 2 to 10 seconds.",
        input: video_extension,
    },
];

impl Model {
    pub fn named(name: &str) -> Option<&'static Self> {
        const { &MODELS }.iter().find(|model| model.name == name)
    }

    pub fn details(&self) -> MediaModelDetails {
        let returns = match self.kind {
            MediaKind::Image => {
                "The images, usually JPEG, `n` of them. `data` is xAI's answer: under `data` the address of each image, and in `usage` the cost, where 10,000,000,000 ticks are one US dollar. An address works for a short time, and another input can take it as a `url`."
            }
            _ => {
                "One MP4 video, after up to several minutes. `data` is xAI's answer: under `video` its address and duration, and in `usage` the cost, where 10,000,000,000 ticks are one US dollar. The address works for a short time, and another input can take it as a `url`."
            }
        };
        MediaModelDetails {
            input_schema: (self.input)(),
            returns: returns.into(),
        }
    }
}

pub(crate) fn list(kind: Option<MediaKind>) -> Vec<MediaModel> {
    MODELS
        .iter()
        .filter(|model| kind.is_none_or(|kind| kind == model.kind))
        .map(|model| MediaModel {
            name: model.name.into(),
            kind: model.kind,
            description: model.description.into(),
        })
        .collect()
}

fn image() -> Value {
    let ratios = [
        "auto", "1:1", "3:4", "4:3", "9:16", "16:9", "2:3", "3:2", "9:19.5", "19.5:9", "9:20",
        "20:9", "1:2", "2:1",
    ];
    object(
        &["prompt"],
        json!({
            "prompt": {
                "type": "string",
                "description": "What to make, or what to change in the input images. With `images`, call them <IMAGE_0>, <IMAGE_1> and so on.",
            },
            "image": file("The image to edit. Not together with `images`.", IMAGE_FORMATS),
            "images": {
                "type": "array",
                "items": file("An input image.", IMAGE_FORMATS),
                "minItems": 1,
                "maxItems": 5,
                "description": "Several images to edit or combine. Not together with `image`.",
            },
            "aspect_ratio": {
                "type": "string",
                "enum": ratios,
                "description": "Default `auto`, the best one for the prompt. With `images` the default is that of the first. Leave it out with `image`, whose own is kept.",
            },
            "resolution": {"type": "string", "enum": ["1k", "2k"], "default": "1k"},
            "n": {
                "type": "integer", "minimum": 1, "maximum": 10, "default": 1,
                "description": "How many images to make. Each one is charged.",
            },
            "storage_options": storage_options(),
            "user": user(),
        }),
    )
}

fn image_2() -> Value {
    let mut schema = image();
    let properties = &mut schema["properties"];
    properties["quality"] = json!({
        "type": "string",
        "enum": ["auto", "low", "medium"],
        "default": "auto",
        "description": "`medium` costs more than `low`. `auto` is currently `low` for a new image and `medium` for an edit.",
    });
    let ratios = properties["aspect_ratio"]["enum"].as_array_mut();
    ratios
        .expect("aspect ratios")
        .extend([json!("21:9"), json!("5:2")]);
    schema
}

fn video_1_5_lite() -> Value {
    object(
        &[],
        json!({
            "prompt": {
                "type": "string",
                "description": "What happens in the video, including camera, light and sound. Required unless an image is given.",
            },
            "image": file(
                "The first frame. The video takes its aspect ratio.",
                IMAGE_FORMATS,
            ),
            "duration": {
                "type": "integer", "minimum": 1, "maximum": 15, "default": 8,
                "description": "Seconds. Each second is charged.",
            },
            "aspect_ratio": {
                "type": "string",
                "enum": ["1:1", "16:9", "9:16", "4:3", "3:4", "3:2", "2:3", "21:9", "5:2"],
                "default": "16:9",
                "description": "Ignored when only `image` is given.",
            },
            "resolution": {
                "type": "string", "enum": ["480p", "720p", "1080p"], "default": "480p",
            },
            "generate_audio": {
                "type": "boolean", "default": true,
                "description": "`false` makes a silent video.",
            },
            "storage_options": storage_options(),
            "user": user(),
        }),
    )
}

fn video() -> Value {
    let mut schema = video_1_5_lite();
    let properties = &mut schema["properties"];
    properties["resolution"]["enum"] = json!(["480p", "720p"]);
    properties["duration"]["description"] =
        json!("Seconds, at most 10 with `reference_images`. Each second is charged.");
    properties["reference_images"] = reference_images(7, "Not together with `image`.");
    schema
}

fn video_1_5() -> Value {
    let mut schema = video_1_5_lite();
    let properties = &mut schema["properties"];
    properties["resolution"]["description"] =
        json!("At most `720p` with references, `last_frame` or `keyframes`.");
    properties["reference_images"] = reference_images(
        14,
        "With `image`, that one is <IMAGE_0> and these start at <IMAGE_1>.",
    );
    properties["reference_audios"] = json!({
        "type": "array",
        "maxItems": 3,
        "description": "Voices for the speakers. The prompt calls them <AUDIO_0>, <AUDIO_1> and <AUDIO_2>.",
        "items": {
            "type": "object",
            "properties": {
                "voice_id": {"type": "string", "description": "A preset voice of xAI, such as `eve` or `ara`."},
                "url": {
                    "type": "string",
                    "description": "An audio clip of at most 15 seconds, as a public address or a data URL. xAI takes these from selected partners only.",
                },
            },
            "minProperties": 1,
            "maxProperties": 1,
            "additionalProperties": false,
        },
    });
    properties["last_frame"] = file(
        "The last frame. The same image as `image` makes a loop.",
        IMAGE_FORMATS,
    );
    properties["keyframes"] = json!({
        "type": "array",
        "maxItems": 4,
        "description": "Images the video passes through at given times, at least a third of a second apart.",
        "items": {
            "type": "object",
            "required": ["image", "timestamp_s"],
            "properties": {
                "image": file("The frame.", IMAGE_FORMATS),
                "timestamp_s": {
                    "type": "number", "exclusiveMinimum": 0,
                    "description": "Seconds from the start, less than `duration`.",
                },
            },
            "additionalProperties": false,
        },
    });
    schema
}

fn video_edit() -> Value {
    object(
        &["prompt", "video"],
        json!({
            "prompt": {
                "type": "string",
                "description": "What to change, and what must stay the same.",
            },
            "video": file(
                "The video to edit, up to 8.7 seconds. The result keeps its duration, aspect ratio and resolution, up to 720p.",
                VIDEO_FORMATS,
            ),
            "storage_options": storage_options(),
            "user": user(),
        }),
    )
}

fn video_extension() -> Value {
    object(
        &["prompt", "video"],
        json!({
            "prompt": {"type": "string", "description": "What happens next."},
            "video": file(
                "The video to continue, 2 to 15 seconds. The result starts with it and keeps its aspect ratio and resolution, up to 720p.",
                VIDEO_FORMATS,
            ),
            "duration": {
                "type": "integer", "minimum": 2, "maximum": 10, "default": 6,
                "description": "Seconds to add.",
            },
            "storage_options": storage_options(),
        }),
    )
}

const IMAGE_FORMATS: &str = "a JPEG, PNG or WebP image";
const VIDEO_FORMATS: &str = "an MP4 video";

fn object(required: &[&str], properties: Value) -> Value {
    json!({
        "type": "object",
        "required": required,
        "properties": properties,
        "additionalProperties": false,
    })
}

fn file(description: &str, formats: &str) -> Value {
    json!({
        "type": "object",
        "description": description,
        "properties": {
            "url": {
                "type": "string",
                "description": format!("The public address of {formats}, or a base64 data URL."),
            },
            "file_id": {
                "type": "string",
                "description": "A file in xAI's file storage, as `storage_options` puts there.",
            },
        },
        "minProperties": 1,
        "maxProperties": 1,
        "additionalProperties": false,
    })
}

fn reference_images(most: u8, note: &str) -> Value {
    json!({
        "type": "array",
        "items": file("A reference image.", IMAGE_FORMATS),
        "maxItems": most,
        "description": format!("People, things or places to show, without fixing a frame. The prompt calls them <IMAGE_0>, <IMAGE_1> and so on. {note}"),
    })
}

fn storage_options() -> Value {
    let lifetime = json!({
        "type": "integer", "minimum": 3600, "maximum": 2592000,
        "description": "Seconds until it expires. It stays when left out.",
    });
    json!({
        "type": "object",
        "description": "Also keeps the result in the signed-in account's file storage at xAI. The answer's `file_output` then has a `file_id` that later inputs can take.",
        "required": ["filename"],
        "properties": {
            "filename": {"type": "string"},
            "expires_after": lifetime,
            "public_url": {
                "description": "Also makes an address that anyone can open.",
                "anyOf": [
                    {"type": "boolean"},
                    {
                        "type": "object",
                        "properties": {"expires_after": lifetime},
                        "additionalProperties": false,
                    },
                ],
            },
        },
        "additionalProperties": false,
    })
}

fn user() -> Value {
    json!({"type": "string", "description": "An identifier of the end user, for xAI's abuse checks."})
}
