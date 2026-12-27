use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// One entry of the answer to `decisionProvider/list`.
#[derive(Clone, Debug, Serialize)]
pub struct DecisionProvider {
    /// A plain name, such as `jev`. Agents choose a provider by it.
    pub name: String,
    /// Whether it judges image files.
    pub images: bool,
    /// Whether it judges video files.
    pub video: bool,
}

/// The answer to `decisionProvider/list`.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct DecisionProviders {
    pub providers: Vec<DecisionProvider>,
}

/// The params of `decision/decide`.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Decide {
    pub workbench_id: String,
    /// What every question is about.
    pub state: String,
    /// Paths in the Workbench of the files every question is about. Read one with
    /// [`crate::Matara::read_data`].
    #[serde(default)]
    pub files: Vec<String>,
    /// The questions by the ids the agent gave them.
    pub questions: BTreeMap<String, Question>,
    /// The name of one of the Extension's own providers.
    pub provider: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Question {
    pub instructions: String,
    /// Paths in the Workbench of the files only this question is about.
    #[serde(default)]
    pub files: Vec<String>,
    #[serde(flatten)]
    pub kind: QuestionKind,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum QuestionKind {
    /// Yes or no.
    Noul,
    /// One of the options in `criteria`, each with what it means.
    Choice { criteria: BTreeMap<String, String> },
    /// One of the levels in `criteria`, from the lowest to the highest.
    Score { criteria: Vec<String> },
}

/// The answer to `decision/decide`: one answer under the id of each question.
#[derive(Clone, Debug, Serialize)]
pub struct Decisions {
    pub answers: BTreeMap<String, Answer>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(untagged)]
pub enum Answer {
    Noul {
        /// How likely the answer is yes, from 0 to 1.
        noul: f64,
    },
    Choice {
        choice: String,
        confidence: f64,
        probabilities: BTreeMap<String, f64>,
    },
    Score {
        score: String,
        confidence: f64,
        probabilities: BTreeMap<String, f64>,
    },
    Refused {
        /// Why the provider gave no answer to this question.
        refused: String,
    },
}
