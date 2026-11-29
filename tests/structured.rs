use schemars::JsonSchema;
use serde::Deserialize;
use swarm_ai::{run_sequential, Task, TaskOutput};
#[derive(Deserialize, JsonSchema)]
struct Answer {
    scores: Vec<u8>,
}
#[test]
fn injects_schema_and_preserves_raw_fenced_json() {
    let raw = "```json\n{\"scores\":[7,9]}\n```";
    let agent = |prompt: &str, _: &[&TaskOutput]| {
        let (text, schema) = prompt.split_once("JSON schema:\n").unwrap();
        assert!(text.contains("Grade Rust"));
        let value: serde_json::Value = serde_json::from_str(schema).unwrap();
        assert_eq!(value["properties"]["scores"]["type"], "array");
        Ok(raw.to_owned())
    };
    let task = Task {
        id: "grade",
        description: "Grade {topic}",
        agent: &agent,
        depends_on: &[],
    }
    .with_output_type::<Answer>();
    let run = run_sequential(
        "test",
        &[task.as_task()],
        &[("topic".into(), "Rust".into())].into(),
    )
    .unwrap();
    assert_eq!(run.final_output(), Some(&Ok(raw.into())));
    assert_eq!(task.read(&run.task_outputs[0]).unwrap().scores, [7, 9]);
}
#[test]
fn malformed_and_wrongly_typed_values_remain_available_for_inspection() {
    for raw in ["cannot extract", r#"{"scores":"bad"}"#] {
        let output = TaskOutput {
            task_id: "grade".into(),
            result: Ok(raw.into()),
        };
        assert!(output.parse_as::<Answer>().is_err());
        assert_eq!(output.result.as_deref(), Ok(raw));
    }
}
