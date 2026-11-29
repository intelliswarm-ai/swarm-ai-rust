//! Cited plain-text documents and numeric-claim checks for Anthropic Messages.
use super::AnthropicClient;
use regex::Regex;
use serde::Deserialize;
use serde_json::json;
use std::{collections::HashSet, sync::LazyLock};

pub struct CitedDocumentRequest<'a> {
    pub model: &'a str,
    pub instructions: &'a str,
    pub title: &'a str,
    pub document: &'a str,
    pub question: &'a str,
    pub cache_prefix: bool,
    pub adaptive_thinking: bool,
}

#[derive(Deserialize, Debug)]
pub struct Citation {
    #[serde(rename = "type")]
    pub kind: String,
    pub document_index: usize,
    pub cited_text: String,
    pub start_char_index: Option<usize>,
    pub end_char_index: Option<usize>,
}
#[derive(Deserialize, Debug)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Content {
    Text {
        text: String,
        #[serde(default)]
        citations: Option<Vec<Citation>>,
    },
    #[serde(other)]
    Other,
}
#[derive(Deserialize, Debug)]
pub struct CacheUsage {
    #[serde(default)]
    pub cache_creation_input_tokens: u64,
    #[serde(default)]
    pub cache_read_input_tokens: u64,
}
#[derive(Deserialize, Debug)]
pub struct CitedResponse {
    pub content: Vec<Content>,
    pub usage: CacheUsage,
    pub stop_reason: Option<String>,
}
impl AnthropicClient {
    pub fn send_cited_document(
        &self,
        req: &CitedDocumentRequest<'_>,
    ) -> Result<CitedResponse, String> {
        let mut system = json!({"type":"text","text":req.instructions});
        let mut doc = json!({"type":"document","title":req.title,"source":{"type":"text","media_type":"text/plain","data":req.document},"citations":{"enabled":true}});
        if req.cache_prefix {
            system["cache_control"] = json!({"type":"ephemeral","ttl":"1h"});
            doc["cache_control"] = json!({"type":"ephemeral","ttl":"5m"});
        }
        let mut body = json!({"model":req.model,"max_tokens":4096,"system":[system],"messages":[{"role":"user","content":[doc,{"type":"text","text":req.question}]}]});
        if req.adaptive_thinking {
            body["thinking"] = json!({"type":"adaptive"});
            body["output_config"] = json!({"effort":"medium"});
        }
        self.post_messages(body)
    }
}

fn numbers(text: &str) -> impl Iterator<Item = String> + '_ {
    static NUMERIC: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"[-+]?\$?\d+(?:,\d{3})*(?:\.\d+)?(?:\s*(?:%|bps\b|x\b|million\b|billion\b))?")
            .unwrap()
    });
    NUMERIC
        .find_iter(text)
        .map(|n| n.as_str().replace([',', ' ', '\t', '\n', '\r'], ""))
}

impl CitedResponse {
    pub fn text(&self) -> String {
        self.content
            .iter()
            .filter_map(|c| match c {
                Content::Text { text, .. } => Some(text.as_str()),
                Content::Other => None,
            })
            .collect()
    }

    /// Reports numeric tokens missing from the verified citations on their own text block.
    pub fn uncited_numbers(&self, document: &str) -> Vec<String> {
        let mut offsets: Vec<_> = document.char_indices().map(|(offset, _)| offset).collect();
        offsets.push(document.len());
        let mut missing = Vec::new();
        for block in &self.content {
            let Content::Text { text, citations } = block else {
                continue;
            };
            let mut supported = HashSet::new();
            for citation in citations.iter().flatten() {
                if citation.kind != "char_location"
                    || citation.document_index != 0
                    || citation.cited_text.is_empty()
                {
                    continue;
                }
                let range = citation
                    .start_char_index
                    .zip(citation.end_char_index)
                    .and_then(|(a, b)| document.get(*offsets.get(a)?..*offsets.get(b)?));
                if range == Some(&citation.cited_text) {
                    supported.extend(numbers(&citation.cited_text));
                }
            }
            missing.extend(numbers(text).filter(|n| !supported.contains(n)));
        }
        missing
    }
}
