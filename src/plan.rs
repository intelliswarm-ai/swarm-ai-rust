//! Ordered evolving plans, operator transitions, and approval feedback.
use crate::bandit::{BanditApprovalPolicy, Decision};
use indexmap::IndexMap;
use serde_json::{Map, Value};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Risk {
    Unknown,
    Low,
    Medium,
    High,
    Critical,
}
impl Risk {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "UNKNOWN",
            Self::Low => "LOW",
            Self::Medium => "MEDIUM",
            Self::High => "HIGH",
            Self::Critical => "CRITICAL",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Proposed,
    Approved,
    Executed,
    Rejected,
    Superseded,
}
impl Status {
    pub fn active(self) -> bool {
        matches!(self, Self::Proposed | Self::Approved)
    }
    fn seed(self) -> bool {
        matches!(self, Self::Executed | Self::Approved)
    }
}

#[derive(Debug, Clone)]
pub struct PlanEntry {
    pub id: String,
    pub proposed_by: String,
    pub proposed_at: SystemTime,
    pub payload: Value,
    pub payload_type: String,
    pub risk: Risk,
    pub status: Status,
    pub supersedes: Option<String>,
    pub reason: String,
    pub decided_by: Option<String>,
    pub metadata: Map<String, Value>,
}
impl PlanEntry {
    pub fn proposed(
        id: impl Into<String>,
        by: impl Into<String>,
        payload: impl Into<Value>,
    ) -> Result<Self, String> {
        let proposed_by = by.into();
        if proposed_by.trim().is_empty() {
            return Err("proposed_by is required".into());
        }
        let payload = payload.into();
        let payload_type = match &payload {
            Value::Null => "null",
            Value::Bool(_) => "boolean",
            Value::Number(_) => "number",
            Value::String(_) => "string",
            Value::Array(_) => "array",
            Value::Object(_) => "object",
        }
        .into();
        Ok(Self {
            id: id.into(),
            proposed_by,
            proposed_at: SystemTime::now(),
            payload,
            payload_type,
            risk: Risk::Unknown,
            status: Status::Proposed,
            supersedes: None,
            reason: String::new(),
            decided_by: None,
            metadata: Map::new(),
        })
    }
    pub fn bucket_key(&self) -> String {
        format!("{}:{}", self.proposed_by, self.risk.as_str())
    }
}

#[derive(Default, Debug, Clone)]
pub struct EvolvingPlan {
    entries: IndexMap<String, PlanEntry>,
}
impl EvolvingPlan {
    pub fn entries(&self) -> impl DoubleEndedIterator<Item = &PlanEntry> {
        self.entries.values()
    }
    pub fn by_id(&self, id: &str) -> Option<&PlanEntry> {
        self.entries.get(id)
    }
    pub fn active(&self) -> impl Iterator<Item = &PlanEntry> {
        self.entries().filter(|e| e.status.active())
    }
    pub fn insert(&mut self, entry: PlanEntry) -> Result<(), String> {
        if let Some(old) = self.by_id(&entry.id) {
            if old.proposed_by != entry.proposed_by || old.payload != entry.payload {
                return Err(format!("conflicting body for plan entry {}", entry.id));
            }
        }
        self.entries.insert(entry.id.clone(), entry);
        Ok(())
    }
    pub fn risk_decision(&self, incoming: &PlanEntry, auto_tiers: &[Risk]) -> Decision {
        if auto_tiers.contains(&incoming.risk) && self.entries().any(|e| e.status.seed()) {
            Decision::AutoApprove
        } else {
            Decision::RequiresHuman
        }
    }
    pub fn drift_decision(&self, budget: usize) -> Decision {
        let mut drift = 0;
        for entry in self.entries().rev() {
            if entry.status.seed() {
                return if drift < budget {
                    Decision::AutoApprove
                } else {
                    Decision::RequiresHuman
                };
            }
            if entry.status == Status::Proposed {
                drift += 1;
            }
        }
        Decision::RequiresHuman
    }
}

