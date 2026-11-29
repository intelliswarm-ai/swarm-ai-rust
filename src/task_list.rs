//! A task checklist backed by the evolving plan channel.
use crate::plan::{PlanChannel, PlanEntry, Risk, Status};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::fmt::Write;

const TASK_TYPE: &str = "ai.intelliswarm.swarmai.state.plan.TaskItem";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskItem {
    pub description: String,
    pub active_form: Option<String>,
    pub parent_task_id: Option<String>,
    #[serde(default)]
    pub metadata: Map<String, Value>,
}
impl TaskItem {
    pub fn new(description: impl Into<String>) -> Self {
        Self {
            description: description.into(),
            active_form: None,
            parent_task_id: None,
            metadata: Map::new(),
        }
    }
}
pub struct TaskList {
    pub channel: PlanChannel,
    actor: String,
}
impl Default for TaskList {
    fn default() -> Self {
        Self::new(PlanChannel::default(), "agent")
    }
}
impl TaskList {
    pub fn new(channel: PlanChannel, actor: impl Into<String>) -> Self {
        Self {
            channel,
            actor: actor.into(),
        }
    }
    fn entry(&self, item: TaskItem, id: Option<&str>) -> Result<PlanEntry, String> {
        if item.description.trim().is_empty() {
            return Err("task description is required".into());
        }
        let id = id
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("{:032x}", rand::random::<u128>()));
        let mut entry = PlanEntry::proposed(
            id,
            &self.actor,
            serde_json::to_value(item).map_err(|e| e.to_string())?,
        )?;
        entry.risk = Risk::Low;
        entry.payload_type = TASK_TYPE.into();
        Ok(entry)
    }
    pub fn create(&mut self, item: TaskItem, id: Option<&str>) -> Result<String, String> {
        let entry = self.entry(item, id)?;
        let id = entry.id.clone();
        if self.channel.plan().by_id(&id).is_some() {
            return Err(format!("task id already exists: {id}"));
        }
        self.channel.append(entry)?;
        Ok(id)
    }
    fn task(&self, id: &str) -> Result<PlanEntry, String> {
        self.channel
            .plan()
            .by_id(id)
            .filter(|e| e.payload_type == TASK_TYPE)
            .cloned()
            .ok_or_else(|| format!("unknown task id: {id}"))
    }
    fn transition(&mut self, id: &str, status: Status, reason: &str) -> Result<(), String> {
        let mut entry = self.task(id)?;
        if !entry.status.active() && entry.status != status {
            return Err(format!("task {id} already terminal in {:?}", entry.status));
        }
        entry.status = status;
        entry.reason = reason.into();
        entry.decided_by = Some(self.actor.clone());
        self.channel.append(entry)
    }
    pub fn start(&mut self, id: &str) -> Result<(), String> {
        self.transition(id, Status::Approved, "started")
    }
    pub fn complete(&mut self, id: &str, note: Option<&str>) -> Result<(), String> {
        self.transition(id, Status::Executed, note.unwrap_or("completed"))
    }
    pub fn cancel(&mut self, id: &str, reason: &str) -> Result<(), String> {
        self.transition(id, Status::Rejected, reason)
    }
    pub fn supersede(&mut self, id: &str, item: TaskItem) -> Result<String, String> {
        let mut old = self.task(id)?;
        let mut replacement = self.entry(item, None)?;
        replacement.supersedes = Some(id.into());
        let new_id = replacement.id.clone();
        old.status = Status::Superseded;
        old.reason = format!("superseded by {new_id}");
        old.decided_by = Some(self.actor.clone());
        self.channel.update(|p| {
            p.insert(old)?;
            p.insert(replacement)
        })?;
        Ok(new_id)
    }
    pub fn tasks(&self, status: Option<Status>) -> impl Iterator<Item = &PlanEntry> {
        self.channel
            .plan()
            .entries()
            .filter(move |e| e.payload_type == TASK_TYPE && status.is_none_or(|s| e.status == s))
    }
    pub fn render(&self, header: &str, include_superseded: bool) -> String {
        let entries: Vec<_> = self
            .tasks(None)
            .filter(|e| include_superseded || e.status != Status::Superseded)
            .collect();
        if entries.is_empty() {
            return String::new();
        }
        let ids: HashSet<_> = entries.iter().map(|e| e.id.as_str()).collect();
        let mut children: HashMap<&str, Vec<&PlanEntry>> = HashMap::new();
        let mut roots = Vec::new();
        for &entry in &entries {
            match entry.payload["parentTaskId"]
                .as_str()
                .filter(|p| ids.contains(p))
            {
                Some(parent) => children.entry(parent).or_default().push(entry),
                None => roots.push(entry),
            }
        }
        let mut out = format!("{header}\n\n");
        let mut seen = HashSet::new();
        // Walk roots first, then any disconnected cycles, rendering each task once.
        for root in roots.into_iter().chain(entries) {
            let mut stack = vec![(root, 0)];
            while let Some((entry, depth)) = stack.pop() {
                if !seen.insert(&entry.id) {
                    continue;
                }
                let description = entry.payload["description"].as_str().unwrap_or_default();
                let active = entry.payload["activeForm"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(description);
                let (icon, label) = match entry.status {
                    Status::Proposed => (' ', description),
                    Status::Approved => ('~', active),
                    Status::Executed => ('x', description),
                    Status::Rejected => ('-', description),
                    Status::Superseded => ('s', description),
                };
                let _ = write!(out, "{}- [{icon}] {label}", "  ".repeat(depth));
                match entry.status {
                    Status::Executed if !entry.reason.is_empty() && entry.reason != "completed" => {
                        let _ = write!(out, " — {}", entry.reason);
                    }
                    Status::Rejected if !entry.reason.is_empty() => {
                        let _ = write!(out, " *(cancelled: {})*", entry.reason);
                    }
                    Status::Superseded => out.push_str(" *(superseded)*"),
                    _ => {}
                }
                out.push('\n');
                if let Some(kids) = children.get(entry.id.as_str()) {
                    stack.extend(kids.iter().rev().map(|&kid| (kid, depth + 1)));
                }
            }
        }
        out
    }
}
