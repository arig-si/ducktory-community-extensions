use std::collections::BTreeMap;

use base64::{Engine, engine::general_purpose::STANDARD};
use ducktory_extension_sdk::{
    Answer, Decide, DecisionProvider, Decisions, Matara, Question, QuestionKind, RpcError,
};
use imagesize::ImageType;
use uuid::Uuid;

use crate::jev::{self, Image, ImageFormat, Jev};

const PROVIDER: &str = "jev";
const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_REQUEST_BYTES: usize = 32 * 1024 * 1024;
const SIDES: std::ops::RangeInclusive<usize> = 280..=1568;
const MAX_OPTIONS: usize = 255;
const MAX_LEVELS: usize = 10;

pub(crate) fn providers() -> Vec<DecisionProvider> {
    vec![DecisionProvider {
        name: PROVIDER.into(),
        images: true,
        video: false,
    }]
}

pub(crate) async fn decide(
    jev: &Jev,
    key: &str,
    matara: &Matara,
    decide: Decide,
) -> Result<Decisions, RpcError> {
    if decide.provider != PROVIDER {
        return Err(RpcError::invalid_params(format!(
            "There is no decision provider {}.",
            decide.provider
        )));
    }
    let mut answers = BTreeMap::new();
    let mut questions = BTreeMap::new();
    for (id, question) in decide.questions {
        match beyond_jev(&question.kind) {
            Some(refused) => {
                answers.insert(id, Answer::Refused { refused });
            }
            None => {
                questions.insert(id, question);
            }
        }
    }
    if questions.is_empty() {
        return Ok(Decisions { answers });
    }

    let mut pictures = Pictures::new(matara, &decide.workbench_id);
    let state = pictures.written_into(decide.state, &decide.files).await?;
    let mut asked = BTreeMap::new();
    for (id, question) in &questions {
        let Question {
            instructions,
            files,
            kind,
        } = question;
        let instructions = pictures.written_into(instructions.clone(), files).await?;
        let question = match kind.clone() {
            QuestionKind::Noul => jev::Question::Noul { instructions },
            QuestionKind::Choice { criteria } => jev::Question::Choice {
                instructions,
                criteria,
            },
            QuestionKind::Score { criteria } => jev::Question::Score {
                instructions,
                criteria,
            },
        };
        asked.insert(id.clone(), question);
    }

    let request = jev::Request {
        state,
        questions: asked,
        paths: pictures.paths(),
        images: pictures.images,
    };
    let mut answered = jev.ask(key, &request).await?.answers;
    for (id, question) in questions {
        let answer = answered
            .remove(&id)
            .and_then(|answer| translated(answer, question.kind))
            .unwrap_or_else(|| Answer::Refused {
                refused: "Jev gave no answer to this question.".into(),
            });
        answers.insert(id, answer);
    }
    Ok(Decisions { answers })
}

fn beyond_jev(kind: &QuestionKind) -> Option<String> {
    match kind {
        QuestionKind::Choice { criteria } if !(1..=MAX_OPTIONS).contains(&criteria.len()) => {
            Some(format!(
                "Jev takes 1 to {MAX_OPTIONS} options, not {}.",
                criteria.len()
            ))
        }
        QuestionKind::Score { criteria } if !(1..=MAX_LEVELS).contains(&criteria.len()) => {
            Some(format!(
                "Jev takes 1 to {MAX_LEVELS} levels, not {}.",
                criteria.len()
            ))
        }
        QuestionKind::Score { criteria } => criteria
            .iter()
            .enumerate()
            .find(|(index, level)| criteria[..*index].contains(level))
            .map(|(_, level)| format!("Two levels are both \"{level}\".")),
        _ => None,
    }
}

