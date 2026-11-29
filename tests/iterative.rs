use std::cell::Cell;
use swarm_ai::{
    iterative::{Event, IterativeProcess},
    Task, TaskOutput, WorkflowError,
};

#[test]
fn reruns_dependencies_with_feedback_and_returns_the_revised_draft() {
    let research = |prompt: &str, ctx: &[&TaskOutput]| {
        assert_eq!(prompt, "Research Rust");
        Ok(if ctx.is_empty() {
            "notes"
        } else {
            assert!(ctx[0].result.as_ref().unwrap().contains("cite sources"));
            "cited notes"
        }
        .into())
    };
    let write = |_: &str, ctx: &[&TaskOutput]| {
        assert_eq!(ctx.last().unwrap().task_id, "research");
        Ok(format!(
            "draft: {}",
            ctx.last().unwrap().result.as_ref().unwrap()
        ))
    };
    let review_count = Cell::new(0);
    let review = |prompt: &str, ctx: &[&TaskOutput]| {
        assert!(ctx.is_empty());
        assert!(prompt.contains("Include citations") && prompt.contains("Research Rust"));
        review_count.set(review_count.get() + 1);
        Ok(if review_count.get() == 1 {
            "NEEDS_REFINEMENT: cite sources before APPROVED"
        } else {
            assert!(prompt.contains("draft: cited notes"));
            "approved"
        }
        .into())
    };
    let tasks = [
        Task {
            id: "write",
            description: "Write",
            depends_on: &["research"],
            agent: &write,
        },
        Task {
            id: "research",
            description: "Research {topic}",
            depends_on: &[],
            agent: &research,
        },
    ];
    let mut process = IterativeProcess::new(&review);
    process.quality_criteria = "Include citations";
    let mut verdicts = Vec::new();
    let run = process
        .run_with_events(
            "test",
            &tasks,
            &[("topic".into(), "Rust".into())].into(),
            |event| {
                if let Event::IterationCompleted { approved, .. } = event {
                    verdicts.push(approved);
                }
            },
        )
        .unwrap();
    assert_eq!(verdicts, [false, true]);
    assert!(run.successful() && run.approved);
    assert_eq!(run.iterations.len(), 2);
    assert_eq!(run.final_output(), Some(&Ok("draft: cited notes".into())));
}

#[test]
fn approval_is_distinct_from_task_success_and_obeys_the_limit() {
    let draft = |_: &str, _: &[&TaskOutput]| Ok("draft".into());
    let review = |_: &str, _: &[&TaskOutput]| Ok(format!("{}APPROVED", "é".repeat(200)));
    let tasks = [Task {
        id: "draft",
        description: "draft",
        depends_on: &[],
        agent: &draft,
    }];
    for (limit, expected) in [(0, 1), (3, 3)] {
        let mut process = IterativeProcess::new(&review);
        process.max_iterations = limit;
        let run = process.run("cap", &tasks, &Default::default()).unwrap();
        assert!(!run.approved);
        assert!(run.successful());
        assert_eq!(run.iterations.len(), expected);
    }
}

#[test]
fn validation_emits_process_failure_before_any_agent_call() {
    let agent = |_: &str, _: &[&TaskOutput]| panic!("agent called");
    let mut events = Vec::new();
    let err = IterativeProcess::new(&agent)
        .run_with_events("empty", &[], &Default::default(), |e| {
            events.push(format!("{e:?}"))
        })
        .unwrap_err();
    assert_eq!(err, WorkflowError::Empty);
    assert_eq!(events, ["ProcessStarted", "ProcessFailed(Empty)"]);
}
