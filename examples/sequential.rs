use swarm_ai::{run_sequential, Task, TaskOutput};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let researcher = |description: &str, _: &[&TaskOutput]| Ok(description.to_owned());
    let editor = |_: &str, context: &[&TaskOutput]| {
        context[0]
            .result
            .clone()
            .map(|finding| format!("Brief: {finding}"))
    };
    let tasks = [
        Task {
            id: "edit",
            description: "Prepare the brief",
            agent: &editor,
            depends_on: &["research"],
        },
        Task {
            id: "research",
            description: "Investigate {topic}",
            agent: &researcher,
            depends_on: &[],
        },
    ];
    let inputs = [("topic".into(), "agent orchestration".into())].into();
    let run = run_sequential("briefing", &tasks, &inputs)?;
    println!(
        "{}",
        run.final_output()
            .unwrap()
            .as_ref()
            .map_err(String::as_str)?
    );
    Ok(())
}