fn translated(answer: jev::Answer, asked: QuestionKind) -> Option<Answer> {
    match (answer, asked) {
        (jev::Answer::Noul { noul }, QuestionKind::Noul) => Some(Answer::Noul { noul }),
        (
            jev::Answer::Choice {
                choice,
                confidence,
                probabilities,
            },
            QuestionKind::Choice { .. },
        ) => Some(Answer::Choice {
            choice,
            confidence,
            probabilities,
        }),
        (
            jev::Answer::Score {
                score,
                confidence,
                probabilities,
            },
            QuestionKind::Score { criteria },
        ) => {
            let level = |index: &str| criteria.get(index.parse::<usize>().ok()?).cloned();
            Some(Answer::Score {
                score: criteria.get(score.round() as usize)?.clone(),
                confidence,
                probabilities: probabilities
                    .into_iter()
                    .map(|(index, probability)| Some((level(&index)?, probability)))
                    .collect::<Option<_>>()?,
            })
        }
        _ => None,
    }
}

struct Pictures<'a> {
    matara: &'a Matara,
    workbench_id: &'a str,
    assets: BTreeMap<String, String>,
    images: BTreeMap<String, Image>,
    bytes: usize,
}

impl<'a> Pictures<'a> {
    fn new(matara: &'a Matara, workbench_id: &'a str) -> Self {
        Self {
            matara,
            workbench_id,
            assets: BTreeMap::new(),
            images: BTreeMap::new(),
            bytes: 0,
        }
    }

    async fn written_into(
        &mut self,
        mut text: String,
        files: &[String],
    ) -> Result<String, RpcError> {
        for path in files {
            let asset = match self.assets.get(path) {
                Some(asset) => asset.clone(),
                None => self.read(path).await?,
            };
            text.push_str(&format!("\n{path}: {asset}"));
        }
        Ok(text)
    }

    async fn read(&mut self, path: &str) -> Result<String, RpcError> {
        let data_base64 = self
            .matara
            .read_data(self.workbench_id, path, MAX_FILE_BYTES)
            .await?;
        let format = format(path, &data_base64)?;
        self.bytes += data_base64.len();
        if self.bytes > MAX_REQUEST_BYTES {
            return Err(RpcError::invalid_params(format!(
                "{path} makes the pictures too large together: Jev takes a request of at most 32 MiB."
            )));
        }
        let asset = Uuid::new_v4().to_string();
        self.assets.insert(path.to_owned(), asset.clone());
        self.images.insert(
            asset.clone(),
            Image {
                format,
                data_base64,
            },
        );
        Ok(asset)
    }

    fn paths(&self) -> BTreeMap<String, String> {
        self.assets
            .iter()
            .map(|(path, asset)| (asset.clone(), path.clone()))
            .collect()
    }
}

fn format(path: &str, data_base64: &str) -> Result<ImageFormat, RpcError> {
    let refused = |reason: &str| RpcError::invalid_params(format!("{path} {reason}"));
    let unfit = || refused("is not a PNG or JPEG picture, which is all Jev takes.");
    let data = STANDARD.decode(data_base64).map_err(|_| unfit())?;
    let format = match imagesize::image_type(&data) {
        Ok(ImageType::Png) if animated(&data) => {
            return Err(refused("is an animated PNG, which Jev does not take."));
        }
        Ok(ImageType::Png) => ImageFormat::Png,
        Ok(ImageType::Jpeg) => ImageFormat::Jpg,
        _ => return Err(unfit()),
    };
    let size = imagesize::blob_size(&data).map_err(|_| unfit())?;
    if !SIDES.contains(&size.width) || !SIDES.contains(&size.height) {
        return Err(refused(&format!(
            "is {} by {} pixels, and Jev takes {} to {} a side.",
            size.width,
            size.height,
            SIDES.start(),
            SIDES.end()
        )));
    }
    Ok(format)
}

fn animated(png: &[u8]) -> bool {
    let mut chunks = png.get(8..).unwrap_or_default();
    while let Some((header, rest)) = chunks.split_first_chunk::<8>() {
        let [a, b, c, d, kind @ ..] = *header;
        match &kind {
            b"acTL" => return true,
            b"IDAT" => return false,
            _ => {}
        }
        let length = u32::from_be_bytes([a, b, c, d]) as usize;
        chunks = rest.get(length.saturating_add(4)..).unwrap_or_default();
    }
    false
}

#[cfg(test)]
mod tests;
