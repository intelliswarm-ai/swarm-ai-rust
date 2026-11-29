use serde_json::json;
use std::io::Cursor;
use swarm_ai::llm::Tool;
use swarm_ai::question::*;

#[test]
fn records_failed_resolutions_and_exposes_recoverable_tool_errors() {
    let recorder = RecordingResolver::new(ScriptedResolver::new(["nope", "YES", "notes"]));
    let tool = AskUserQuestion(&recorder);
    let invoke = |v: serde_json::Value| tool.invoke(v.as_object().unwrap()).unwrap();
    let choice = json!({"question":"Proceed?", "options":["Yes","No"]});
    assert!(invoke(json!({"question":" "})).starts_with("Error:"));
    assert!(invoke(choice.clone()).starts_with("Error:"));
    assert_eq!(invoke(choice), "User selected: Yes");
    assert_eq!(
        invoke(json!({"question":"Any notes?"})),
        "User answered (freeform): notes"
    );
    assert!(invoke(json!({"question":"Anything else?"})).starts_with("Error:"));
    let history = recorder.history();
    assert_eq!(history.len(), 4);
    assert!(history[0].answer.is_none() && history[3].answer.is_none());
    assert_eq!(
        history[1].question.id,
        history[1].answer.as_ref().unwrap().question_id
    );
}

#[test]
fn console_reprompts_and_accepts_custom_numeric_text() {
    let console = ConsoleResolver::new(Cursor::new(b"x\n0\n2\nc\n42\n"), Vec::<u8>::new());
    let mut q =
        UserQuestion::new("Choice?".into(), vec!["one".into(), "two".into()], false).unwrap();
    assert!(matches!(console.ask(&q).unwrap().value,AnswerValue::Option(s) if s=="two"));
    q.allow_freeform = true;
    assert!(matches!(console.ask(&q).unwrap().value,AnswerValue::Freeform(s) if s=="42"));
    assert!(console.ask(&q).unwrap_err().contains("closed"));
}
