use serde_json::json;
use swarm_ai::typed_history::{Kind, TypedHistory};

#[test]
fn java_record_fields_round_trip_and_errors_are_explicit() {
    let time = "2026-05-01T12:34:56Z";
    let rows = json!([
        {"type":"user","content":"calculate","timestamp":time,"metadata":{"source":"operator"}},
        {"type":"assistant","content":"","timestamp":time,"metadata":{},"toolCalls":[{"id":"c1","name":"calculator","argsJson":"{}"}]},
        {"type":"tool_result","content":"missing expression","timestamp":time,"metadata":{},"toolCallId":"c1","isError":true}
    ]);
    let h: TypedHistory = serde_json::from_value(rows.clone()).unwrap();
    assert_eq!(serde_json::to_value(&h).unwrap(), rows);
    assert!(matches!(h.first_user().unwrap().kind, Kind::User));
    assert_eq!(h.calls().next().unwrap().name, "calculator");
    assert_eq!(h.error_count(), 1);
    assert_eq!(h.text_messages().len(), 2);
    assert!(h.render().contains("[tool_err]  #c1  missing expression"));
}
