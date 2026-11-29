//! Rust runtime for SwarmAI agent workflows.

pub mod iterative;

pub mod anthropic;
pub mod background;
pub mod bandit;
pub mod budget;
pub mod calculator;
pub mod checkpoint;
pub mod context;
pub mod conversation;
pub mod csv_analysis;
pub mod diagram;
pub mod dsl;
pub mod evidence;
pub mod governance;
pub mod graph;
pub mod hierarchical;
pub mod llm;
pub mod memory;
pub mod mutation;
pub mod ollama;
pub mod plan;
pub mod postgres_memory;
pub mod replan;
pub mod question;
pub mod reliability;
pub mod reminder;
pub mod redis_memory;
pub mod search;
pub mod session_index;
pub mod signal;
pub mod signal_checkpoint;
pub mod slash;
pub mod sqlite_memory;
pub mod state;
pub mod structured;
pub mod subagent;
pub mod task_list;
pub mod tool_hooks;
pub mod tool_loader;
pub mod tool_search;
pub mod typed_history;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fmt;
use std::time::SystemTime;

/// An agent receives a rendered task description and prior outputs in execution order.
/// An agent error records a failed task and the sequence continues.
pub trait Agent {
    fn execute(&self, description: &str, context: &[&TaskOutput]) -> Result<String, String>;
}

impl<F> Agent for F
where
    F: Fn(&str, &[&TaskOutput]) -> Result<String, String>,
{
    fn execute(&self, description: &str, context: &[&TaskOutput]) -> Result<String, String> {
        self(description, context)
    }
}

pub type Task<'a> = AssignedTask<'a, dyn Agent + 'a>;
pub type ParallelTask<'a> = AssignedTask<'a, dyn Agent + Sync + 'a>;

pub struct AssignedTask<'a, A: Agent + ?Sized> {
    pub id: &'a str,
    pub description: &'a str,
    pub agent: &'a A,
    pub depends_on: &'a [&'a str],
}

#[derive(Debug)]
pub struct TaskOutput {
    pub task_id: String,
    pub result: Result<String, String>,
}

#[derive(Debug)]
pub struct SwarmOutput {
    pub swarm_id: String,
    pub task_outputs: Vec<TaskOutput>,
    pub started_at: SystemTime,
    pub ended_at: SystemTime,
}

impl SwarmOutput {
    pub fn final_output(&self) -> Option<&Result<String, String>> {
        self.task_outputs.last().map(|output| &output.result)
    }

    pub fn successful(&self) -> bool {
        self.task_outputs.iter().all(|output| output.result.is_ok())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum WorkflowError {
    Empty,
    DuplicateTask(String),
    UnknownDependency { task: String, dependency: String },
    CircularDependency,
}

impl fmt::Display for WorkflowError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => write!(f, "a workflow requires at least one task"),
            Self::DuplicateTask(id) => write!(f, "duplicate task ID {id}"),
            Self::UnknownDependency { task, dependency } => {
                write!(f, "task {task} depends on unknown task {dependency}")
            }
            Self::CircularDependency => write!(f, "circular task dependency"),
        }
    }
}

impl std::error::Error for WorkflowError {}

