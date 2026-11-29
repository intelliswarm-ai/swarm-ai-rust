//! Queryable conversation and tool audit records.
use crate::llm::{Message, Role};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordedCall {
    pub id: String,
    pub name: String,
    pub args_json: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum Kind {
    System,
    User,
    Assistant {
        #[serde(default)]
        tool_calls: Vec<RecordedCall>,
    },
    ToolCall {
        tool_call: RecordedCall,
    },
    ToolResult {
        tool_call_id: String,
        is_error: bool,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TypedMessage {
    pub content: String,
    pub timestamp: Timestamp,
    #[serde(default)]
    pub metadata: Map<String, Value>,
    #[serde(flatten)]
    pub kind: Kind,
}
impl TypedMessage {
    pub fn new(kind: Kind, content: impl Into<String>) -> Self {
        Self {
            kind,
            content: content.into(),
            timestamp: Timestamp::now(),
            metadata: Default::default(),
        }
    }
}

#[derive(Default, Clone, Debug, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TypedHistory(pub Vec<TypedMessage>);
impl TypedHistory {
    pub fn add(&mut self, kind: Kind, content: impl Into<String>) {
        self.0.push(TypedMessage::new(kind, content));
    }
    pub fn calls(&self) -> impl Iterator<Item = &RecordedCall> {
        self.0.iter().flat_map(|msg| match &msg.kind {
            Kind::Assistant { tool_calls } => tool_calls.as_slice(),
            Kind::ToolCall { tool_call } => std::slice::from_ref(tool_call),
            _ => &[],
        })
    }
    pub fn results(&self) -> impl Iterator<Item = &TypedMessage> {
        self.0
            .iter()
            .filter(|m| matches!(m.kind, Kind::ToolResult { .. }))
    }
    pub fn error_count(&self) -> usize {
        self.results()
            .filter(|m| matches!(m.kind, Kind::ToolResult { is_error: true, .. }))
            .count()
    }
    pub fn last_assistant(&self) -> Option<&TypedMessage> {
        self.0
            .iter()
            .rev()
            .find(|m| matches!(m.kind, Kind::Assistant { .. }))
    }
    pub fn first_user(&self) -> Option<&TypedMessage> {
        self.0.iter().find(|m| matches!(m.kind, Kind::User))
    }
    /// Project text turns for a fresh model invocation, as in Java's toSpringMessages.
    pub fn text_messages(&self) -> Vec<Message> {
        self.0
            .iter()
            .filter_map(|m| {
                let role = match m.kind {
                    Kind::System => Role::System,
                    Kind::User => Role::User,
                    Kind::Assistant { .. } => Role::Assistant,
                    _ => return None,
                };
                Some(Message::text(role, &m.content))
            })
            .collect()
    }
    /// Import text turns and preserve assistant tool-call IDs when available.
    pub fn from_messages(messages: &[Message]) -> Self {
        let mut history = Self::default();
        for m in messages {
            let kind = match m.role {
                Role::System => Kind::System,
                Role::User => Kind::User,
                Role::Assistant => Kind::Assistant {
                    tool_calls: m
                        .tool_calls
                        .iter()
                        .map(|c| RecordedCall {
                            id: c.id.clone(),
                            name: c.name.clone(),
                            args_json: Value::Object(c.arguments.clone()).to_string(),
                        })
                        .collect(),
                },
                Role::Tool => continue,
            };
            history.add(kind, &m.content);
        }
        history
    }
    pub fn render(&self) -> String {
        let mut lines = Vec::new();
        for m in &self.0 {
            let content = m.content.split_whitespace().collect::<Vec<_>>().join(" ");
            let call_line = |c: &RecordedCall| format!("{} #{} args={}", c.name, c.id, c.args_json);
            match &m.kind {
                Kind::System => lines.push(format!("[system]    {content}")),
                Kind::User => lines.push(format!("[user]      {content}")),
                Kind::Assistant { tool_calls } => {
                    lines.push(format!("[assistant] {content}"));
                    lines.extend(
                        tool_calls
                            .iter()
                            .map(|c| format!("            ↳ tool_call {}", call_line(c))),
                    );
                }
                Kind::ToolCall { tool_call } => {
                    lines.push(format!("[tool_call] {}", call_line(tool_call)))
                }
                Kind::ToolResult {
                    tool_call_id,
                    is_error,
                } => {
                    let tag = if *is_error {
                        "[tool_err]  "
                    } else {
                        "[tool_ok]   "
                    };
                    lines.push(format!("{tag}#{tool_call_id}  {content}"));
                }
            }
        }
        lines.join("\n")
    }
}
