//! Google Custom Search adapter for research workflows.
use crate::llm::{Tool, ToolDefinition};
use serde_json::{json, Map, Value};
use std::{env, time::Duration};

pub struct GoogleSearch {
    credentials: Option<(String, String)>,
    client: ureq::Agent,
}
impl GoogleSearch {
    pub fn new(credentials: Option<(String, String)>) -> Self {
        Self {
            credentials,
            client: ureq::Agent::config_builder()
                .timeout_global(Some(Duration::from_secs(30)))
                .build()
                .into(),
        }
    }
    pub fn from_env() -> Self {
        let value = |key| env::var(key).ok().filter(|v| !v.trim().is_empty());
        Self::new(value("GOOGLE_API_KEY").zip(value("GOOGLE_SEARCH_ENGINE_ID")))
    }
}
impl Tool for GoogleSearch {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "web_search".into(),
            description:
                "Retrieve up to five web results with source URLs for a market research query."
                    .into(),
            parameters: json!({"type":"object","properties":{"query":{"type":"string"}},"required":["query"]}),
        }
    }
    fn invoke(&self, arguments: &Map<String, Value>) -> Result<String, String> {
        let query = arguments
            .get("query")
            .and_then(Value::as_str)
            .filter(|v| !v.trim().is_empty())
            .ok_or("web_search requires a query")?;
        let Some((key, engine)) = &self.credentials else {
            return Ok("No web search results available: Google Custom Search credentials are not configured.".into());
        };
        let body: Value = self
            .client
            .get("https://www.googleapis.com/customsearch/v1")
            .header("X-Goog-Api-Key", key.as_str())
            .query("cx", engine)
            .query("q", query)
            .query("num", "5")
            .query("safe", "active")
            .call()
            .map_err(|e| e.to_string())?
            .body_mut()
            .read_json()
            .map_err(|e| e.to_string())?;
        let results = body["items"]
            .as_array()
            .into_iter()
            .flatten()
            .take(5)
            .map(
                |item| json!({"title":item["title"],"snippet":item["snippet"],"link":item["link"]}),
            )
            .collect::<Vec<_>>();
        Ok(json!({"results":results}).to_string())
    }
}
