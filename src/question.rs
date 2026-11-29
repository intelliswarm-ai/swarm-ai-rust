//! Resolve agent questions through a console, a script, or a custom application.
use crate::llm::{Tool, ToolDefinition};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::collections::VecDeque;
use std::io::{BufRead, Write};
use std::sync::Mutex;
use std::time::SystemTime;

#[derive(Clone, Debug)]
pub struct UserQuestion {
    pub id: u128,
    pub text: String,
    pub options: Vec<String>,
    pub allow_freeform: bool,
    pub asked_at: SystemTime,
}

#[derive(Clone, Debug)]
pub enum AnswerValue {
    Option(String),
    Freeform(String),
}
impl AnswerValue {
    pub fn text(&self) -> &str {
        match self {
            Self::Option(s) | Self::Freeform(s) => s,
        }
    }
}

#[derive(Clone, Debug)]
pub struct UserAnswer {
    pub question_id: u128,
    pub value: AnswerValue,
    pub answered_at: SystemTime,
}
impl UserQuestion {
    pub fn new(text: String, options: Vec<String>, allow_freeform: bool) -> Result<Self, String> {
        if text.trim().is_empty() {
            return Err("question must not be blank".into());
        }
        if options.iter().any(|s| s.trim().is_empty()) {
            return Err("options must not be blank".into());
        }
        Ok(Self {
            id: rand::random(),
            text,
            options,
            allow_freeform,
            asked_at: SystemTime::now(),
        })
    }
    pub fn answer(&self, value: AnswerValue) -> Result<UserAnswer, String> {
        if value.text().trim().is_empty() {
            return Err("answer must not be blank".into());
        }
        match &value {
            AnswerValue::Option(s) if !self.options.contains(s) => {
                return Err("unknown option".into())
            }
            AnswerValue::Freeform(_) if !self.options.is_empty() && !self.allow_freeform => {
                return Err("choose a listed option".into())
            }
            _ => {}
        }
        Ok(UserAnswer {
            question_id: self.id,
            value,
            answered_at: SystemTime::now(),
        })
    }
}

pub trait QuestionResolver: Sync {
    fn ask(&self, question: &UserQuestion) -> Result<UserAnswer, String>;
}

#[derive(Default)]
pub struct ScriptedResolver {
    answers: Mutex<VecDeque<String>>,
}
impl ScriptedResolver {
    pub fn new(answers: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            answers: Mutex::new(answers.into_iter().map(Into::into).collect()),
        }
    }
    pub fn enqueue(&self, answer: String) {
        self.answers.lock().unwrap().push_back(answer);
    }
    pub fn remaining(&self) -> usize {
        self.answers.lock().unwrap().len()
    }
}
impl QuestionResolver for ScriptedResolver {
    fn ask(&self, q: &UserQuestion) -> Result<UserAnswer, String> {
        let answer = self
            .answers
            .lock()
            .unwrap()
            .pop_front()
            .ok_or_else(|| format!("no scripted answer available for: {}", q.text))?;
        let value = match q
            .options
            .iter()
            .find(|o| o.to_lowercase() == answer.to_lowercase())
        {
            Some(option) => AnswerValue::Option(option.clone()),
            None => AnswerValue::Freeform(answer),
        };
        q.answer(value)
    }
}

