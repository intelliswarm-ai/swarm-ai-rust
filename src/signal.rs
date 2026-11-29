//! In-process signal delivery to the oldest pending wait for a key.
use crate::llm::{Tool, ToolDefinition};
use indexmap::IndexMap;
use serde_json::{json, Map, Value};
use std::{
    sync::{Condvar, Mutex},
    time::{Duration, Instant, SystemTime},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WaitStatus {
    Pending,
    Completed(String),
    Expired,
    Cancelled,
}
#[derive(Clone, Debug)]
pub struct SignalWait {
    pub id: String,
    pub signal_key: String,
    pub reason: String,
    pub paused_at: SystemTime,
    pub expires_at: Option<SystemTime>,
    pub completed_at: Option<SystemTime>,
    pub status: WaitStatus,
    deadline: Option<Instant>,
}
impl SignalWait {
    fn refresh(&mut self, now: Instant) {
        if self.status == WaitStatus::Pending
            && self.deadline.is_some_and(|deadline| now >= deadline)
        {
            self.status = WaitStatus::Expired;
            self.completed_at = self.expires_at;
        }
    }
}
#[derive(Default)]
struct State {
    waits: IndexMap<String, SignalWait>,
    dropped: u64,
}
#[derive(Default)]
pub struct SignalDispatcher {
    state: Mutex<State>,
    changed: Condvar,
}
impl SignalDispatcher {
    pub fn register(
        &self,
        key: &str,
        reason: &str,
        ttl: Option<Duration>,
    ) -> Result<String, String> {
        if key.trim().is_empty() || reason.trim().is_empty() {
            return Err("signal key and reason are required".into());
        }
        let wall = SystemTime::now();
        let now = Instant::now();
        let (expires_at, deadline) = match ttl {
            Some(ttl) => (
                Some(wall.checked_add(ttl).ok_or("TTL too large")?),
                Some(now.checked_add(ttl).ok_or("TTL too large")?),
            ),
            None => (None, None),
        };
        let id = format!("wait_{:032x}", rand::random::<u128>());
        let entry = SignalWait {
            id: id.clone(),
            signal_key: key.into(),
            reason: reason.into(),
            paused_at: wall,
            expires_at,
            deadline,
            completed_at: None,
            status: WaitStatus::Pending,
        };
        self.state.lock().unwrap().waits.insert(id.clone(), entry);
        self.changed.notify_all();
        Ok(id)
    }
    pub fn deliver(&self, key: &str, payload: &str) -> bool {
        let mut state = self.state.lock().unwrap();
        let now = Instant::now();
        for wait in state.waits.values_mut().filter(|w| w.signal_key == key) {
            wait.refresh(now);
            if wait.status == WaitStatus::Pending {
                wait.status = WaitStatus::Completed(payload.into());
                wait.completed_at = Some(SystemTime::now());
                self.changed.notify_all();
                return true;
            }
        }
        state.dropped += 1;
        false
    }
    pub fn cancel(&self, id: &str) -> bool {
        let mut state = self.state.lock().unwrap();
        let Some(wait) = state.waits.get_mut(id) else {
            return false;
        };
        wait.refresh(Instant::now());
        if wait.status != WaitStatus::Pending {
            return false;
        }
        wait.status = WaitStatus::Cancelled;
        wait.completed_at = Some(SystemTime::now());
        self.changed.notify_all();
        true
    }
    pub fn await_signal(&self, id: &str, block_for: Duration) -> Result<String, String> {
        let until = Instant::now()
            .checked_add(block_for)
            .ok_or("block duration too large")?;
        let mut state = self.state.lock().unwrap();
        loop {
            let wait = state
                .waits
                .get_mut(id)
                .ok_or_else(|| format!("unknown wait {id}"))?;
            let now = Instant::now();
            wait.refresh(now);
            match &wait.status {
                WaitStatus::Completed(payload) => return Ok(payload.clone()),
                WaitStatus::Expired => return Err(format!("timeout — wait {id} expired")),
                WaitStatus::Cancelled => return Err(format!("cancelled — wait {id}")),
                WaitStatus::Pending if now >= until => {
                    return Err(format!("timeout — wait {id} still pending"))
                }
                WaitStatus::Pending => {}
            }
            let wake = wait.deadline.unwrap_or(until).min(until);
            state = self
                .changed
                .wait_timeout(state, wake.saturating_duration_since(now))
                .unwrap()
                .0;
        }
    }
    pub fn all_waits(&self) -> Vec<SignalWait> {
        let mut state = self.state.lock().unwrap();
        let now = Instant::now();
        state
            .waits
            .values_mut()
            .map(|w| {
                w.refresh(now);
                w.clone()
            })
            .collect()
    }
    pub fn pending_count(&self) -> usize {
        self.all_waits()
            .iter()
            .filter(|w| w.status == WaitStatus::Pending)
            .count()
    }
    pub fn dropped_signals(&self) -> u64 {
        self.state.lock().unwrap().dropped
    }
}

pub struct WaitForSignalTool<'a> {
    pub dispatcher: &'a SignalDispatcher,
    pub name: &'a str,
    pub default_timeout: Duration,
}
impl<'a> WaitForSignalTool<'a> {
    pub fn new(dispatcher: &'a SignalDispatcher) -> Self {
        Self {
            dispatcher,
            name: "wait_for_signal",
            default_timeout: Duration::from_secs(1800),
        }
    }
    fn wait(&self, args: &Map<String, Value>) -> Result<String, String> {
        let key = args
            .get("signalKey")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .ok_or("signalKey is required")?;
        let reason = args
            .get("reason")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("wait_for_signal call from agent");
        let ttl = args
            .get("timeoutSeconds")
            .and_then(Value::as_u64)
            .filter(|n| *n > 0)
            .map(Duration::from_secs)
            .unwrap_or(self.default_timeout);
        let id = self.dispatcher.register(key, reason, Some(ttl))?;
        let payload = self.dispatcher.await_signal(&id, ttl)?;
        Ok(format!(
            "Signal received: {}",
            if payload.is_empty() {
                "(empty)"
            } else {
                &payload
            }
        ))
    }
}
impl Tool for WaitForSignalTool<'_> {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: self.name.into(),
            description: "Pause until a named external signal arrives and return its payload."
                .into(),
            parameters: json!({"type":"object","properties":{"signalKey":{"type":"string"},"reason":{"type":"string"},"timeoutSeconds":{"type":"integer"}},"required":["signalKey"]}),
        }
    }
    fn invoke(&self, args: &Map<String, Value>) -> Result<String, String> {
        Ok(self.wait(args).unwrap_or_else(|e| format!("Error: {e}")))
    }
}
