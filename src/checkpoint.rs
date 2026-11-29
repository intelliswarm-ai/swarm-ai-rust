//! Serializable graph snapshots and a workflow-scoped checkpoint store.
use crate::state::Update;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, time::SystemTime};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Checkpoint {
    pub id: String,
    pub workflow_id: String,
    pub next_node: Option<String>,
    pub visited: Vec<String>,
    pub state: Update,
    pub timestamp: SystemTime,
    pub metadata: Update,
}

impl Checkpoint {
    pub fn completed_node(&self) -> Option<&str> {
        self.visited.last().map(String::as_str)
    }
}

pub trait CheckpointSaver {
    fn save(&mut self, snapshot: Checkpoint) -> Result<(), String>;
    fn latest(&self, workflow_id: &str) -> Result<Option<Checkpoint>, String>;
    fn history(&self, workflow_id: &str) -> Result<Vec<Checkpoint>, String>;
    fn delete(&mut self, workflow_id: &str) -> Result<(), String>;
}

#[derive(Default)]
pub struct InMemoryCheckpointSaver {
    workflows: BTreeMap<String, Vec<Checkpoint>>,
}

impl CheckpointSaver for InMemoryCheckpointSaver {
    fn save(&mut self, snapshot: Checkpoint) -> Result<(), String> {
        let snapshots = self
            .workflows
            .entry(snapshot.workflow_id.clone())
            .or_default();
        snapshots.retain(|old| old.id != snapshot.id);
        let position = snapshots.partition_point(|old| old.timestamp <= snapshot.timestamp);
        snapshots.insert(position, snapshot);
        Ok(())
    }
    fn latest(&self, workflow_id: &str) -> Result<Option<Checkpoint>, String> {
        Ok(self
            .workflows
            .get(workflow_id)
            .and_then(|items| items.last().cloned()))
    }
    fn history(&self, workflow_id: &str) -> Result<Vec<Checkpoint>, String> {
        Ok(self.workflows.get(workflow_id).cloned().unwrap_or_default())
    }
    fn delete(&mut self, workflow_id: &str) -> Result<(), String> {
        self.workflows.remove(workflow_id);
        Ok(())
    }
}
