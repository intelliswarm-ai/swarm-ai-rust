//! Manager planning, dependency-ordered delegation and final synthesis.
use crate::{
    dependency_order, execute_task, render_description, Agent, SwarmOutput, Task, TaskOutput,
};
use std::{collections::BTreeMap, fmt::Write, time::SystemTime};

pub struct Worker<'a> {
    pub id: &'a str,
    pub role: &'a str,
    pub goal: &'a str,
    pub tools: &'a [String],
}

pub fn select_worker<'a>(
    workers: &'a [Worker<'a>],
    task_id: &str,
    description: &str,
    tools: &[String],
) -> Option<&'a Worker<'a>> {
    if workers.is_empty() {
        return None;
    }
    if let Some(worker) = workers.iter().find(|w| {
        w.tools
            .iter()
            .any(|a| tools.iter().any(|b| a.eq_ignore_ascii_case(b)))
    }) {
        return Some(worker);
    }
    let description = description.to_lowercase();
    if let Some(worker) = workers.iter().find(|w| {
        let role = w.role.to_lowercase();
        let goal = w.goal.to_lowercase();
        description
            .split_whitespace()
            .filter(|s| s.encode_utf16().count() > 3)
            .any(|word| role.contains(word) || goal.contains(word))
    }) {
        return Some(worker);
    }
    let hash = task_id
        .encode_utf16()
        .fold(0i32, |h, c| h.wrapping_mul(31).wrapping_add(i32::from(c)));
    workers.get(hash.unsigned_abs() as usize % workers.len())
}

pub struct DelegatedTask<'a> {
    pub task: Task<'a>,
    pub worker_role: &'a str,
}

pub fn run_hierarchical(
    name: &str,
    manager: &dyn Agent,
    workers: &[Worker<'_>],
    tasks: &[DelegatedTask<'_>],
    inputs: &BTreeMap<String, String>,
) -> Result<SwarmOutput, String> {
    let started_at = SystemTime::now();
    if workers.is_empty() {
        return Err("hierarchical process requires at least one worker".into());
    }
    let dependencies = tasks
        .iter()
        .map(|t| (t.task.id, t.task.depends_on))
        .collect::<Vec<_>>();
    let order = dependency_order(&dependencies).map_err(|e| e.to_string())?;
    let mut planning = String::from(
        "Coordinate the following tasks. Give strategic guidance and priorities for each worker.\n",
    );
    let mut descriptions = Vec::with_capacity(tasks.len());
    for (index, delegated) in tasks.iter().enumerate() {
        let description = render_description(delegated.task.description, inputs);
        writeln!(
            planning,
            "{}. {}\nAssigned agent: {}",
            index + 1,
            excerpt(&description, 500, "..."),
            delegated.worker_role
        )
        .unwrap();
        descriptions.push(description);
    }
    planning.push_str("\nAvailable workers:\n");
    for worker in workers {
        writeln!(
            planning,
            "- {}: {} (tools: {})",
            worker.role,
            worker.goal,
            worker.tools.join(", ")
        )
        .unwrap();
    }
    for (key, value) in inputs {
        writeln!(planning, "- {key}: {value}").unwrap();
    }
    let plan = TaskOutput {
        task_id: "manager-plan".into(),
        result: manager.execute(&planning, &[]),
    };
    let mut outputs = Vec::with_capacity(tasks.len() + 2);
    let mut synthesis=String::from("As manager, synthesize the worker results into one final report. Use only the supplied results and identify evidence gaps.\n");
    for index in order {
        let delegated = &tasks[index];
        let output = execute_task(&delegated.task, inputs, &outputs, Some(&plan));
        let result = match &output.result {
            Ok(value) => value.clone(),
            Err(error) => format!("Task failed: {error}"),
        };
        writeln!(
            synthesis,
            "\nTask: {}\nDescription: {}\nAgent: {}\nResult:\n{}",
            delegated.task.id,
            descriptions[index],
            delegated.worker_role,
            excerpt(&result, 3000, "...[truncated]")
        )
        .unwrap();
        outputs.push(output);
    }
    outputs.insert(0, plan);
    outputs.push(TaskOutput {
        task_id: "manager-synthesis".into(),
        result: manager.execute(&synthesis, &[]),
    });
    Ok(SwarmOutput {
        swarm_id: name.into(),
        task_outputs: outputs,
        started_at,
        ended_at: SystemTime::now(),
    })
}

fn excerpt(text: &str, limit: usize, suffix: &str) -> String {
    match text.char_indices().nth(limit) {
        Some((end, _)) => format!("{}{suffix}", &text[..end]),
        None => text.into(),
    }
}
