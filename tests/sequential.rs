use swarm_ai::{run_sequential, Agent, Task, TaskOutput, WorkflowError};

fn task<'a>(id: &'a str, deps: &'a [&'a str], agent: &'a dyn Agent) -> Task<'a> {
    Task {
        id,
        description: id,
        agent,
        depends_on: deps,
    }
}

#[test]
fn orders_ready_tasks_and_scopes_context() {
    let inspect = |description: &str, context: &[&TaskOutput]| {
        let ids: Vec<_> = context
            .iter()
            .map(|output| output.task_id.as_str())
            .collect();
        Ok(format!("{description}:{}", ids.join(",")))
    };
    let tasks = [
        task("join", &["b", "a", "a"], &inspect),
        task("a", &[], &inspect),
        task("b", &[], &inspect),
        task("c", &[], &inspect),
        task("finish", &["join"], &inspect),
    ];
    let run = run_sequential("test", &tasks, &Default::default()).unwrap();
    let results: Vec<_> = run
        .task_outputs
        .iter()
        .map(|o| o.result.as_ref().unwrap().as_str())
        .collect();
    assert_eq!(results, ["a:", "b:a", "c:a,b", "join:a,b", "finish:join"]);
    assert!(run.successful());
    assert_eq!(run.final_output(), Some(&Ok("finish:join".into())));
}

#[test]
fn interpolates_each_run_and_preserves_unknown_placeholders() {
    let echo = |text: &str, _: &[&TaskOutput]| Ok(text.to_owned());
    let tasks = [Task {
        description: "{x}/{unknown}/{x}",
        ..task("echo", &[], &echo)
    }];
    for value in ["one", "two"] {
        let run = run_sequential("test", &tasks, &[("x".into(), value.into())].into()).unwrap();
        assert_eq!(
            run.final_output(),
            Some(&Ok(format!("{value}/{{unknown}}/{value}")))
        );
    }
}

#[test]
fn failed_outputs_reach_dependents_and_mark_run_unsuccessful() {
    let fail = |_: &str, _: &[&TaskOutput]| Err("unavailable".into());
    let recover = |_: &str, context: &[&TaskOutput]| Ok(context[0].result.clone().unwrap_err());
    let tasks = [
        task("failed", &[], &fail),
        task("recover", &["failed"], &recover),
    ];
    let run = run_sequential("test", &tasks, &Default::default()).unwrap();
    assert!(!run.successful());
    assert_eq!(run.final_output(), Some(&Ok("unavailable".into())));
}

#[test]
fn rejects_invalid_graphs_before_agent_calls() {
    let never = |_: &str, _: &[&TaskOutput]| panic!("agent invoked before validation");
    let cases = [
        (vec![], WorkflowError::Empty),
        (
            vec![task("a", &[], &never), task("a", &[], &never)],
            WorkflowError::DuplicateTask("a".into()),
        ),
        (
            vec![task("b", &["x"], &never)],
            WorkflowError::UnknownDependency {
                task: "b".into(),
                dependency: "x".into(),
            },
        ),
        (
            vec![
                task("root", &[], &never),
                task("a", &["b"], &never),
                task("b", &["a"], &never),
            ],
            WorkflowError::CircularDependency,
        ),
    ];
    for (tasks, expected) in cases {
        assert_eq!(
            run_sequential("test", &tasks, &Default::default()).unwrap_err(),
            expected
        );
    }
}
