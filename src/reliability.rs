//! Error classification, repeated tool-call detection, and parallel call grouping.
pub mod circuit;
use crate::{
    llm::ToolCall,
    tool_hooks::{AfterTool, Decision, PostDecision, ToolHook},
};
use serde_json::Value;
use std::{
    collections::{HashSet, VecDeque},
    path::Path,
    sync::Mutex,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailoverReason {
    Retryable,
    RotateCredential,
    Compress,
    Fallback,
    NotRecoverable,
}

pub fn classify(status: Option<u16>, message: &str) -> FailoverReason {
    use FailoverReason::*;
    let lower = message.to_ascii_lowercase();
    let has = |terms: &[&str]| terms.iter().any(|t| lower.contains(t));
    let context = has(&[
        "context window",
        "context length",
        "maximum context",
        "token limit",
        "max_tokens",
        "prompt is too long",
        "context_length_exceeded",
    ]);
    let overload = has(&[
        "overloaded",
        "capacity",
        "unavailable",
        "temporarily unable",
    ]);
    match status {
        Some(401 | 403) => RotateCredential,
        Some(400 | 422) if context => Compress,
        Some(400 | 404 | 405 | 422) => NotRecoverable,
        Some(408 | 409 | 429) => Retryable,
        Some(503) => Fallback,
        Some(_) if overload => Fallback,
        Some(500..=599) => Retryable,
        Some(_) => NotRecoverable,
        None if context => Compress,
        None if has(&[
            "invalid api key",
            "authentication",
            "unauthorized",
            "forbidden",
            "permission denied",
            "invalid token",
            "expired",
        ]) =>
        {
            RotateCredential
        }
        None if overload => Fallback,
        None if has(&[
            "rate limit",
            "too many requests",
            "429",
            "timeout",
            "timed out",
            "connection reset",
            "connection refused",
            "temporarily",
            "retry",
        ]) =>
        {
            Retryable
        }
        None => NotRecoverable,
    }
}

struct Entry {
    name: String,
    args: serde_json::Map<String, Value>,
    result: Result<String, String>,
}
/// Use one detector per agent to keep its bounded history independent.
pub struct LoopDetector {
    warn: usize,
    block: usize,
    limit: usize,
    history: Mutex<VecDeque<Entry>>,
}
impl Default for LoopDetector {
    fn default() -> Self {
        Self::new(3, 6, 50).unwrap()
    }
}
impl LoopDetector {
    pub fn new(warn: usize, block: usize, limit: usize) -> Result<Self, String> {
        if warn == 0 || block <= warn || limit < block {
            return Err("expected 0 < warn < block <= history limit".into());
        }
        Ok(Self {
            warn,
            block,
            limit,
            history: Mutex::default(),
        })
    }
}
impl ToolHook for LoopDetector {
    fn before(&self, call: &ToolCall) -> Decision {
        let history = self.history.lock().unwrap();
        let matches = history
            .iter()
            .rev()
            .filter(|e| e.name == call.name && e.args == call.arguments);
        let failures = matches.clone().filter(|e| e.result.is_err()).count();
        if failures >= self.block {
            return Decision::Deny(format!(
                "{failures} identical failed calls to {}",
                call.name
            ));
        }
        if failures >= self.warn {
            return Decision::Warn(format!(
                "{failures} identical failed calls to {}",
                call.name
            ));
        }
        if let Some(latest) = matches.clone().next() {
            if matches.take_while(|e| e.result == latest.result).count() >= self.block {
                return Decision::Deny(format!("repeated unchanged result from {}", call.name));
            }
        }
        Decision::Allow
    }
    fn after(&self, ctx: &AfterTool<'_>) -> PostDecision {
        let mut history = self.history.lock().unwrap();
        if history.len() == self.limit {
            history.pop_front();
        }
        history.push_back(Entry {
            name: ctx.call.name.clone(),
            args: ctx.call.arguments.clone(),
            result: ctx.outcome.map(str::to_owned).map_err(str::to_owned),
        });
        PostDecision::default()
    }
}

pub struct ToolCallSafetyAnalyzer {
    pub parallel_safe: HashSet<String>,
    pub never_parallel: HashSet<String>,
}
impl Default for ToolCallSafetyAnalyzer {
    fn default() -> Self {
        Self {
            parallel_safe: [
                "Read",
                "FileRead",
                "file_read",
                "Grep",
                "grep",
                "Glob",
                "glob",
                "WebSearch",
                "web_search",
                "WebFetch",
                "web_fetch",
                "Calculator",
                "calculator",
                "SemanticSearch",
                "semantic_search",
                "DirectoryRead",
                "directory_read",
            ]
            .map(String::from)
            .into(),
            never_parallel: [
                "AskUserQuestion",
                "ask_user_question",
                "clarify",
                "ApprovalGate",
                "approval",
                "approval_gate",
                "WaitForSignal",
                "wait_for_signal",
                "TaskCreate",
                "task_create",
                "TaskUpdate",
                "task_update",
            ]
            .map(String::from)
            .into(),
        }
    }
}
fn paths(call: &ToolCall) -> Vec<&Path> {
    let mut paths = Vec::new();
    for key in [
        "path",
        "filePath",
        "file_path",
        "filename",
        "src",
        "source",
        "from",
        "dest",
        "destination",
        "to",
        "directory",
        "dir",
        "target",
    ] {
        if let Some(value) = call.arguments.get(key) {
            let values = value
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or(std::slice::from_ref(value));
            paths.extend(
                values
                    .iter()
                    .filter_map(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .map(Path::new),
            );
        }
    }
    paths
}
impl ToolCallSafetyAnalyzer {
    fn conflict(&self, a: &ToolCall, b: &ToolCall) -> bool {
        if self.parallel_safe.contains(&a.name) && self.parallel_safe.contains(&b.name) {
            return false;
        }
        let (left, right) = (paths(a), paths(b));
        if left.is_empty() && right.is_empty() {
            return a.name.eq_ignore_ascii_case(&b.name);
        }
        left.iter()
            .any(|a| right.iter().any(|b| a.starts_with(b) || b.starts_with(a)))
    }
    pub fn groups<'a>(&self, calls: &'a [ToolCall]) -> Vec<&'a [ToolCall]> {
        let mut groups = Vec::new();
        let mut start = 0;
        for (i, call) in calls.iter().enumerate() {
            let single = self.never_parallel.contains(&call.name);
            if single
                || calls[start..i]
                    .iter()
                    .any(|prior| self.conflict(prior, call))
            {
                if start < i {
                    groups.push(&calls[start..i]);
                }
                start = i;
            }
            if single {
                groups.push(&calls[i..=i]);
                start = i + 1;
            }
        }
        if start < calls.len() {
            groups.push(&calls[start..]);
        }
        groups
    }
}
