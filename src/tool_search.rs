//! Discover tool descriptions by keyword without adding their callbacks to a model request.
use crate::llm::{Tool, ToolDefinition};
use indexmap::IndexMap;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::{cmp::Reverse, fmt::Write};

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogEntry {
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub keywords: Vec<String>,
    #[serde(default)]
    pub schema_summary: String,
}
#[derive(Default)]
pub struct ToolCatalog {
    entries: IndexMap<String, CatalogEntry>,
}
pub struct ToolMatch<'a> {
    pub entry: &'a CatalogEntry,
    pub score: usize,
}
impl ToolCatalog {
    pub fn register(&mut self, entry: CatalogEntry) -> Result<Option<CatalogEntry>, String> {
        if entry.name.trim().is_empty() || entry.description.trim().is_empty() {
            return Err("tool name and description are required".into());
        }
        Ok(self.entries.insert(entry.name.clone(), entry))
    }
    pub fn register_strict(&mut self, entry: CatalogEntry) -> Result<(), String> {
        if self.lookup(&entry.name).is_some() {
            return Err(format!("tool already catalogued: {}", entry.name));
        }
        self.register(entry).map(|_| ())
    }
    pub fn lookup(&self, name: &str) -> Option<&CatalogEntry> {
        self.entries.get(name)
    }
    pub fn unregister(&mut self, name: &str) -> Option<CatalogEntry> {
        self.entries.shift_remove(name)
    }
    pub fn entries(&self) -> impl ExactSizeIterator<Item = &CatalogEntry> {
        self.entries.values()
    }
    pub fn search(&self, query: &str, limit: usize) -> Vec<ToolMatch<'_>> {
        const STOP:&str="the and for with from into what this that are was were has have had you your our any all but not now out";
        let lower = query.to_ascii_lowercase();
        let terms: Vec<_> = lower
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|t| t.len() >= 3 && !STOP.split_whitespace().any(|stop| stop == *t))
            .collect();
        if limit == 0 || terms.is_empty() {
            return vec![];
        }
        let mut matches = Vec::new();
        for entry in self.entries() {
            let name = entry.name.to_lowercase();
            let description = entry.description.to_lowercase();
            let keywords: Vec<_> = entry.keywords.iter().map(|kw| kw.to_lowercase()).collect();
            let mut score = 0;
            let mut hits = 0;
            for term in &terms {
                let points = 3 * usize::from(name.contains(term))
                    + usize::from(description.contains(term))
                    + 2 * usize::from(
                        keywords
                            .iter()
                            .any(|kw| kw.contains(term) || term.contains(kw.as_str())),
                    );
                score += points;
                hits += usize::from(points > 0);
            }
            if score > 0 {
                score += usize::from(hits == terms.len() && hits > 1);
                matches.push(ToolMatch { entry, score });
            }
        }
        matches.sort_by_key(|m| Reverse(m.score));
        matches.truncate(limit);
        matches
    }
}
impl Tool for ToolCatalog {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition{name:"tool_search".into(),description:"Search available tool descriptions by keyword. Returns ranked names and argument summaries; use tool_load when available or ask the user to enable a discovered tool.".into(),parameters:json!({"type":"object","required":["query"],"properties":{"query":{"type":"string"},"maxResults":{"type":"integer","default":5}}})}
    }
    fn invoke(&self, args: &Map<String, Value>) -> Result<String, String> {
        let Some(query) = args
            .get("query")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
        else {
            return Ok("Error: 'query' is required and must not be blank.".into());
        };
        let limit = args
            .get("maxResults")
            .and_then(Value::as_u64)
            .filter(|n| *n > 0)
            .unwrap_or(5);
        let hits = self.search(query, usize::try_from(limit).unwrap_or(usize::MAX));
        if hits.is_empty() {
            return Ok(format!("No catalogued tools matched query: '{query}'. (Searched {} tools.) Try different keywords or proceed without a tool.",self.entries.len()));
        }
        let mut out = format!(
            "Found {} of {} catalogued tools matching \"{query}\":\n\n",
            hits.len(),
            self.entries.len()
        );
        for (i, hit) in hits.iter().enumerate() {
            let e = hit.entry;
            let _ = writeln!(
                out,
                "  {}. {} (score={}.0)\n     {}",
                i + 1,
                e.name,
                hit.score,
                e.description
            );
            if !e.schema_summary.is_empty() {
                let _ = writeln!(out, "     {}", e.schema_summary);
            }
            if !e.keywords.is_empty() {
                let _ = writeln!(out, "     keywords: {}", e.keywords.join(", "));
            }
            out.push('\n');
        }
        out.push_str(
            "To load a result for the next turn, call tool_load if available or ask the user to enable it.",
        );
        Ok(out)
    }
}
