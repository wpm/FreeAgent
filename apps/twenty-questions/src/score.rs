//! Scoring a finished game from its JSONL log: how the prompts did.
//!
//! - whether the players won, and in how many questions;
//! - talk-over: questions put to the host less than [`TALK_OVER`] apart,
//!   and how many drafts were reconsidered because someone spoke first;
//! - wasted questions: repeats of earlier questions;
//! - with a file of hand marks, the host's classifications that disagree
//!   with them, which is the host eval.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::io::BufRead;
use std::time::{Duration, SystemTime};

use anyhow::Context as _;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::classify::{Answer, Classification, Kind};
use crate::words;

/// Questions to the host closer together than this talked over each
/// other.
pub const TALK_OVER: Duration = Duration::from_secs(5);

/// How a game ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// The players named the object.
    Won,
    /// The players used every question.
    Lost,
    /// The time limit passed.
    TimeUp,
    /// The log ends without the game ending: it was stopped, or failed.
    Unfinished,
}

/// A person's verdict on one message, for checking the host: any field
/// given must match the host's classification.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mark {
    /// Whether it put a question or guess to the host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub addressed_to_host: Option<bool>,
    /// What it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<Kind>,
    /// The truthful answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<Answer>,
}

/// Hand marks, by message id, as a YAML map:
///
/// ```yaml
/// bob/4: { addressed_to_host: false, kind: chatter }
/// alice/7: { answer: "no" }
/// ```
pub type Marks = BTreeMap<String, Mark>;

/// Where the host and a person's mark disagree on one message.
#[derive(Clone, Debug, PartialEq)]
pub struct Disagreement {
    /// The message's id.
    pub message: String,
    /// What it said.
    pub text: String,
    /// What the person marked.
    pub mark: Mark,
    /// What the host said, or `None` if it never classified the message.
    pub host: Option<Classification>,
}

/// A game's scores.
#[derive(Clone, Debug, PartialEq)]
pub struct Score {
    /// How it ended.
    pub outcome: Outcome,
    /// How many questions were put, guesses included.
    pub questions: u32,
    /// Pairs of questions to the host less than [`TALK_OVER`] apart.
    pub talked_over: u32,
    /// Drafts thrown away because messages arrived while they were made.
    pub reconsidered: u32,
    /// Questions to the host that repeat an earlier one, by message id.
    pub repeats: Vec<String>,
    /// Disagreements with the marks, when marks were given.
    pub disagreements: Option<Vec<Disagreement>>,
}

/// One message as the log shows it.
struct Said {
    time: SystemTime,
    text: String,
}

