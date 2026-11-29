//! Submit, poll, cancel, and consume asynchronous Anthropic message batches.
use super::{payload, AnthropicClient, Response};
use crate::llm::{ChatRequest, ChatResponse};
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::HashSet,
    io::{BufRead, BufReader},
};

#[derive(Debug, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BatchStatus {
    InProgress,
    Canceling,
    Ended,
}
#[derive(Debug, Deserialize)]
pub struct RequestCounts {
    pub processing: u64,
    pub succeeded: u64,
    pub errored: u64,
    pub canceled: u64,
    pub expired: u64,
}
#[derive(Debug, Deserialize)]
pub struct BatchHandle {
    pub id: String,
    pub processing_status: BatchStatus,
    pub request_counts: RequestCounts,
    pub expires_at: String,
}

pub enum Outcome {
    Succeeded(ChatResponse),
    Errored { kind: String, message: String },
    Canceled,
    Expired,
}
pub struct BatchResult {
    pub custom_id: String,
    pub outcome: Outcome,
}

#[derive(Deserialize)]
struct Row {
    custom_id: String,
    result: WireOutcome,
}
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum WireOutcome {
    Succeeded { message: Response },
    Errored { error: ErrorEnvelope },
    Canceled,
    Expired,
}
#[derive(Deserialize)]
struct ErrorEnvelope {
    error: ErrorDetail,
}
#[derive(Deserialize)]
struct ErrorDetail {
    #[serde(rename = "type")]
    kind: String,
    message: String,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}
impl AnthropicClient {
    fn batch_url(&self, id: &str) -> Result<String, String> {
        if !valid_id(id) {
            return Err("invalid batch id".into());
        }
        Ok(format!("{}/messages/batches/{id}", self.api_root))
    }
    pub fn submit_batch(&self, items: &[(String, ChatRequest)]) -> Result<BatchHandle, String> {
        if items.is_empty() {
            return Err("at least one batch item is required".into());
        }
        let mut ids = HashSet::new();
        let mut requests = Vec::with_capacity(items.len());
        for (id, request) in items {
            if !valid_id(id) || id.len() > 64 || !ids.insert(id) {
                return Err(format!("invalid or duplicate custom id: {id}"));
            }
            requests.push(json!({"custom_id":id,"params":payload(request)?}));
        }
        self.authenticated(
            self.http
                .post(format!("{}/messages/batches", self.api_root)),
        )
        .send_json(json!({"requests":requests}))
        .map_err(|e| e.to_string())?
        .body_mut()
        .read_json()
        .map_err(|e| e.to_string())
    }
    pub fn batch_status(&self, id: &str) -> Result<BatchHandle, String> {
        self.authenticated(self.http.get(self.batch_url(id)?))
            .call()
            .map_err(|e| e.to_string())?
            .body_mut()
            .read_json()
            .map_err(|e| e.to_string())
    }
    pub fn cancel_batch(&self, id: &str) -> Result<BatchHandle, String> {
        self.authenticated(self.http.post(format!("{}/cancel", self.batch_url(id)?)))
            .send_empty()
            .map_err(|e| e.to_string())?
            .body_mut()
            .read_json()
            .map_err(|e| e.to_string())
    }
    pub fn batch_results(
        &self,
        id: &str,
        mut receive: impl FnMut(BatchResult) -> Result<(), String>,
    ) -> Result<(), String> {
        let response = self
            .authenticated(self.http.get(format!("{}/results", self.batch_url(id)?)))
            .call()
            .map_err(|e| e.to_string())?;
        for (i, line) in BufReader::new(response.into_body().into_reader())
            .lines()
            .enumerate()
        {
            let row: Row = serde_json::from_str(&line.map_err(|e| e.to_string())?)
                .map_err(|e| format!("batch result line {}: {e}", i + 1))?;
            let outcome = match row.result {
                WireOutcome::Succeeded { message } => Outcome::Succeeded(message.into()),
                WireOutcome::Errored { error } => Outcome::Errored {
                    kind: error.error.kind,
                    message: error.error.message,
                },
                WireOutcome::Canceled => Outcome::Canceled,
                WireOutcome::Expired => Outcome::Expired,
            };
            receive(BatchResult {
                custom_id: row.custom_id,
                outcome,
            })?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn recognizes_all_unsuccessful_result_types() {
        for kind in ["errored", "canceled", "expired"] {
            let row:Row=serde_json::from_value(json!({"custom_id":"a","result":{"type":kind,"error":{"type":"error","error":{"type":"invalid_request_error","message":"bad request"}}}})).unwrap();
            match row.result {
                WireOutcome::Errored { error } => {
                    assert_eq!(kind, "errored");
                    assert_eq!(error.error.message, "bad request");
                }
                WireOutcome::Canceled => assert_eq!(kind, "canceled"),
                WireOutcome::Expired => assert_eq!(kind, "expired"),
                _ => panic!("unexpected success"),
            }
        }
    }
}
