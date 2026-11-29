//! Release the model thread while waiting and restore the conversation from SQLite on delivery.
use crate::{
    llm::{Message, ModelAgent, Role, Tool, ToolDefinition},
    signal::{SignalDispatcher, WaitStatus},
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::{
    path::Path,
    time::{Duration, SystemTime},
};

const PREFIX: &str = "WAITING_FOR_SIGNAL:";
pub fn wait_id(reply: &str) -> Option<&str> {
    reply.match_indices(PREFIX).find_map(|(pos, _)| {
        let rest = &reply[pos + PREFIX.len()..];
        let suffix = rest.strip_prefix("wait_")?;
        let len = suffix.bytes().take_while(u8::is_ascii_alphanumeric).count();
        (len > 0).then(|| &rest[..5 + len])
    })
}

#[derive(Default)]
pub struct CheckpointWaitTool {
    dispatcher: SignalDispatcher,
}
impl Tool for CheckpointWaitTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition{name:"wait_for_signal".into(),description:"Pause for an external signal. End your next reply with the returned WAITING_FOR_SIGNAL sentinel verbatim.".into(),parameters:json!({"type":"object","required":["signalKey"],"properties":{"signalKey":{"type":"string"},"reason":{"type":"string"},"ttlSeconds":{"type":"integer"}}})}
    }
    fn invoke(&self, args: &Map<String, Value>) -> Result<String, String> {
        let key = args.get("signalKey").and_then(Value::as_str).unwrap_or("");
        let reason = args
            .get("reason")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("checkpointing wait_for_signal call");
        let ttl = args
            .get("ttlSeconds")
            .and_then(Value::as_u64)
            .filter(|n| *n > 0)
            .unwrap_or(86400);
        Ok(
            match self
                .dispatcher
                .register(key, reason, Some(Duration::from_secs(ttl)))
            {
                Ok(id) => format!("Paused: {PREFIX}{id} — end your reply with this sentinel."),
                Err(e) => format!("Error: {e}"),
            },
        )
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PausedAgent {
    pub id: String,
    pub signal_key: String,
    pub reason: String,
    pub expires_at: Option<SystemTime>,
    pub history: Vec<Message>,
    pub tool_ids: Vec<String>,
    pub metadata: Map<String, Value>,
}
#[derive(Debug)]
pub struct SignalRun {
    pub reply: String,
    pub paused_id: Option<String>,
}
pub struct PausedAgentStore {
    db: Connection,
}
impl PausedAgentStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, String> {
        let path = path.as_ref();
        if let Some(dir) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let db = Connection::open(path).map_err(|e| e.to_string())?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS paused_agents(id TEXT PRIMARY KEY, snapshot TEXT NOT NULL)",
        )
        .map_err(|e| e.to_string())?;
        Ok(Self { db })
    }
    fn read(db: &Connection, id: &str) -> Result<Option<PausedAgent>, String> {
        let raw: Option<String> = db
            .query_row("SELECT snapshot FROM paused_agents WHERE id=?", [id], |r| {
                r.get(0)
            })
            .optional()
            .map_err(|e| e.to_string())?;
        raw.map(|s| serde_json::from_str(&s).map_err(|e| e.to_string()))
            .transpose()
    }
    pub fn load(&self, id: &str) -> Result<Option<PausedAgent>, String> {
        Self::read(&self.db, id)
    }
    pub fn start(
        &self,
        agent: &ModelAgent<'_>,
        prompt: &str,
        metadata: Map<String, Value>,
    ) -> Result<SignalRun, String> {
        let mut messages = Vec::new();
        if !agent.instructions.is_empty() {
            messages.push(Message::text(Role::System, agent.instructions));
        }
        messages.push(Message::text(Role::User, prompt));
        Self::run(&self.db, agent, messages, metadata)
    }
    /// Serialize resume attempts. On a model error the original snapshot remains available.
    pub fn resume(
        &mut self,
        id: &str,
        key: &str,
        payload: &str,
        agent: &ModelAgent<'_>,
    ) -> Result<SignalRun, String> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| e.to_string())?;
        let saved = Self::read(&tx, id)?.ok_or_else(|| format!("unknown paused agent {id}"))?;
        if saved.signal_key != key {
            return Err("signal key does not match checkpoint".into());
        }
        if saved.expires_at.is_some_and(|t| SystemTime::now() >= t) {
            return Err("paused agent expired".into());
        }
        let mut resumed = agent.clone();
        resumed.tools.clear();
        for name in &saved.tool_ids {
            let tool = agent
                .tools
                .iter()
                .find(|t| t.definition().name == *name)
                .ok_or_else(|| format!("missing saved tool {name}"))?;
            resumed.tools.push(*tool);
        }
        let mut history = saved.history;
        history.push(Message::text(Role::User,format!("Resuming after signal {key}. Use the following external event data to continue your work.\n{}",json!({"payload":payload}))));
        let result = Self::run(&tx, &resumed, history, saved.metadata)?;
        tx.execute("DELETE FROM paused_agents WHERE id=?", [id])
            .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(result)
    }
    fn run(
        db: &Connection,
        agent: &ModelAgent<'_>,
        history: Vec<Message>,
        metadata: Map<String, Value>,
    ) -> Result<SignalRun, String> {
        let tool = CheckpointWaitTool::default();
        let mut current = agent.clone();
        current.tools.push(&tool);
        let (response, history) = current.run_messages(history)?;
        let mut paused_id = None;
        if let Some(id) = wait_id(&response.text) {
            if let Some(wait) = tool
                .dispatcher
                .all_waits()
                .into_iter()
                .find(|w| w.id == id && w.status == WaitStatus::Pending)
            {
                let snapshot = PausedAgent {
                    id: wait.id,
                    signal_key: wait.signal_key,
                    reason: wait.reason,
                    expires_at: wait.expires_at,
                    history,
                    metadata,
                    tool_ids: agent.tools.iter().map(|t| t.definition().name).collect(),
                };
                let raw = serde_json::to_string(&snapshot).map_err(|e| e.to_string())?;
                db.execute(
                    "INSERT INTO paused_agents(id,snapshot) VALUES (?,?)",
                    rusqlite::params![id, raw],
                )
                .map_err(|e| e.to_string())?;
                paused_id = Some(id.to_owned());
            }
        }
        Ok(SignalRun {
            reply: response.text,
            paused_id,
        })
    }
}
