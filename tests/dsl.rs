use std::{collections::BTreeMap, sync::Mutex};
use swarm_ai::{
    dsl::{Workflow, WorkflowOutput},
    llm::*,
};

#[derive(Default)]
struct Client(Mutex<Vec<String>>);
impl LlmClient for Client {
    fn send(&self, request: &ChatRequest) -> Result<ChatResponse, String> {
        let system = &request.messages[0].content;
        let prompt = &request.messages[1].content;
        self.0.lock().unwrap().push(format!("{system}/{prompt}"));
        let text = if system == "Reviewer" {
            "APPROVED".into()
        } else {
            prompt.clone()
        };
        Ok(ChatResponse {
            model: request.model.clone(),
            text,
            tool_calls: vec![],
            usage: TokenUsage {
                prompt: 4,
                completion: 1,
            },
            stop_reason: StopReason::EndTurn,
        })
    }
}

const SOURCE: &str = r#"
swarm:
  process: SEQUENTIAL
  agents:
    author: {role: Writer}
    reviewer: {role: Reviewer}
  tasks:
    z: {agent: author, description: 'Write {{ topic }} for {audience}'}
    a: {agent: author, description: 'Edit', dependsOn: [z]}
"#;

#[test]
fn all_three_runners_bind_real_agents_and_scope_inputs() {
    for process in ["SEQUENTIAL", "PARALLEL", "ITERATIVE"] {
        let yaml = SOURCE.replace(
            "process: SEQUENTIAL",
            &format!("managerAgent: reviewer\n  process: {process}"),
        );
        let compiled = Workflow::parse(
            &yaml,
            &[("topic".into(), "a: 'quote'\nsecond line".into())].into(),
        )
        .unwrap();
        let client = Client::default();
        let run = compiled
            .run(
                &client,
                "test",
                &Default::default(),
                &[("audience".into(), "students".into())].into(),
            )
            .unwrap();
        let calls = client.0.lock().unwrap();
        assert!(calls[0].contains("a: 'quote'\nsecond line for students"));
        assert!(calls[1].contains("Edit\n\nz:\nWrite"));
        assert!(run.successful());
        if let WorkflowOutput::Iterative(run) = run {
            assert!(run.approved);
        }
    }
}

#[test]
fn independent_tasks_keep_yaml_order() {
    let yaml = SOURCE.replace(", dependsOn: [z]", "");
    let run = Workflow::parse(&yaml, &BTreeMap::new())
        .unwrap()
        .run(
            &Client::default(),
            "test",
            &Default::default(),
            &Default::default(),
        )
        .unwrap();
    let WorkflowOutput::Tasks(run) = run else {
        panic!()
    };
    assert_eq!(run.task_outputs[0].task_id, "z");
    assert_eq!(run.task_outputs[1].task_id, "a");
}

#[test]
fn rejects_unbound_references_and_unsupported_configuration() {
    for (original, replacement) in [
        ("dependsOn: [z]", "dependsOn: [missing]"),
        ("dependsOn: [z]", "dependsOn: [a]"),
        ("agent: author", "agent: missing"),
        ("process: SEQUENTIAL", "process: ITERATIVE"),
        ("process: SEQUENTIAL", "governance: {gates: []}"),
        ("z: {agent", "a: {agent"),
    ] {
        assert!(
            Workflow::parse(&SOURCE.replace(original, replacement), &BTreeMap::new()).is_err(),
            "{replacement}"
        );
    }
    let yaml = SOURCE.replace("role: Writer", "role: Writer, tools: [lookup]");
    let client = Client::default();
    assert!(Workflow::parse(&yaml, &BTreeMap::new())
        .unwrap()
        .run(&client, "test", &Default::default(), &Default::default())
        .is_err());
    assert!(client.0.lock().unwrap().is_empty());
}

