//! Native Ollama chat and incremental NDJSON streaming.
use crate::llm::*;
use serde_json::{json, Map, Value};
use std::{
    collections::HashMap,
    env,
    io::{BufRead, BufReader},
    time::Duration,
};

pub struct OllamaConfig {
    pub base_url: String,
    pub timeout: Duration,
    pub options: Map<String, Value>,
}

impl Default for OllamaConfig {
    fn default() -> Self {
        Self {
            base_url: "http://localhost:11434".into(),
            timeout: Duration::from_secs(300),
            options: Map::new(),
        }
    }
}

impl OllamaConfig {
    pub fn from_env() -> Self {
        let mut config = Self::default();
        if let Ok(url) = env::var("OLLAMA_BASE_URL") {
            if !url.trim().is_empty() {
                config.base_url = url;
            }
        }
        let num_ctx = env::var("OLLAMA_NUM_CTX")
            .ok()
            .and_then(|v| v.trim().parse::<i32>().ok())
            .unwrap_or(16384);
        config.options.insert("num_ctx".into(), json!(num_ctx));
        config
    }
}

pub struct OllamaClient {
    config: OllamaConfig,
    http: ureq::Agent,
}

impl OllamaClient {
    pub fn new(config: OllamaConfig) -> Self {
        let http = ureq::Agent::config_builder()
            .timeout_global(Some(config.timeout))
            .http_status_as_error(false)
            .build()
            .into();
        Self { config, http }
    }

    fn payload(&self, request: &ChatRequest, stream: bool) -> Value {
        let mut names = HashMap::new();
        let mut messages = Vec::new();
        for message in &request.messages {
            let mut item = json!({"role":message.role, "content":message.content});
            if !message.tool_calls.is_empty() {
                item["tool_calls"] = Value::Array(
                    message
                        .tool_calls
                        .iter()
                        .map(|call| {
                            names.insert(&call.id, &call.name);
                            json!({"function":{"name":call.name,"arguments":call.arguments}})
                        })
                        .collect(),
                );
            }
            if let Some(id) = &message.tool_call_id {
                item["tool_call_id"] = json!(id);
                if let Some(name) = names.get(id) {
                    item["tool_name"] = json!(name);
                }
            }
            messages.push(item);
        }
        let mut body = json!({"model":request.model, "messages":messages, "stream":stream});
        if !request.tools.is_empty() {
            body["tools"] = Value::Array(
                request
                    .tools
                    .iter()
                    .map(|tool| json!({"type":"function","function":tool}))
                    .collect(),
            );
        }
        let mut options = self.config.options.clone();
        if let Some(temp) = request.temperature {
            options.insert("temperature".into(), json!(temp));
        }
        if let Some(limit) = request.max_output_tokens.filter(|n| *n > 0) {
            options.insert("num_predict".into(), json!(limit));
        }
        if !options.is_empty() {
            body["options"] = Value::Object(options);
        }
        body
    }

    fn post(&self, request: &ChatRequest, stream: bool) -> Result<ureq::Body, String> {
        let url = format!("{}/api/chat", self.config.base_url.trim_end_matches('/'));
        let response = self
            .http
            .post(url)
            .header(
                "Accept",
                if stream {
                    "application/x-ndjson"
                } else {
                    "application/json"
                },
            )
            .send_json(self.payload(request, stream))
            .map_err(|e| e.to_string())?;
        let status = response.status();
        let mut body = response.into_body();
        if !status.is_success() {
            let detail = body
                .with_config()
                .limit(2048)
                .read_to_string()
                .unwrap_or_default();
            return Err(format!("Ollama HTTP {status}: {detail}"));
        }
        Ok(body)
    }
}

fn update(response: &mut ChatResponse, frame: &Value) -> Result<(), String> {
    if let Some(error) = frame.get("error").filter(|e| !e.is_null()) {
        return Err(format!("Ollama: {error}"));
    }
    if let Some(model) = frame["model"].as_str() {
        response.model = model.into();
    }
    let message = &frame["message"];
    if let Some(text) = message["content"].as_str() {
        response.text.push_str(text);
    }
    if let Some(calls) = message["tool_calls"].as_array().filter(|c| !c.is_empty()) {
        response.tool_calls.clear();
        for call in calls {
            let function = &call["function"];
            let Some(name) = function["name"].as_str().filter(|s| !s.is_empty()) else {
                continue;
            };
            let args = &function["arguments"];
            let arguments = match args {
                Value::String(s) => serde_json::from_str(s).unwrap_or_default(),
                Value::Object(obj) => obj.clone(),
                _ => Map::new(),
            };
            let id = call["id"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("tool-{}", response.tool_calls.len()));
            response.tool_calls.push(ToolCall {
                id,
                name: name.into(),
                arguments,
            });
        }
    }
    if let Some(n) = frame["prompt_eval_count"].as_u64() {
        response.usage.prompt = n;
    }
    if let Some(n) = frame["eval_count"].as_u64() {
        response.usage.completion = n;
    }
    response.stop_reason = if !response.tool_calls.is_empty() {
        StopReason::ToolUse
    } else if frame["done"] == false {
        StopReason::Unknown
    } else {
        match frame["done_reason"]
            .as_str()
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str()
        {
            "" | "stop" | "end_turn" => StopReason::EndTurn,
            "length" | "max_tokens" => StopReason::MaxTokens,
            "stop_sequence" => StopReason::StopSequence,
            _ => StopReason::Unknown,
        }
    };
    Ok(())
}

fn empty_response(model: &str) -> ChatResponse {
    ChatResponse {
        model: model.into(),
        text: String::new(),
        tool_calls: Vec::new(),
        usage: TokenUsage::default(),
        stop_reason: StopReason::Unknown,
    }
}

impl LlmClient for OllamaClient {
    fn send(&self, request: &ChatRequest) -> Result<ChatResponse, String> {
        let frame: Value = self
            .post(request, false)?
            .read_json()
            .map_err(|e| e.to_string())?;
        let mut response = empty_response(&request.model);
        update(&mut response, &frame)?;
        Ok(response)
    }
}

impl StreamingLlmClient for OllamaClient {
    fn stream(
        &self,
        request: &ChatRequest,
        on_delta: &mut dyn FnMut(&str),
    ) -> Result<ChatResponse, String> {
        let body = self.post(request, true)?;
        let reader = BufReader::new(body.into_reader());
        let mut response = empty_response(&request.model);
        for line in reader.lines() {
            let line = line.map_err(|e| e.to_string())?;
            let Ok(frame) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            update(&mut response, &frame)?;
            if let Some(delta) = frame["message"]["content"]
                .as_str()
                .filter(|v| !v.is_empty())
            {
                on_delta(delta);
            }
            if frame["done"] == true {
                return Ok(response);
            }
        }
        Err("Ollama stream ended before the done frame".into())
    }
}
