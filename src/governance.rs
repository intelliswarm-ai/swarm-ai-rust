//! Prompt submission hooks, layered settings, and tool-name risk classification.
use serde_json::{Map, Value};
use std::collections::BTreeMap;

pub enum HookResult {
    Proceed,
    Modify { prompt: String, reason: String },
    Block(String),
    Ask(String),
}
type PromptHook<'a> = Box<dyn Fn(&str) -> HookResult + Sync + Send + 'a>;

#[derive(Default)]
pub struct PromptHooks<'a> {
    hooks: Vec<PromptHook<'a>>,
}
impl<'a> PromptHooks<'a> {
    pub fn register(&mut self, hook: impl Fn(&str) -> HookResult + Sync + Send + 'a) {
        self.hooks.push(Box::new(hook));
    }
    /// The first decision other than Proceed ends dispatch.
    pub fn dispatch(&self, prompt: &str) -> HookResult {
        for hook in &self.hooks {
            let result = hook(prompt);
            if !matches!(result, HookResult::Proceed) {
                return result;
            }
        }
        HookResult::Proceed
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Layer {
    Machine,
    User,
    Project,
}

#[derive(Default)]
pub struct SettingsMerger {
    layers: BTreeMap<Layer, Map<String, Value>>,
}
impl SettingsMerger {
    pub fn set(&mut self, layer: Layer, settings: Map<String, Value>) {
        self.layers.insert(layer, settings);
    }
    /// Resolve dotted leaf keys while preserving the source of each winning value.
    pub fn merge(&self) -> BTreeMap<String, (Value, Layer)> {
        fn visit(
            tree: &Map<String, Value>,
            prefix: &str,
            layer: Layer,
            out: &mut BTreeMap<String, (Value, Layer)>,
        ) {
            for (name, value) in tree {
                let key = if prefix.is_empty() {
                    name.clone()
                } else {
                    format!("{prefix}.{name}")
                };
                if let Some(child) = value.as_object() {
                    visit(child, &key, layer, out);
                } else {
                    out.insert(key, (value.clone(), layer));
                }
            }
        }
        let mut out = BTreeMap::new();
        for (&layer, tree) in &self.layers {
            visit(tree, "", layer, &mut out);
        }
        out
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Tier {
    ReadOnly,
    Network,
    Mutation,
    Destructive,
}
#[derive(Default)]
pub struct ToolRiskClassifier {
    overrides: BTreeMap<String, Tier>,
}
impl ToolRiskClassifier {
    pub fn set_override(&mut self, name: &str, tier: Tier) {
        self.overrides.insert(name.to_lowercase(), tier);
    }
    pub fn classify(&self, name: &str, args: &Map<String, Value>) -> Tier {
        let name = name.to_lowercase();
        if let Some(tier) = self.overrides.get(&name) {
            return *tier;
        }
        let contains = |words: &[&str]| words.iter().any(|word| name.contains(word));
        if contains(&[
            "delete", "drop", "remove", "rm", "destroy", "purge", "wipe", "truncate", "force",
            "cancel",
        ]) {
            return Tier::Destructive;
        }
        if contains(&[
            "write", "create", "update", "edit", "set", "put", "patch", "rename", "move", "save",
            "publish", "send",
        ]) {
            return Tier::Mutation;
        }
        if contains(&[
            "fetch", "download", "scrape", "browse", "request", "call", "http", "rest", "api",
        ]) {
            return Tier::Network;
        }
        if contains(&[
            "read",
            "get",
            "list",
            "find",
            "search",
            "grep",
            "glob",
            "view",
            "show",
            "fetch_metadata",
            "describe",
            "info",
        ]) {
            return Tier::ReadOnly;
        }
        if args.keys().any(|k| {
            matches!(
                k.to_ascii_lowercase().as_str(),
                "path" | "filename" | "file_path"
            )
        }) {
            return Tier::Mutation;
        }
        Tier::Network
    }
}