pub struct ConsoleResolver<R, W>(Mutex<(R, W)>);
impl<R: BufRead + Send, W: Write + Send> ConsoleResolver<R, W> {
    pub fn new(input: R, output: W) -> Self {
        Self(Mutex::new((input, output)))
    }
    fn read_line(input: &mut R, output: &mut W, prompt: &str) -> std::io::Result<String> {
        write!(output, "{prompt}")?;
        output.flush()?;
        let mut line = String::new();
        if input.read_line(&mut line)? == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "input closed without an answer",
            ));
        }
        Ok(line.trim().into())
    }
    fn prompt(&self, q: &UserQuestion) -> std::io::Result<AnswerValue> {
        let mut io = self.0.lock().unwrap();
        let (input, output) = &mut *io;
        writeln!(output, "? {}", q.text)?;
        for (i, opt) in q.options.iter().enumerate() {
            writeln!(output, "  {}) {opt}", i + 1)?;
        }
        if q.allow_freeform && !q.options.is_empty() {
            writeln!(output, "  C) Enter a custom answer")?;
        }
        loop {
            let mut line = Self::read_line(input, output, "> ")?;
            if !q.options.is_empty() && !line.is_empty() && line.bytes().all(|b| b.is_ascii_digit())
            {
                if let Some(option) = line
                    .parse::<usize>()
                    .ok()
                    .and_then(|n| n.checked_sub(1))
                    .and_then(|n| q.options.get(n))
                {
                    return Ok(AnswerValue::Option(option.clone()));
                }
                writeln!(
                    output,
                    "Choose an option between 1 and {}.",
                    q.options.len()
                )?;
                continue;
            }
            if q.options.is_empty() || q.allow_freeform {
                if !q.options.is_empty() && line.eq_ignore_ascii_case("c") {
                    line = Self::read_line(input, output, "freeform> ")?;
                }
                if !line.is_empty() {
                    return Ok(AnswerValue::Freeform(line));
                }
            }
            writeln!(output, "Please enter a valid answer.")?;
        }
    }
}
impl<R: BufRead + Send, W: Write + Send> QuestionResolver for ConsoleResolver<R, W> {
    fn ask(&self, q: &UserQuestion) -> Result<UserAnswer, String> {
        q.answer(self.prompt(q).map_err(|e| e.to_string())?)
    }
}

#[derive(Clone, Debug)]
pub struct QuestionRecord {
    pub question: UserQuestion,
    pub answer: Option<UserAnswer>,
}
pub struct RecordingResolver<R> {
    pub resolver: R,
    records: Mutex<Vec<QuestionRecord>>,
}
impl<R> RecordingResolver<R> {
    pub fn new(resolver: R) -> Self {
        Self {
            resolver,
            records: Mutex::default(),
        }
    }
    pub fn history(&self) -> Vec<QuestionRecord> {
        self.records.lock().unwrap().clone()
    }
}
impl<R: QuestionResolver> QuestionResolver for RecordingResolver<R> {
    fn ask(&self, q: &UserQuestion) -> Result<UserAnswer, String> {
        let index = {
            let mut records = self.records.lock().unwrap();
            records.push(QuestionRecord {
                question: q.clone(),
                answer: None,
            });
            records.len() - 1
        };
        let answer = self.resolver.ask(q)?;
        self.records.lock().unwrap()[index].answer = Some(answer.clone());
        Ok(answer)
    }
}

pub struct AskUserQuestion<'a>(pub &'a dyn QuestionResolver);
impl Tool for AskUserQuestion<'_> {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition{name:"ask_user_question".into(),description:"Ask the user for a decision. Supply options for a choice and allowFreeform to permit a custom answer.".into(),parameters:json!({"type":"object","required":["question"],"properties":{"question":{"type":"string"},"options":{"type":"array","items":{"type":"string"}},"allowFreeform":{"type":"boolean"}}})}
    }
    fn invoke(&self, args: &Map<String, Value>) -> Result<String, String> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Input {
            question: String,
            options: Option<Vec<String>>,
            allow_freeform: Option<bool>,
        }
        let resolve = || {
            let input: Input =
                serde_json::from_value(Value::Object(args.clone())).map_err(|e| e.to_string())?;
            let options = input.options.unwrap_or_default();
            let allow = input.allow_freeform.unwrap_or(options.is_empty());
            let q = UserQuestion::new(input.question, options, allow)?;
            self.0.ask(&q)
        };
        Ok(match resolve() {
            Ok(UserAnswer {
                value: AnswerValue::Option(v),
                ..
            }) => format!("User selected: {v}"),
            Ok(UserAnswer {
                value: AnswerValue::Freeform(v),
                ..
            }) => format!("User answered (freeform): {v}"),
            Err(error) => format!("Error: {error}"),
        })
    }
}