fn execution_order<A: Agent + ?Sized>(
    tasks: &[AssignedTask<'_, A>],
) -> Result<Vec<usize>, WorkflowError> {
    let entries: Vec<_> = tasks
        .iter()
        .map(|task| (task.id, task.depends_on))
        .collect();
    dependency_order(&entries)
}

fn dependency_order(tasks: &[(&str, &[&str])]) -> Result<Vec<usize>, WorkflowError> {
    if tasks.is_empty() {
        return Err(WorkflowError::Empty);
    }
    let mut indices = HashMap::new();
    for (index, &(id, _)) in tasks.iter().enumerate() {
        if indices.insert(id, index).is_some() {
            return Err(WorkflowError::DuplicateTask(id.into()));
        }
    }
    let mut dependents = vec![Vec::new(); tasks.len()];
    let mut remaining = vec![0; tasks.len()];
    let mut ready = VecDeque::new();
    for (index, &(id, deps)) in tasks.iter().enumerate() {
        let mut seen = HashSet::new();
        for &dependency in deps {
            let &parent =
                indices
                    .get(dependency)
                    .ok_or_else(|| WorkflowError::UnknownDependency {
                        task: id.into(),
                        dependency: dependency.into(),
                    })?;
            if seen.insert(parent) {
                dependents[parent].push(index);
                remaining[index] += 1;
            }
        }
        if remaining[index] == 0 {
            ready.push_back(index);
        }
    }
    let mut order = Vec::with_capacity(tasks.len());
    while let Some(parent) = ready.pop_front() {
        order.push(parent);
        for &child in &dependents[parent] {
            remaining[child] -= 1;
            if remaining[child] == 0 {
                ready.push_back(child);
            }
        }
    }
    if order.len() != tasks.len() {
        return Err(WorkflowError::CircularDependency);
    }
    Ok(order)
}

/// Validates the whole workflow before invoking any agents.
pub fn run_sequential(
    swarm_id: &str,
    tasks: &[Task<'_>],
    inputs: &BTreeMap<String, String>,
) -> Result<SwarmOutput, WorkflowError> {
    let started_at = SystemTime::now();
    let order = execution_order(tasks)?;
    let mut outputs: Vec<TaskOutput> = Vec::with_capacity(tasks.len());
    for index in order {
        let task = &tasks[index];
        outputs.push(execute_task(task, inputs, &outputs, None));
    }
    Ok(SwarmOutput {
        swarm_id: swarm_id.into(),
        task_outputs: outputs,
        started_at,
        ended_at: SystemTime::now(),
    })
}

fn execute_task<A: Agent + ?Sized>(
    task: &AssignedTask<'_, A>,
    inputs: &BTreeMap<String, String>,
    outputs: &[TaskOutput],
    feedback: Option<&TaskOutput>,
) -> TaskOutput {
    let context: Vec<_> = feedback
        .into_iter()
        .chain(outputs.iter().filter(|output| {
            task.depends_on.is_empty() || task.depends_on.contains(&output.task_id.as_str())
        }))
        .collect();
    let description = render_description(task.description, inputs);
    let result = task.agent.execute(&description, &context);
    TaskOutput {
        task_id: task.id.into(),
        result,
    }
}

/// Independent tasks in a layer run concurrently. Results from each layer
/// are committed in declaration order before the next layer starts.
pub fn run_parallel(
    swarm_id: &str,
    tasks: &[ParallelTask<'_>],
    inputs: &BTreeMap<String, String>,
    concurrency: std::num::NonZeroUsize,
) -> Result<SwarmOutput, WorkflowError> {
    use std::{
        sync::atomic::{AtomicUsize, Ordering},
        thread,
    };
    let started_at = SystemTime::now();
    let order = execution_order(tasks)?;
    let mut depths = HashMap::new();
    for index in order {
        let task = &tasks[index];
        let depth = task
            .depends_on
            .iter()
            .map(|id| depths[id] + 1)
            .max()
            .unwrap_or(0usize);
        depths.insert(task.id, depth);
    }
    let mut layers = vec![Vec::new(); depths.values().max().unwrap() + 1];
    for task in tasks {
        layers[depths[task.id]].push(task);
    }
    let mut outputs = Vec::with_capacity(tasks.len());
    for layer in layers {
        let next = AtomicUsize::new(0);
        let mut finished = thread::scope(|scope| {
            let mut workers = Vec::new();
            for _ in 0..concurrency.get().min(layer.len()) {
                workers.push(scope.spawn(|| {
                    let mut local = Vec::new();
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some(task) = layer.get(index) else { break };
                        local.push((index, execute_task(task, inputs, &outputs, None)));
                    }
                    local
                }));
            }
            workers
                .into_iter()
                .flat_map(|worker| worker.join().expect("agent panicked"))
                .collect::<Vec<_>>()
        });
        finished.sort_unstable_by_key(|(index, _)| *index);
        outputs.extend(finished.into_iter().map(|(_, output)| output));
    }
    Ok(SwarmOutput {
        swarm_id: swarm_id.into(),
        task_outputs: outputs,
        started_at,
        ended_at: SystemTime::now(),
    })
}

fn render_description(template: &str, inputs: &BTreeMap<String, String>) -> String {
    inputs
        .iter()
        .fold(template.to_owned(), |text, (key, value)| {
            text.replace(&format!("{{{key}}}"), value)
        })
}