#[test]
fn conditions_use_dependency_output_and_skip_model_calls() {
    let yaml = SOURCE.replace(
        "dependsOn: [z]",
        r#"dependsOn: [z], condition: "contains('NEEDLE')", outputFormat: MARKDOWN"#,
    );
    let workflow = Workflow::parse(&yaml, &[("topic".into(), "absent".into())].into()).unwrap();
    let client = Client::default();
    let output = workflow
        .run(&client, "test", &Default::default(), &Default::default())
        .unwrap();
    assert_eq!(
        output.final_output(),
        Some(&Ok("Task skipped due to condition".into()))
    );
    assert_eq!(client.0.lock().unwrap().len(), 1);
    let workflow = Workflow::parse(&yaml, &[("topic".into(), "needle".into())].into()).unwrap();
    let output = workflow
        .run(&client, "test", &Default::default(), &Default::default())
        .unwrap();
    assert!(output
        .final_output()
        .unwrap()
        .as_ref()
        .unwrap()
        .contains("Output format: Markdown"));
}

#[test]
fn yaml_hard_stop_counts_exact_limit_and_each_run_has_its_own_budget() {
    let source = SOURCE.replace(
        "process: SEQUENTIAL",
        "process: SEQUENTIAL\n  budget: {maxTokens: 5, onExceeded: HARD_STOP}",
    );
    let workflow = Workflow::parse(&source, &Default::default()).unwrap();
    let client = Client::default();
    for expected in 1..=2 {
        let failure = workflow
            .run(&client, "fixture", &Default::default(), &Default::default())
            .err()
            .unwrap();
        assert!(failure.contains("budget exceeded at 5 tokens"));
        assert_eq!(client.0.lock().unwrap().len(), expected);
    }
}

#[test]
fn memory_enabled_yaml_reuses_history_within_loaded_workflow() {
    use swarm_ai::memory::Memory;
    let source = SOURCE.replace("role: Writer", "role: Writer, memory: true");
    let client = Client::default();
    let workflow = Workflow::parse(&source, &Default::default()).unwrap();
    for _ in 0..2 {
        workflow
            .run(&client, "test", &Default::default(), &Default::default())
            .unwrap();
    }
    let history = workflow.memory().recent(Some("author"), 10);
    assert_eq!(history.len(), 4);
    assert_eq!(history[0].metadata["taskId"], "a");
    assert!(client.0.lock().unwrap()[2].contains("Relevant memories from previous executions"));
}

#[test]
fn composite_reruns_tasks_and_exposes_each_stage_and_last_worker_result() {
    let yaml = r#"swarm:
  process: COMPOSITE
  stages:
    - {process: PARALLEL}
    - {process: HIERARCHICAL, managerAgent: boss}
    - {process: ITERATIVE, managerAgent: critic, maxIterations: 1, qualityCriteria: "Include citations"}
  agents:
    author: {role: Author}
    boss: {role: Boss}
    critic: {role: Reviewer}
  tasks:
    edit: {agent: author, description: "Draft from {__priorStageOutput}"}
"#;
    let workflow = Workflow::parse(yaml, &Default::default()).unwrap();
    let inputs = [("__priorStageOutput".into(), "seed".into())].into();
    let client = Client::default();
    let run = workflow
        .run(&client, "test", &Default::default(), &inputs)
        .unwrap();
    assert!(run.successful());
    let WorkflowOutput::Composite(stages) = run else {
        panic!("missing stage results")
    };
    assert_eq!(stages.len(), 3);
    assert_eq!(
        stages[0].output.final_output().unwrap().as_deref(),
        Ok("Draft from seed")
    );
    let history = client.0.lock().unwrap();
    assert_eq!(history.len(), 6);
    assert!(history[2].contains("Draft from Draft from seed"));
    assert!(history[4].contains(stages[1].output.final_output().unwrap().as_ref().unwrap()));
    assert!(history[5].contains("Include citations"));
    assert_eq!(inputs["__priorStageOutput"], "seed");
}
#[test]
fn composite_validates_all_stages_before_any_model_call() {
    for stages in [
        "[]",
        "[{process: COMPOSITE}]",
        "[{process: SEQUENTIAL}, {process: ITERATIVE}]",
        "[{process: HIERARCHICAL, managerAgent: unknown}]",
    ] {
        let yaml = SOURCE.replace(
            "process: SEQUENTIAL",
            &format!("process: COMPOSITE\n  stages: {stages}"),
        );
        assert!(
            Workflow::parse(&yaml, &Default::default()).is_err(),
            "{stages}"
        );
    }
}