type Listener = Box<dyn FnMut(Option<&PlanEntry>, &PlanEntry) + Send>;

#[derive(Default)]
pub struct PlanChannel {
    plan: EvolvingPlan,
    listeners: Vec<Listener>,
    replanner: Option<crate::replan::ReplannerLoop>,
}
impl PlanChannel {
    pub fn plan(&self) -> &EvolvingPlan {
        &self.plan
    }
    pub fn set_replanner(&mut self, replanner: Option<crate::replan::ReplannerLoop>) {
        self.replanner = replanner;
    }
    pub fn add_listener(
        &mut self,
        listener: impl FnMut(Option<&PlanEntry>, &PlanEntry) + Send + 'static,
    ) {
        self.listeners.push(Box::new(listener));
    }
    /// Commit all amendments together, then report each new entry or changed status in plan order.
    pub fn update(
        &mut self,
        edit: impl FnOnce(&mut EvolvingPlan) -> Result<(), String>,
    ) -> Result<(), String> {
        let mut next = self.plan.clone();
        edit(&mut next)?;
        let previous = std::mem::replace(&mut self.plan, next);
        let mut events = Vec::new();
        for current in self.plan.entries() {
            let old = previous.by_id(&current.id);
            if old.map(|e| e.status) != Some(current.status) {
                if self.replanner.is_some() {
                    events.push((old.cloned(), current.clone()));
                }
                for listener in &mut self.listeners {
                    listener(old, current);
                }
            }
        }
        // Detach while applying amendments so the loop never triggers on its own writes.
        if let Some(mut replanner) = self.replanner.take() {
            let result = events
                .into_iter()
                .try_for_each(|(old, current)| replanner.on_event(self, old.as_ref(), &current));
            self.replanner = Some(replanner);
            result?;
        }
        Ok(())
    }
    pub fn append(&mut self, entry: PlanEntry) -> Result<(), String> {
        self.update(|p| p.insert(entry))
    }
    pub fn transition(
        &mut self,
        id: &str,
        status: Status,
        actor: &str,
        reason: &str,
    ) -> Result<(), String> {
        self.update(|p| {
            let e = p
                .entries
                .get_mut(id)
                .ok_or_else(|| format!("unknown plan entry {id}"))?;
            if !e.status.active() && e.status != status {
                return Err(format!(
                    "plan entry {id} already terminal in {:?}",
                    e.status
                ));
            }
            e.status = status;
            e.decided_by = Some(actor.into());
            e.reason = if reason.trim().is_empty() {
                actor.into()
            } else {
                format!("{actor}: {reason}")
            };
            Ok(())
        })
    }
    pub fn supersede(
        &mut self,
        id: &str,
        replacement: PlanEntry,
        actor: &str,
    ) -> Result<(), String> {
        self.update(|p| {
            let old = p
                .entries
                .get_mut(id)
                .ok_or_else(|| format!("unknown plan entry {id}"))?;
            old.status = Status::Superseded;
            old.reason = format!("superseded by {actor}");
            p.insert(replacement)
        })
    }
    /// Score only completed outcomes of approved entries. Pass None to include every approval actor.
    pub fn attach_trainer(
        &mut self,
        policy: Arc<Mutex<BanditApprovalPolicy>>,
        scored_actor: Option<String>,
        key: impl Fn(&PlanEntry) -> String + Send + 'static,
    ) {
        self.add_listener(move |old, current| {
            let Some(previous) = old else { return };
            if previous.status != Status::Approved
                || scored_actor
                    .as_ref()
                    .is_some_and(|actor| previous.decided_by.as_ref() != Some(actor))
            {
                return;
            }
            let reward = match current.status {
                Status::Executed => 1.,
                Status::Rejected => -1.,
                _ => return,
            };
            policy
                .lock()
                .expect("bandit policy lock poisoned")
                .record_outcome(&key(current), reward);
        });
    }
}
