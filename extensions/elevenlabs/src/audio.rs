use base64::{Engine, prelude::BASE64_STANDARD};
use ducktory_extension_sdk::{
    GeneratedMedia, HttpResult, Matara, MediaFile, MediaKind, MediaModel, MediaModelDetails,
    MediaRequest, RpcError,
};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::elevenlabs::{ElevenLabs, Voice};

/// What a model makes. Each has its own endpoint and input at ElevenLabs.
#[derive(Clone, Copy)]
enum Makes {
    Speech,
    Dialogue,
    Sound,
    Music,
}

struct Model {
    name: &'static str,
    /// ElevenLabs's name for the model.
    id: &'static str,
    makes: Makes,
    description: &'static str,
}

/// The best first of each kind of audio. Without the models ElevenLabs is removing.
const MODELS: [Model; 10] = [
    Model {
        name: "eleven_v4",
        id: "eleven_v4",
        makes: Makes::Speech,
        description: "Text to speech (TTS) in one voice: voiceover, narration, audiobooks and characters. ElevenLabs's most emotive, high-quality model, in 90+ languages. Directions such as [whispers] in the text shape the delivery.",
    },
    Model {
        name: "eleven_v4_turbo",
        id: "eleven_v4_turbo",
        makes: Makes::Speech,
        description: "Text to speech (TTS) in one voice, expressive and fast: voiceover and narration when speed matters, in 90+ languages.",
    },
    Model {
        name: "eleven_v3",
        id: "eleven_v3",
        makes: Makes::Speech,
        description: "Text to speech (TTS) in one voice, with dramatic delivery: voiceover, narration and characters, in 70+ languages. The generation before v4.",
    },
    Model {
        name: "eleven_multilingual_v2",
        id: "eleven_multilingual_v2",
        makes: Makes::Speech,
        description: "Text to speech (TTS) in one voice, lifelike and the most stable on long texts: narration and audiobooks, in 29 languages.",
    },
    Model {
        name: "eleven_flash_v2_5",
        id: "eleven_flash_v2_5",
        makes: Makes::Speech,
        description: "Text to speech (TTS) in one voice, fast and cheap, at half the price per character: drafts and large amounts of text, in 32 languages.",
    },
    Model {
        name: "eleven_v4/text-to-dialogue",
        id: "eleven_v4",
        makes: Makes::Dialogue,
        description: "Dialogue: a conversation between several voices or speakers in one recording, such as a podcast or a scene, from text, in 90+ languages. ElevenLabs recommends it for dialogue.",
    },
    Model {
        name: "eleven_v3/text-to-dialogue",
        id: "eleven_v3",
        makes: Makes::Dialogue,
        description: "Dialogue: a conversation between several voices or speakers in one recording, such as a podcast or a scene, from text, in 70+ languages. The generation before v4.",
    },
    Model {
        name: "eleven_text_to_sound_v3",
        id: "eleven_text_to_sound_v3",
        makes: Makes::Sound,
        description: "Sound effects (SFX), ambience and background noise from a description, such as footsteps, rain or an explosion. Up to 30 seconds, also as a seamless loop.",
    },
    Model {
        name: "music_v2_5",
        id: "music_v2_5",
        makes: Makes::Music,
        description: "Music: songs with vocals and lyrics, instrumentals, soundtracks, background music and jingles, up to 10 minutes, from a prompt or a composition plan. ElevenLabs's most advanced music model.",
    },
    Model {
        name: "music_v2",
        id: "music_v2",
        makes: Makes::Music,
        description: "Music: songs with vocals and lyrics, instrumentals, soundtracks, background music and jingles, up to 10 minutes, from a prompt or a composition plan. The generation before v2.5.",
    },
];

/// Inputs that ElevenLabs takes in the address. The others go in the body.
const IN_QUERY: [&str; 2] = ["output_format", "enable_logging"];

impl Makes {
    /// The request of ElevenLabs's OpenAPI document with its query and path parameters, without
    /// `model_id`, `null` for a left-out value, what is deprecated and what these models ignore.
    fn input_schema(self) -> Value {
        let schema = match self {
            Self::Speech => include_str!("audio/speech.json"),
            Self::Dialogue => include_str!("audio/dialogue.json"),
            Self::Sound => include_str!("audio/sound.json"),
            Self::Music => include_str!("audio/music.json"),
        };
        serde_json::from_str(schema).expect("the input schema is JSON")
    }

    fn returns(self) -> &'static str {
        match self {
            Self::Speech | Self::Dialogue => {
                "One audio file in `output_format`. `data` is what ElevenLabs says about it: `request_id`, which `previous_request_ids` and `next_request_ids` of another input take, and `character_cost`, the credits it charged."
            }
            Self::Sound => {
                "One audio file in `output_format`. `data` is what ElevenLabs says about it, such as `character_cost`, the credits it charged."
            }
            Self::Music => {
                "One audio file in `output_format`, after up to several minutes. `data` is what ElevenLabs says about it, such as `song_id`, which a later `composition_plan` takes when this input has `store_for_inpainting`."
            }
        }
    }

    fn file_name(self) -> &'static str {
        match self {
            Self::Speech => "speech",
            Self::Dialogue => "dialogue",
            Self::Sound => "sound",
            Self::Music => "music",
        }
    }
}

pub(crate) fn models(kind: Option<MediaKind>) -> Vec<MediaModel> {
    if kind.is_some_and(|kind| kind != MediaKind::Audio) {
        return Vec::new();
    }
    MODELS
        .iter()
        .map(|model| MediaModel {
            name: model.name.into(),
            kind: MediaKind::Audio,
            description: model.description.into(),
        })
        .collect()
}

