//! Per-conversation tool loading. Apply queued requests between model turns.
use crate::llm::{Tool, ToolDefinition};
use crate::tool_search::ToolCatalog;
use indexmap::{IndexMap, IndexSet};
use serde_json::{json, Map, Value};
use std::sync::Mutex;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadStatus {
    Pending,
    AlreadyLoaded,
    NotInCatalog,
    NoCallbackRegistered,
}

pub struct ToolLoader<'a> {
    catalog: &'a ToolCatalog,
    factories: IndexMap<String, Box<dyn Fn() -> Box<dyn Tool + 'a> + Sync + 'a>>,
    pending: Mutex<IndexSet<String>>,
    loaded: IndexMap<String, Box<dyn Tool + 'a>>,
}

impl<'a> ToolLoader<'a> {
    pub fn new(catalog: &'a ToolCatalog) -> Self {
        Self {
            catalog,
            factories: IndexMap::new(),
            pending: Mutex::default(),
            loaded: IndexMap::new(),
        }
    }

    pub fn register(
        &mut self,
        name: &str,
        factory: impl Fn() -> Box<dyn Tool + 'a> + Sync + 'a,
    ) -> Result<(), String> {
        if self.catalog.lookup(name).is_none() {
            return Err(format!("unknown catalog entry: {name}"));
        }
        self.factories.insert(name.into(), Box::new(factory));
        Ok(())
    }

    pub fn request_load(&self, name: &str) -> LoadStatus {
        if self.loaded.contains_key(name) {
            return LoadStatus::AlreadyLoaded;
        }
        if self.catalog.lookup(name).is_none() {
            return LoadStatus::NotInCatalog;
        }
        if !self.factories.contains_key(name) {
            return LoadStatus::NoCallbackRegistered;
        }
        self.pending.lock().unwrap().insert(name.into());
        LoadStatus::Pending
    }

    pub fn pending_names(&self) -> Vec<String> {
        self.pending.lock().unwrap().iter().cloned().collect()
    }

    pub fn apply_pending(&mut self) -> Result<Vec<String>, String> {
        let pending = self.pending.get_mut().unwrap();
        let mut additions = IndexMap::new();
        for name in pending.iter() {
            let tool = self.factories[name]();
            if tool.definition().name != *name {
                return Err(format!("callback name differs from catalog entry: {name}"));
            }
            additions.insert(name.clone(), tool);
        }
        self.loaded.extend(additions);
        Ok(pending.drain(..).collect())
    }

    pub fn loaded(&self) -> impl ExactSizeIterator<Item = (&str, &dyn Tool)> {
        self.loaded
            .iter()
            .map(|(name, tool)| (name.as_str(), tool.as_ref()))
    }

    pub fn unload(&mut self, name: &str) -> Option<Box<dyn Tool + 'a>> {
        self.loaded.shift_remove(name)
    }

    pub fn reset(&mut self) {
        self.pending.get_mut().unwrap().clear();
        self.loaded.clear();
    }
}

impl Tool for ToolLoader<'_> {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "tool_load".into(),
            description: "Request a tool by its exact catalog name after tool_search. The callback becomes available on the next conversation turn.".into(),
            parameters: json!({"type":"object","properties":{"name":{"type":"string"}},"required":["name"]}),
        }
    }
    fn invoke(&self, args: &Map<String, Value>) -> Result<String, String> {
        let Some(name) = args
            .get("name")
            .and_then(Value::as_str)
            .filter(|n| !n.trim().is_empty())
        else {
            return Ok("Error: provide a nonblank tool name.".into());
        };
        Ok(match self.request_load(name) {
            LoadStatus::Pending => format!("Queued {name} for the next turn."),
            LoadStatus::AlreadyLoaded => format!("{name} is already loaded. Call it directly."),
            LoadStatus::NotInCatalog => {
                format!("Unknown tool {name}. Use tool_search to find available names.")
            }
            LoadStatus::NoCallbackRegistered => {
                format!("{name} has no registered callback. Try another tool.")
            }
        })
    }
}
