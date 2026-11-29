//! Bounded shared memory with ranked keyword search and per-agent history.
use serde_json::{Map, Value};
use std::{cmp::Reverse, collections::VecDeque, num::NonZeroUsize, sync::RwLock, time::SystemTime};

#[derive(Clone, Debug)]
pub struct MemoryEntry {
    pub agent_id: Option<String>,
    pub content: String,
    pub metadata: Map<String, Value>,
    pub timestamp: SystemTime,
}
pub trait Memory: Sync {
    fn save(&self, agent: Option<&str>, content: String, metadata: Map<String, Value>);
    fn search(&self, query: &str, limit: usize) -> Vec<MemoryEntry>;
    fn search_by_agent_prefix(
        &self,
        _query: &str,
        _prefix: &str,
        _limit: usize,
    ) -> Vec<MemoryEntry> {
        Vec::new()
    }
    fn recent(&self, agent: Option<&str>, limit: usize) -> Vec<MemoryEntry>;
    fn clear(&self);
    fn clear_for_agent(&self, agent: &str);
    fn len(&self) -> usize;
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Memory operations used by a model agent which can fail on an external store.
pub trait AgentMemory: Sync {
    fn history(&self, agent: Option<&str>, limit: usize) -> Result<Vec<MemoryEntry>, String>;
    fn entry_count(&self) -> Result<usize, String>;
    fn recall(&self, query: &str, limit: usize) -> Result<Vec<MemoryEntry>, String>;
    fn remember(
        &self,
        agent: Option<&str>,
        content: String,
        metadata: Map<String, Value>,
    ) -> Result<(), String>;
}
impl<M: Memory + ?Sized> AgentMemory for M {
    fn history(&self, agent: Option<&str>, limit: usize) -> Result<Vec<MemoryEntry>, String> {
        Ok(self.recent(agent, limit))
    }
    fn entry_count(&self) -> Result<usize, String> {
        Ok(self.len())
    }
    fn recall(&self, query: &str, limit: usize) -> Result<Vec<MemoryEntry>, String> {
        Ok(self.search(query, limit))
    }
    fn remember(
        &self,
        agent: Option<&str>,
        content: String,
        metadata: Map<String, Value>,
    ) -> Result<(), String> {
        self.save(agent, content, metadata);
        Ok(())
    }
}

pub struct InMemoryMemory {
    entries: RwLock<VecDeque<MemoryEntry>>,
    capacity: NonZeroUsize,
}
impl Default for InMemoryMemory {
    fn default() -> Self {
        Self::new(NonZeroUsize::new(10_000).unwrap())
    }
}
impl InMemoryMemory {
    pub fn new(capacity: NonZeroUsize) -> Self {
        Self {
            entries: RwLock::default(),
            capacity,
        }
    }
    fn ranked(&self, query: &str, prefix: &str, limit: usize) -> Vec<MemoryEntry> {
        if query.trim().is_empty() || limit == 0 {
            return Vec::new();
        }
        let query = query.to_lowercase();
        let words = keywords(&query);
        let entries = self.entries.read().unwrap();
        let mut matches = Vec::new();
        for entry in entries.iter().rev() {
            if !prefix.is_empty()
                && !entry
                    .agent_id
                    .as_deref()
                    .is_some_and(|id| id.starts_with(prefix))
            {
                continue;
            }
            let content = entry.content.to_lowercase();
            let score = if words.is_empty() {
                usize::from(content.contains(&query))
            } else {
                words.iter().filter(|word| content.contains(**word)).count()
            };
            if score > 0 {
                matches.push((score, entry));
            }
        }
        matches.sort_by_key(|(score, _)| Reverse(*score));
        matches
            .into_iter()
            .take(limit)
            .map(|(_, entry)| entry.clone())
            .collect()
    }
}
impl Memory for InMemoryMemory {
    fn save(&self, agent: Option<&str>, content: String, metadata: Map<String, Value>) {
        let mut entries = self.entries.write().unwrap();
        if entries.len() == self.capacity.get() {
            entries.pop_front();
        }
        entries.push_back(MemoryEntry {
            agent_id: agent.map(str::to_owned),
            content,
            metadata,
            timestamp: SystemTime::now(),
        });
    }
    fn search(&self, query: &str, limit: usize) -> Vec<MemoryEntry> {
        self.ranked(query, "", limit)
    }
    fn search_by_agent_prefix(&self, query: &str, prefix: &str, limit: usize) -> Vec<MemoryEntry> {
        self.ranked(query, prefix, limit)
    }
    fn recent(&self, agent: Option<&str>, limit: usize) -> Vec<MemoryEntry> {
        self.entries
            .read()
            .unwrap()
            .iter()
            .rev()
            .filter(|e| agent.is_none() || e.agent_id.as_deref() == agent)
            .take(limit)
            .cloned()
            .collect()
    }
    fn clear(&self) {
        self.entries.write().unwrap().clear();
    }
    fn clear_for_agent(&self, agent: &str) {
        self.entries
            .write()
            .unwrap()
            .retain(|e| e.agent_id.as_deref() != Some(agent));
    }
    fn len(&self) -> usize {
        self.entries.read().unwrap().len()
    }
}

pub(crate) fn keywords(query: &str) -> Vec<&str> {
    const STOP:&str="the and for are was were with that this then than from into your their them they will would should could have has had been each all any can may must not but you our out use using used task result please make sure when what which where how why about also its it's these those such per";
    let mut words = Vec::new();
    for token in query.split(|c: char| !c.is_alphanumeric() && !matches!(c, '_' | '.' | '-')) {
        let word = token.trim_matches(['.', '-']);
        if word.encode_utf16().count() >= 3
            && !words.contains(&word)
            && !STOP.split_whitespace().any(|s| s == word)
        {
            words.push(word);
            if words.len() == 12 {
                break;
            }
        }
    }
    words
}

pub(crate) fn excerpt(s: &str, max: usize) -> String {
    if s.char_indices().nth(max).is_none() {
        return s.into();
    }
    let mut out: String = s.chars().take(max.saturating_sub(3)).collect();
    out.push_str(&"..."[..max.min(3)]);
    out
}