fn model(name: &str) -> Result<&'static Model, RpcError> {
    const { &MODELS }
        .iter()
        .find(|model| model.name == name)
        .ok_or_else(|| RpcError::invalid_params(format!("ElevenLabs has no media model {name}.")))
}

/// The model's input. An agent cannot look up the ids that ElevenLabs knows voices and effects by,
/// so the descriptions of those fields list them as they are now.
pub(crate) async fn details(
    elevenlabs: &ElevenLabs,
    key: &str,
    name: &str,
) -> Result<MediaModelDetails, RpcError> {
    let makes = model(name)?.makes;
    let mut schema = makes.input_schema();
    let voice = match makes {
        Makes::Speech => Some("/properties/voice_id"),
        Makes::Dialogue => Some("/properties/inputs/items/properties/voice_id"),
        Makes::Sound | Makes::Music => None,
    };
    if let Some(voice) = voice {
        let (voices, effects) = tokio::join!(elevenlabs.voices(key), elevenlabs.audio_effects(key));
        let voices = voices.map(|voices| voices.iter().map(voice_line).collect());
        describe(&mut schema, voice, "The account's voices", voices);
        for (field, list) in [
            ("filter_preset_id", "filter_presets"),
            ("environment_id", "environments"),
            ("background_noise_id", "background_noises"),
        ] {
            let field_path = format!("/properties/audio_effects/properties/{field}");
            let effects = effects
                .clone()
                .map(|effects| effect_lines(&effects[list], field));
            describe(&mut schema, &field_path, "The ids", effects);
        }
    }
    Ok(MediaModelDetails {
        input_schema: schema,
        returns: makes.returns().into(),
    })
}

/// A key may not be allowed to list them. The model works all the same, with an id from elsewhere.
fn describe(schema: &mut Value, field: &str, title: &str, lines: HttpResult<Vec<String>>) {
    let list = match lines {
        Ok(lines) => format!("{title}:\n{}", lines.join("\n")),
        Err(failure) => format!("{title} could not be listed. {}", failure.1),
    };
    let description = &mut schema.pointer_mut(field).expect("a field of the schema")["description"];
    *description = json!(format!(
        "{} {list}",
        description.as_str().unwrap_or_default()
    ));
}

fn voice_line(voice: &Voice) -> String {
    let labels = voice.labels.values().filter_map(Value::as_str);
    let about: Vec<_> = [voice.category.as_str()]
        .into_iter()
        .chain(labels)
        .collect();
    format!(
        "- {}: {} ({})",
        voice.voice_id,
        voice.name,
        about.join(", ")
    )
}

fn effect_lines(effects: &Value, id: &str) -> Vec<String> {
    let line = |effect: &Value| {
        let about = effect["description"].as_str().or(effect["name"].as_str())?;
        Some(format!("- {}: {about}", effect[id].as_str()?))
    };
    let effects = effects.as_array().into_iter().flatten();
    effects.filter_map(line).collect()
}

pub(crate) async fn generate(
    elevenlabs: &ElevenLabs,
    key: &str,
    matara: &Matara,
    request: MediaRequest,
) -> Result<GeneratedMedia, RpcError> {
    let model = model(&request.model)?;
    let mut body = request.input;
    body["model_id"] = json!(model.id);
    let mut take = |field: &str| body.as_object_mut().and_then(|body| body.remove(field));
    let query: Vec<_> = IN_QUERY
        .into_iter()
        .filter_map(|field| Some((field, take(field)?)))
        .collect();
    let voice = match model.makes {
        Makes::Speech => take("voice_id"),
        _ => None,
    };
    let path = match model.makes {
        Makes::Speech => {
            let voice = voice.as_ref().and_then(Value::as_str).unwrap_or_default();
            vec!["v1", "text-to-speech", voice]
        }
        Makes::Dialogue => vec!["v1", "text-to-dialogue"],
        Makes::Sound => vec!["v1", "sound-generation"],
        Makes::Music => vec!["v1", "music"],
    };

    let audio = elevenlabs.generate(key, &path, &query, &body).await?;
    if audio.bytes.is_empty() {
        return Err(RpcError::internal("ElevenLabs answered without audio."));
    }
    let (extension, media_type) = file_type(&query);
    // The agent may name the same folder again.
    let id = Uuid::new_v4().simple().to_string();
    let name = model.makes.file_name();
    let path = format!("{}/{name}-{}.{extension}", request.folder, &id[..8]);
    matara
        .write_data(
            &request.workbench_id,
            &path,
            &BASE64_STANDARD.encode(audio.bytes),
        )
        .await?;
    Ok(GeneratedMedia {
        files: vec![MediaFile {
            path,
            media_type: media_type.into(),
        }],
        data: audio.data,
    })
}

/// ElevenLabs names a format codec first, as in `mp3_44100_128`, and makes MP3 when none is named.
fn file_type(query: &[(&str, Value)]) -> (&'static str, &'static str) {
    let codec = query
        .iter()
        .find(|(field, _)| *field == "output_format")
        .and_then(|(_, format)| format.as_str()?.split('_').next());
    match codec {
        Some("wav") => ("wav", "audio/wav"),
        Some("opus") => ("opus", "audio/ogg"),
        Some("pcm") => ("pcm", "audio/pcm"),
        Some("ulaw") => ("ulaw", "audio/basic"),
        Some("alaw") => ("alaw", "audio/PCMA"),
        _ => ("mp3", "audio/mpeg"),
    }
}

#[cfg(test)]
mod tests;
