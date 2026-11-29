use serde_json::json;
use swarm_ai::{
    llm::{ChatRequest, ChatResponse, LlmClient, ModelAgent, Role, StopReason, ToolCall},
    signal_checkpoint::{wait_id, PausedAgentStore},
};

struct Model;
impl LlmClient for Model {
    fn send(&self, req: &ChatRequest) -> Result<ChatResponse, String> {
        let last = req.messages.last().unwrap();
        let mut response = ChatResponse {
            model: "test".into(),
            text: String::new(),
            tool_calls: vec![],
            usage: Default::default(),
            stop_reason: StopReason::EndTurn,
        };
        if last.role == Role::Tool {
            response.text = format!(
                "Waiting. WAITING_FOR_SIGNAL:{}",
                wait_id(&last.content).unwrap()
            );
        } else if last.content.starts_with("Resuming") {
            assert_eq!(req.messages.first().unwrap().content, "original system");
            assert!(req
                .messages
                .iter()
                .any(|m| m.role == Role::Tool && m.tool_call_id.as_deref() == Some("call1")));
            if last.content.contains("fail") {
                return Err("fixture failure".into());
            }
            response.text = "Recovered".into();
        } else {
            response.tool_calls.push(ToolCall {
                id: "call1".into(),
                name: "wait_for_signal".into(),
                arguments: json!({"signalKey":"ci"}).as_object().unwrap().clone(),
            });
        }
        Ok(response)
    }
}
#[test]
fn restores_transcript_retries_after_failure_and_consumes_on_success() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("pause.db");
    let store = PausedAgentStore::open(&path).unwrap();
    let id = store
        .start(
            &ModelAgent::new(&Model, "test", "original system"),
            "pause now",
            Default::default(),
        )
        .unwrap()
        .paused_id
        .unwrap();
    drop(store);
    let mut store = PausedAgentStore::open(&path).unwrap();
    let agent = ModelAgent::new(&Model, "test", "different system");
    assert!(store.resume(&id, "wrong", "ready", &agent).is_err());
    assert!(store.resume(&id, "ci", "fail", &agent).is_err());
    assert_eq!(
        store.resume(&id, "ci", "ready", &agent).unwrap().reply,
        "Recovered"
    );
    assert!(store.load(&id).unwrap().is_none());
    assert!(store.resume(&id, "ci", "again", &agent).is_err());
}
