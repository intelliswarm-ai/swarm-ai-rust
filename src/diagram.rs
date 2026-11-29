//! Mermaid flowcharts for task dependency graphs.
use crate::{execution_order, Agent, AssignedTask, WorkflowError};
use std::{
    collections::{HashMap, HashSet},
    fmt::Write,
};

pub(crate) fn label(text: &str) -> String {
    let mut escaped = String::new();
    for c in text.chars() {
        match c {
            '\n' | '\r' => escaped.push(' '),
            '"' | '#' | '&' | '<' | '>' | '|' | '\\' => write!(escaped, "#{};", c as u32).unwrap(),
            _ => escaped.push(c),
        }
    }
    escaped
}

pub fn tasks_mermaid<A: Agent + ?Sized>(
    tasks: &[AssignedTask<'_, A>],
) -> Result<String, WorkflowError> {
    let mut diagram = String::from("flowchart TD\n    start_node([Start])\n    end_node([End])\n");
    if tasks.is_empty() {
        diagram.push_str("    start_node --> end_node\n");
        return Ok(diagram);
    }
    execution_order(tasks)?;
    let indices: HashMap<_, _> = tasks.iter().enumerate().map(|(i, t)| (t.id, i)).collect();
    let mut has_children = vec![false; tasks.len()];
    for (index, task) in tasks.iter().enumerate() {
        let mut title: String = task.description.chars().take(40).collect();
        if task.description.chars().nth(40).is_some() {
            title = title.chars().take(37).collect();
            title.push_str("...");
        }
        writeln!(diagram, "    n{index}[\"{}\"]", label(&title)).unwrap();
        if task.depends_on.is_empty() {
            writeln!(diagram, "    start_node --> n{index}").unwrap();
        }
        let mut seen = HashSet::new();
        for dep in task.depends_on {
            let parent = indices[dep];
            if seen.insert(parent) {
                has_children[parent] = true;
                writeln!(diagram, "    n{parent} --> n{index}").unwrap();
            }
        }
    }
    for (index, has_child) in has_children.into_iter().enumerate() {
        if !has_child {
            writeln!(diagram, "    n{index} --> end_node").unwrap();
        }
    }
    Ok(diagram)
}
