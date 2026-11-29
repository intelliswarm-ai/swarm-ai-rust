//! Intercept model-requested tool invocations before execution and before their results reach the model.
use crate::llm::{Tool, ToolCall};
use std::time::{Duration, Instant};

pub enum Decision {
    Allow,
    Warn(String),
    Deny(String),
}

pub struct AfterTool<'a> {
    pub call: &'a ToolCall,
    pub elapsed: Duration,
    pub outcome: Result<&'a str, &'a str>,
}

pub struct PostDecision {
    pub decision: Decision,
    pub replacement: Option<String>,
}

impl Default for PostDecision {
    fn default() -> Self {
        Self {
            decision: Decision::Allow,
            replacement: None,
        }
    }
}

pub trait ToolHook: Sync {
    fn before(&self, _call: &ToolCall) -> Decision {
        Decision::Allow
    }
    fn after(&self, _context: &AfterTool<'_>) -> PostDecision {
        PostDecision::default()
    }
}

pub(crate) fn invoke(
    tool: &dyn Tool,
    call: &ToolCall,
    hooks: &[&dyn ToolHook],
) -> Result<String, String> {
    for hook in hooks {
        match hook.before(call) {
            Decision::Deny(reason) => return Ok(format!("Tool execution denied: {reason}")),
            Decision::Warn(message) => log::warn!("Tool {}: {message}", call.name),
            Decision::Allow => {}
        }
    }
    let start = Instant::now();
    let result = tool.invoke(&call.arguments);
    let ctx = AfterTool {
        call,
        elapsed: start.elapsed(),
        outcome: result.as_deref().map_err(String::as_str),
    };
    let mut replacement = None;
    for hook in hooks {
        let action = hook.after(&ctx);
        if result.is_err() {
            continue;
        }
        if action.replacement.is_some() {
            replacement = action.replacement;
        }
        match action.decision {
            Decision::Deny(reason) => return Ok(format!("Tool output filtered: {reason}")),
            Decision::Warn(message) => log::warn!("Tool {}: {message}", call.name),
            Decision::Allow => {}
        }
    }
    result.map(|value| replacement.unwrap_or(value))
}
