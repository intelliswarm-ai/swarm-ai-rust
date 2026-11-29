use serde_json::{json, Value};
use swarm_ai::{
    llm::Tool,
    session_index::{SessionIndex, Turn},
};

#[test]
fn reopened_index_searches_java_schema_and_forgets_only_the_named_session() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history/session.sqlite");
    let index = SessionIndex::open(&path).unwrap();
    index
        .add_turns(
            "alpha",
            Some("analyst"),
            &[
                Turn {
                    role: "assistant",
                    content: "Operating margin rose after renewal",
                    timestamp: Some("2026-01-01T00:00:00Z"),
                },
                Turn {
                    role: "user",
                    content: "Margin projections",
                    timestamp: None,
                },
            ],
        )
        .unwrap();
    index
        .add_turns(
            "beta",
            None,
            &[Turn {
                role: "assistant",
                content: "Operating margin stayed flat",
                timestamp: None,
            }],
        )
        .unwrap();
    drop(index);
    let index = SessionIndex::open(path).unwrap();
    assert_eq!(index.total_turns().unwrap(), 3);
    let hits = index
        .search("\"operating margin\"", Some("analyst"), 0)
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].timestamp, "2026-01-01T00:00:00Z");
    assert!(hits[0].snippet.contains("<b>Operating margin</b>"));
    let args = json!({"query":"marg*","limit":"1"});
    let result: Value =
        serde_json::from_str(&index.invoke(args.as_object().unwrap()).unwrap()).unwrap();
    assert_eq!(result["count"], 1);
    assert!(result["hits"][0].get("content").is_none());
    let invalid = json!({"query":"\"unterminated"});
    let result: Value =
        serde_json::from_str(&index.invoke(invalid.as_object().unwrap()).unwrap()).unwrap();
    assert_eq!(result["ok"], false);
    assert_eq!(index.forget_session("alpha").unwrap(), 2);
    assert_eq!(index.search("margin", None, 5).unwrap()[0].agent_id, "");
}
