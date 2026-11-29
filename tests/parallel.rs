use std::sync::Barrier;
use swarm_ai::{run_parallel, ParallelTask, TaskOutput};

#[test]
fn concurrent_roots_feed_ordered_outputs_to_dependent_task() {
    let barrier = Barrier::new(2);
    let root = |text: &str, context: &[&TaskOutput]| {
        assert!(context.is_empty());
        barrier.wait();
        Ok(text.into())
    };
    let merge = |_: &str, context: &[&TaskOutput]| {
        Ok(context
            .iter()
            .map(|v| v.result.as_ref().unwrap().as_str())
            .collect::<Vec<_>>()
            .join(","))
    };
    let run = run_parallel(
        "parallel",
        &[
            ParallelTask {
                id: "report",
                description: "merge",
                agent: &merge,
                depends_on: &["second", "first"],
            },
            ParallelTask {
                id: "first",
                description: "a",
                agent: &root,
                depends_on: &[],
            },
            ParallelTask {
                id: "second",
                description: "b",
                agent: &root,
                depends_on: &[],
            },
        ],
        &Default::default(),
        2.try_into().unwrap(),
    )
    .unwrap();
    assert_eq!(run.final_output(), Some(&Ok("a,b".into())));
}