/// Scores the game logged in `log`, checking the host against `marks` when
/// given.
///
/// # Errors
///
/// When the log cannot be read, or a line is not JSON.
pub fn score(log: impl BufRead, marks: Option<&Marks>) -> anyhow::Result<Score> {
    let mut said: HashMap<String, Said> = HashMap::new();
    let mut classified: BTreeMap<String, Classification> = BTreeMap::new();
    let mut to_host: Vec<String> = Vec::new();
    let mut outcome = Outcome::Unfinished;
    let mut questions = 0;
    let mut reconsidered = 0;
    for (i, line) in log.lines().enumerate() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let event: Value =
            serde_json::from_str(&line).with_context(|| format!("line {} is not JSON", i + 1))?;
        match event["event"].as_str() {
            Some("send") => {
                let message = &event["message"];
                let time = event["time"]
                    .as_str()
                    .and_then(|t| humantime::parse_rfc3339(t).ok())
                    .unwrap_or(SystemTime::UNIX_EPOCH);
                let text = match &message["payload"] {
                    Value::String(text) => text.clone(),
                    other => other.to_string(),
                };
                if let Some(id) = message["id"].as_str() {
                    said.insert(id.to_owned(), Said { time, text });
                }
            }
            Some("log") => {
                let data = &event["data"];
                if data.get("reconsider").is_some() {
                    reconsidered += 1;
                }
                if let Some(c) = data.get("classification")
                    && let Ok(c) = serde_json::from_value::<Classification>(c.clone())
                {
                    if c.addressed_to_host && c.kind != Kind::Chatter {
                        to_host.push(c.message.clone());
                    }
                    classified.insert(c.message.clone(), c);
                }
                if let Some(ended) = data.get("outcome") {
                    outcome = serde_json::from_value(ended.clone()).unwrap_or(Outcome::Unfinished);
                }
                if let Some(n) = data
                    .get("questions")
                    .or_else(|| data.get("question"))
                    .and_then(Value::as_u64)
                {
                    questions = u32::try_from(n).unwrap_or(u32::MAX);
                }
            }
            _ => {}
        }
    }

    let times: Vec<SystemTime> = to_host
        .iter()
        .filter_map(|id| said.get(id).map(|s| s.time))
        .collect();
    let talked_over = times
        .windows(2)
        .filter(|pair| pair[1].duration_since(pair[0]).unwrap_or_default() < TALK_OVER)
        .count();

    let mut asked: Vec<Vec<String>> = Vec::new();
    let mut repeats = Vec::new();
    for id in &to_host {
        let Some(s) = said.get(id) else { continue };
        let question = question_words(&s.text);
        if asked.contains(&question) {
            repeats.push(id.clone());
        } else {
            asked.push(question);
        }
    }

    let disagreements = marks.map(|marks| {
        marks
            .iter()
            .filter_map(|(id, mark)| {
                let host = classified.get(id);
                let agrees = host.is_some_and(|c| {
                    mark.addressed_to_host
                        .is_none_or(|a| a == c.addressed_to_host)
                        && mark.kind.is_none_or(|k| k == c.kind)
                        && mark.answer.is_none_or(|a| Some(a) == c.answer)
                });
                (!agrees).then(|| Disagreement {
                    message: id.clone(),
                    text: said.get(id).map(|s| s.text.clone()).unwrap_or_default(),
                    mark: mark.clone(),
                    host: host.cloned(),
                })
            })
            .collect()
    });

    Ok(Score {
        outcome,
        questions,
        talked_over: u32::try_from(talked_over).unwrap_or(u32::MAX),
        reconsidered,
        repeats,
        disagreements,
    })
}

/// A question's words as repeats are compared: without addressing the
/// host or the filler that opens most questions.
fn question_words(text: &str) -> Vec<String> {
    words::words(text)
        .into_iter()
        .filter(|w| {
            !matches!(
                w.as_str(),
                "host" | "is" | "it" | "does" | "do" | "can" | "would" | "you"
            )
        })
        .collect()
}

impl fmt::Display for Score {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let outcome = match self.outcome {
            Outcome::Won => format!("won in {} questions", self.questions),
            Outcome::Lost => format!("lost: all {} questions used", self.questions),
            Outcome::TimeUp => format!("lost: time up after {} questions", self.questions),
            Outcome::Unfinished => format!("unfinished after {} questions", self.questions),
        };
        writeln!(f, "Outcome:       {outcome}")?;
        writeln!(
            f,
            "Talk-over:     {} questions to the host less than {}s apart; {} drafts reconsidered",
            self.talked_over,
            TALK_OVER.as_secs(),
            self.reconsidered
        )?;
        write!(
            f,
            "Wasted:        {} repeated questions",
            self.repeats.len()
        )?;
        if !self.repeats.is_empty() {
            write!(f, " ({})", self.repeats.join(", "))?;
        }
        writeln!(f)?;
        if let Some(disagreements) = &self.disagreements {
            writeln!(
                f,
                "Host eval:     {} disagreements with the marks",
                disagreements.len()
            )?;
            for d in disagreements {
                let host = match &d.host {
                    Some(c) => serde_json::to_string(&Mark {
                        addressed_to_host: Some(c.addressed_to_host),
                        kind: Some(c.kind),
                        answer: c.answer,
                    })
                    .unwrap_or_default(),
                    None => "never classified".into(),
                };
                let mark = serde_json::to_string(&d.mark).unwrap_or_default();
                writeln!(
                    f,
                    "  {} {:?}: marked {mark}, host said {host}",
                    d.message, d.text
                )?;
            }
        }
        Ok(())
    }
}
