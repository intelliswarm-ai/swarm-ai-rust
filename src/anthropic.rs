//! Anthropic Messages adapter for the synchronous model and tool loop.
pub mod batches;
pub mod citations;
pub mod files;
use crate::llm::*;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::{env, time::Duration};

pub struct AnthropicClient {
    api_root: String,
    credential: String,
    bearer: bool,
    http: ureq::Agent,
}

impl AnthropicClient {
    pub fn new(base_url: &str, api_key: String) -> Self {
        Self {
            api_root: format!("{}/v1", base_url.trim_end_matches('/')),
            credential: api_key,
            bearer: false,
            http: ureq::Agent::config_builder()
                .max_redirects(0)
                .timeout_global(Some(Duration::from_secs(300)))
                .build()
                .into(),
        }
    }

    pub fn from_env() -> Result<Self, String> {
        let url =
            env::var("ANTHROPIC_BASE_URL").unwrap_or_else(|_| "https://api.anthropic.com".into());
        if let Some(key) = env::var("ANTHROPIC_API_KEY")
            .ok()
            .filter(|k| !k.trim().is_empty())
        {
            return Ok(Self::new(&url, key));
        }
        let token = env::var("ANTHROPIC_AUTH_TOKEN")
            .ok()
            .filter(|k| !k.trim().is_empty())
            .ok_or("set ANTHROPIC_API_KEY or ANTHROPIC_AUTH_TOKEN")?;
        let mut client = Self::new(&url, token);
        client.bearer = true;
        Ok(client)
    }
}

fn payload(request: &ChatRequest) -> Result<Value, String> {
    let mut system = Vec::new();
    let mut messages = Vec::new();
    for m in &request.messages {
        if m.role == Role::System {
            system.push(json!({"type":"text","text":m.content}));
            continue;
        }
        let mut content = Vec::new();
        if m.role == Role::Tool {
            let id = m
                .tool_call_id
                .as_deref()
                .ok_or("tool result requires a tool call id")?;
            content.push(json!({"type":"tool_result","tool_use_id":id,"content":m.content}));
        } else {
            if !m.content.is_empty() || m.tool_calls.is_empty() {
                content.push(json!({"type":"text","text":m.content}));
            }
            for call in &m.tool_calls {
                content.push(
                    json!({"type":"tool_use","id":call.id,"name":call.name,"input":call.arguments}),
                );
            }
        }
        messages.push(json!({"role":if m.role==Role::Assistant {"assistant"} else {"user"}, "content":content}));
    }
    let mut body = json!({"model":request.model,"max_tokens":request.max_output_tokens.unwrap_or(4096),"messages":messages});
    if !system.is_empty() {
        body["system"] = system.into();
    }
    if let Some(t) = request.temperature {
        body["temperature"] = json!(t);
    }
    if !request.tools.is_empty() {
        body["tools"] = request
            .tools
            .iter()
            .map(|t| json!({"name":t.name,"description":t.description,"input_schema":t.parameters}))
            .collect();
    }
    Ok(body)
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Block {
    Text {
        text: String,
    },
    ToolUse {
        id: String,
        name: String,
        input: Map<String, Value>,
    },
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
struct Usage {
    input_tokens: u64,
    output_tokens: u64,
}

#[derive(Deserialize)]
struct Response {
    model: String,
    content: Vec<Block>,
    usage: Usage,
    stop_reason: Option<String>,
}

impl AnthropicClient {
    fn authenticated<B>(&self, request: ureq::RequestBuilder<B>) -> ureq::RequestBuilder<B> {
        let request = request.header("anthropic-version", "2023-06-01");
        if self.bearer {
            request.header("Authorization", format!("Bearer {}", self.credential))
        } else {
            request.header("x-api-key", &self.credential)
        }
    }
    fn post_messages<T: serde::de::DeserializeOwned>(&self, body: Value) -> Result<T, String> {
        let post = self.authenticated(self.http.post(format!("{}/messages", self.api_root)));
        let mut response = post
            .send_json(body)
            .map_err(|e| format!("Anthropic request failed: {e}"))?;
        response
            .body_mut()
            .read_json()
            .map_err(|e| format!("invalid Anthropic response: {e}"))
    }
}

impl LlmClient for AnthropicClient {
    fn send(&self, request: &ChatRequest) -> Result<ChatResponse, String> {
        let data: Response = self.post_messages(payload(request)?)?;
        Ok(data.into())
    }
}

impl From<Response> for ChatResponse {
    fn from(data: Response) -> Self {
        let mut text = String::new();
        let mut calls = Vec::new();
        for block in data.content {
            match block {
                Block::Text { text: part } => text.push_str(&part),
                Block::ToolUse { id, name, input } => calls.push(ToolCall {
                    id,
                    name,
                    arguments: input,
                }),
                Block::Other => {}
            }
        }
        ChatResponse {
            model: data.model,
            text,
            tool_calls: calls,
            usage: TokenUsage {
                prompt: data.usage.input_tokens,
                completion: data.usage.output_tokens,
            },
            stop_reason: match data.stop_reason.as_deref() {
                Some("end_turn") => StopReason::EndTurn,
                Some("max_tokens") => StopReason::MaxTokens,
                Some("stop_sequence") => StopReason::StopSequence,
                Some("tool_use") => StopReason::ToolUse,
                Some("refusal") => StopReason::Refusal,
                _ => StopReason::Unknown,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_callback_ids_and_schemas_across_turns() {
        let mut assistant = Message::text(Role::Assistant, "Checking");
        assistant.tool_calls.push(ToolCall {
            id: "tool_1".into(),
            name: "calculator".into(),
            arguments: Map::new(),
        });
        let mut result = Message::text(Role::Tool, "42");
        result.tool_call_id = Some("tool_1".into());
        let schema = json!({"type":"object"});
        let request = ChatRequest {
            messages: vec![assistant, result],
            tools: vec![ToolDefinition {
                name: "calculator".into(),
                description: "Calculate".into(),
                parameters: schema.clone(),
            }],
            max_output_tokens: Some(123),
            ..Default::default()
        };
        let wire = payload(&request).unwrap();
        assert_eq!(
            wire["messages"][0]["content"][1],
            json!({"type":"tool_use","id":"tool_1","name":"calculator","input":{}})
        );
        assert_eq!(
            wire["messages"][1],
            json!({"role":"user","content":[{"type":"tool_result","tool_use_id":"tool_1","content":"42"}]})
        );
        assert_eq!(wire["tools"][0]["input_schema"], schema);
        assert_eq!(wire["max_tokens"], 123);
    }
}
