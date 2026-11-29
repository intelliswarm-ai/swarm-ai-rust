//! Background model tasks with a stable terminal result and optional plan attachment.
use crate::{
    llm::{ChatRequest, ChatResponse, LlmClient, ModelAgent, Tool, ToolCall},
    plan::PlanChannel,
    tool_hooks::{Decision, ToolHook},
};
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    sync::{Arc, Condvar, Mutex},
    thread,
    time::{Duration, Instant},
};

pub struct SubagentSpec {
    pub id: String,
    pub kind: String,
    pub system_prompt: String,
    pub user_prompt: String,
    pub allowed_tools: Vec<String>,
    pub timeout: Duration,
    pub attach_to: Option<String>,
}
impl SubagentSpec {
    pub fn new(prompt: impl Into<String>) -> Self {
        Self {
            id: format!("{:032x}", rand::random::<u128>()),
            kind: "subagent".into(),
            system_prompt: String::new(),
            user_prompt: prompt.into(),
            allowed_tools: vec![],
            timeout: Duration::ZERO,
            attach_to: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Status {
    Pending,
    Running,
    Completed,
    Failed,
    Cancelled,
    TimedOut,
}

#[derive(Clone, Debug, Serialize)]
pub struct SubagentResult {
    pub id: String,
    pub status: Status,
    pub output: String,
    pub metrics: Value,
}
struct State {
    status: Status,
    result: Option<SubagentResult>,
}
struct Shared {
    spec: SubagentSpec,
    started: Instant,
    state: Mutex<State>,
    ready: Condvar,
}
impl Shared {
    fn finish(&self, state: &mut State, status: Status, output: String) {
        if state.result.is_some() {
            return;
        }
        state.result = Some(SubagentResult {
            id: self.spec.id.clone(),
            status,
            output,
            metrics: json!({"durationMs":self.started.elapsed().as_millis() as u64,"type":self.spec.kind,"toolCount":self.spec.allowed_tools.len()}),
        });
        state.status = status;
        self.ready.notify_all();
    }
    fn active(&self) -> bool {
        self.state.lock().unwrap().result.is_none()
    }
}
impl ToolHook for Shared {
    fn before(&self, _: &ToolCall) -> Decision {
        if self.active() {
            Decision::Allow
        } else {
            Decision::Deny("subagent stopped".into())
        }
    }
}

// An in-flight provider call may finish after cancellation. Discard its reply before
// the model loop can execute any tool it requested.
struct ActiveClient<'a> {
    client: &'a dyn LlmClient,
    task: &'a Shared,
}
impl LlmClient for ActiveClient<'_> {
    fn send(&self, request: &ChatRequest) -> Result<ChatResponse, String> {
        if !self.task.active() {
            return Err("subagent stopped".into());
        }
        let reply = self.client.send(request)?;
        if !self.task.active() {
            return Err("subagent stopped".into());
        }
        Ok(reply)
    }
}

pub struct SubagentSpawner {
    client: Arc<dyn LlmClient + Send>,
    model: String,
    pub tools: Vec<Arc<dyn Tool + Send>>,
}
impl SubagentSpawner {
    pub fn new(client: Arc<dyn LlmClient + Send>, model: impl Into<String>) -> Self {
        Self {
            client,
            model: model.into(),
            tools: vec![],
        }
    }
    pub fn spawn(&self, spec: SubagentSpec) -> Result<Subagent, String> {
        if spec.user_prompt.trim().is_empty() {
            return Err("subagent user prompt is required".into());
        }
        let mut tools = Vec::new();
        for name in &spec.allowed_tools {
            let tool = self
                .tools
                .iter()
                .find(|t| t.definition().name == *name)
                .ok_or_else(|| format!("unknown subagent tool {name}"))?;
            tools.push(Arc::clone(tool));
        }
        let shared = Arc::new(Shared {
            spec,
            started: Instant::now(),
            state: Mutex::new(State {
                status: Status::Pending,
                result: None,
            }),
            ready: Condvar::new(),
        });
        let task = shared.clone();
        let client = self.client.clone();
        let model = self.model.clone();
        thread::Builder::new()
            .name("swarm-subagent".into())
            .spawn(move || {
                {
                    let mut state = task.state.lock().unwrap();
                    if state.result.is_some() {
                        return;
                    }
                    state.status = Status::Running;
                }
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let client = ActiveClient {
                        client: client.as_ref(),
                        task: &task,
                    };
                    let mut agent = ModelAgent::new(&client, &model, &task.spec.system_prompt);
                    agent.tools = tools
                        .iter()
                        .map(|tool| tool.as_ref() as &dyn Tool)
                        .collect();
                    agent.tool_hooks.push(task.as_ref());
                    agent.run(&task.spec.user_prompt).map(|reply| reply.text)
                }))
                .unwrap_or_else(|_| Err("subagent worker panicked".into()));
                let (status, output) = match outcome {
                    Ok(text) => (Status::Completed, text),
                    Err(error) => (Status::Failed, error),
                };
                task.finish(&mut task.state.lock().unwrap(), status, output);
            })
            .map_err(|e| e.to_string())?;
        Ok(Subagent {
            shared,
            attached: false,
        })
    }
}

pub struct Subagent {
    shared: Arc<Shared>,
    attached: bool,
}
impl Subagent {
    pub fn status(&self) -> Status {
        self.shared.state.lock().unwrap().status
    }
    pub fn cancel(&self) {
        self.shared.finish(
            &mut self.shared.state.lock().unwrap(),
            Status::Cancelled,
            "subagent cancelled".into(),
        );
    }
    pub fn await_result(&self, wait: Duration) -> SubagentResult {
        let task = &self.shared;
        let state = task.state.lock().unwrap();
        let limit = [wait, task.spec.timeout]
            .into_iter()
            .filter(|d| !d.is_zero())
            .min();
        let state = if let Some(limit) = limit {
            let (mut state, _) = task
                .ready
                .wait_timeout_while(state, limit, |s| s.result.is_none())
                .unwrap();
            if state.result.is_none() {
                task.finish(&mut state, Status::TimedOut, "subagent timed out".into());
            }
            state
        } else {
            task.ready
                .wait_while(state, |s| s.result.is_none())
                .unwrap()
        };
        state.result.as_ref().unwrap().clone()
    }
    pub fn await_and_attach(
        &mut self,
        wait: Duration,
        channel: &mut PlanChannel,
    ) -> SubagentResult {
        let result = self.await_result(wait);
        if !self.attached {
            if let Some(id) = &self.shared.spec.attach_to {
                if let Some(mut entry) = channel.plan().by_id(id).cloned() {
                    entry
                        .metadata
                        .insert(format!("subagent.{}", self.shared.spec.kind), json!(result));
                    if let Err(error) = channel.append(entry) {
                        log::warn!("subagent result attachment failed: {error}");
                    }
                } else {
                    log::warn!("unknown attachment entry {id}");
                }
            }
            self.attached = true;
        }
        result
    }
}
