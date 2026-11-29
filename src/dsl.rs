//! Load declarative task workflows and bind them to a model client and named tools.
use crate::{
    budget::{BudgetPolicy, BudgetTracker, BudgetedClient},
    dependency_order,
    hierarchical::{run_hierarchical, select_worker, DelegatedTask, Worker},
    iterative::{IterativeOutput, IterativeProcess},
    llm::{LlmClient, ModelAgent, Tool},
    run_parallel, run_sequential, Agent, ParallelTask, SwarmOutput, Task,
};
use indexmap::IndexMap;
use serde::Deserialize;
use serde_yaml_ng::Value;
use std::{collections::BTreeMap, num::NonZeroUsize, path::Path};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    swarm: Workflow,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
enum Process {
    #[default]
    Sequential,
    Parallel,
    Hierarchical,
    Iterative,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct AgentSpec {
    #[serde(default)]
    memory: bool,
    role: String,
    #[serde(default)]
    goal: String,
    #[serde(default)]
    backstory: String,
    model: Option<String>,
    max_turns: Option<usize>,
    temperature: Option<f64>,
    #[serde(default)]
    tools: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct TaskSpec {
    description: String,
    agent: Option<String>,
    expected_output: Option<String>,
    output_format: Option<OutputFormat>,
    condition: Option<String>,
    #[serde(default)]
    tools: Vec<String>,
    #[serde(default)]
    depends_on: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
enum OutputFormat {
    Text,
    Json,
    Markdown,
}

fn condition_needle(expression: Option<&str>) -> Result<Option<String>, String> {
    let Some(expr) = expression.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let argument = expr
        .strip_prefix("contains(")
        .and_then(|v| v.strip_suffix(')'))
        .ok_or_else(|| format!("unsupported task condition: {expr}"))?
        .trim();
    let unquoted = argument
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .or_else(|| {
            argument
                .strip_prefix('\'')
                .and_then(|s| s.strip_suffix('\''))
        })
        .unwrap_or(argument);
    Ok(Some(unquoted.to_lowercase()))
}
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Config {
    max_concurrent_llm_calls: Option<NonZeroUsize>,
    max_iterations: Option<usize>,
    quality_criteria: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Workflow {
    #[serde(skip)]
    shared_memory: crate::memory::InMemoryMemory,
    budget: Option<BudgetPolicy>,
    name: Option<String>,
    #[serde(default)]
    process: Process,
    manager_agent: Option<String>,
    agents: IndexMap<String, AgentSpec>,
    tasks: IndexMap<String, TaskSpec>,
    #[serde(default)]
    config: Config,
}

pub enum WorkflowOutput {
    Tasks(SwarmOutput),
    Iterative(IterativeOutput),
}
impl WorkflowOutput {
    pub fn final_output(&self) -> Option<&Result<String, String>> {
        match self {
            Self::Tasks(run) => run.final_output(),
            Self::Iterative(run) => run.final_output(),
        }
    }
    pub fn successful(&self) -> bool {
        match self {
            Self::Tasks(run) => run.successful(),
            Self::Iterative(run) => run.successful(),
        }
    }
}

impl Workflow {
    pub fn load(
        path: impl AsRef<Path>,
        variables: &BTreeMap<String, String>,
    ) -> Result<Self, String> {
        let path = path.as_ref();
        let source =
            std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Self::parse(&source, variables).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn parse(source: &str, variables: &BTreeMap<String, String>) -> Result<Self, String> {
        let mut tree: Value = serde_yaml_ng::from_str(source).map_err(|e| e.to_string())?;
        interpolate(&mut tree, variables)?;
        let Document { swarm } = serde_yaml_ng::from_value(tree).map_err(|e| e.to_string())?;
        swarm.validate()?;
        Ok(swarm)
    }

    pub fn memory(&self) -> &crate::memory::InMemoryMemory {
        &self.shared_memory
    }

    fn validate(&self) -> Result<(), String> {
        if self.agents.is_empty() {
            return Err("at least one agent is required".into());
        }
        if let Some(manager) = &self.manager_agent {
            if !self.agents.contains_key(manager) {
                return Err(format!("unknown managerAgent {manager}"));
            }
        } else if matches!(self.process, Process::Iterative | Process::Hierarchical) {
            return Err("this process requires managerAgent".into());
        }
        if matches!(self.process, Process::Hierarchical) && self.agents.len() < 2 {
            return Err("hierarchical process requires a worker in addition to the manager".into());
        }
        let dependencies = self.dependencies();
        let mut entries = Vec::new();
        for ((id, task), depends_on) in self.tasks.iter().zip(&dependencies) {
            match task.agent.as_ref() {
                Some(agent) if !self.agents.contains_key(agent) => {
                    return Err(format!("task {id} references unknown agent {agent}"))
                }
                None if !matches!(self.process, Process::Hierarchical) => {
                    return Err(format!("task {id} requires an agent"))
                }
                _ => {}
            }
            condition_needle(task.condition.as_deref())?;
            entries.push((id.as_str(), depends_on.as_slice()));
        }
        dependency_order(&entries).map_err(|e| e.to_string())?;
        Ok(())
    }

    fn dependencies(&self) -> Vec<Vec<&str>> {
        self.tasks
            .values()
            .map(|task| task.depends_on.iter().map(String::as_str).collect())
            .collect()
    }

    pub fn run(
        &self,
        client: &dyn LlmClient,
        default_model: &str,
        tools: &BTreeMap<String, &dyn Tool>,
        inputs: &BTreeMap<String, String>,
    ) -> Result<WorkflowOutput, String> {
        if let Some(policy) = self.budget {
            let tracker = BudgetTracker::new(policy);
            let client = BudgetedClient {
                inner: client,
                tracker: &tracker,
            };
            let result = self.execute(&client, default_model, tools, inputs);
            tracker.check_budget()?;
            return result;
        }
        self.execute(client, default_model, tools, inputs)
    }

    fn execute(
        &self,
        client: &dyn LlmClient,
        default_model: &str,
        tools: &BTreeMap<String, &dyn Tool>,
        inputs: &BTreeMap<String, String>,
    ) -> Result<WorkflowOutput, String> {
        let instructions: Vec<_> = self
            .agents
            .values()
            .map(|a| {
                [a.role.as_str(), &a.goal, &a.backstory]
                    .into_iter()
                    .filter(|v| !v.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .collect();
        let mut agents = IndexMap::new();
        for ((id, spec), instruction) in self.agents.iter().zip(&instructions) {
            let mut agent = ModelAgent::new(
                client,
                spec.model.as_deref().unwrap_or(default_model),
                instruction,
            );
            if spec.memory {
                agent.memory = Some((&self.shared_memory, id));
            }
            agent.temperature = spec.temperature;
            if let Some(limit) = spec.max_turns {
                agent.max_turns = limit;
            }
            for name in &spec.tools {
                agent.tools.push(
                    *tools
                        .get(name)
                        .ok_or_else(|| format!("agent {id} references unknown tool {name}"))?,
                );
            }
            agents.insert(id.as_str(), agent);
        }
        let descriptions: Vec<_> = self
            .tasks
            .values()
            .map(|task| {
                let mut description = match &task.expected_output {
                    Some(expected) => {
                        format!("{}\n\nExpected output: {expected}", task.description)
                    }
                    None => task.description.clone(),
                };
                if let Some(format) = &task.output_format {
                    description.push_str(&format!("\nOutput format: {format:?}"));
                }
                description
            })
            .collect();
        let deps = self.dependencies();
        let name = self.name.as_deref().unwrap_or("swarm");
        let workers = self
            .agents
            .iter()
            .filter(|(id, _)| Some(*id) != self.manager_agent.as_ref())
            .map(|(id, a)| Worker {
                id,
                role: &a.role,
                goal: &a.goal,
                tools: &a.tools,
            })
            .collect::<Vec<_>>();
        let mut roles = Vec::new();
        let mut task_agents = Vec::new();
        for (id, spec) in &self.tasks {
            let worker = match spec.agent.as_deref() {
                Some(id) => id,
                None => {
                    select_worker(
                        &workers,
                        id,
                        &crate::render_description(&spec.description, inputs),
                        &spec.tools,
                    )
                    .ok_or("no worker available")?
                    .id
                }
            };
            roles.push(self.agents[worker].role.as_str());
            let mut agent = agents.get(worker).ok_or("unknown worker")?.clone();
            for name in &spec.tools {
                let tool = *tools
                    .get(name)
                    .ok_or_else(|| format!("task {id} references unknown tool {name}"))?;
                if !agent
                    .tools
                    .iter()
                    .any(|existing| existing.definition().name == tool.definition().name)
                {
                    agent.tools.push(tool);
                }
            }
            let needle = condition_needle(spec.condition.as_deref())?;
            task_agents.push(move |prompt: &str, context: &[&crate::TaskOutput]| {
                if let Some(needle) = &needle {
                    let combined = context
                        .iter()
                        .map(|output| match &output.result {
                            Ok(s) | Err(s) => s.as_str(),
                        })
                        .collect::<Vec<_>>()
                        .join(" ")
                        .to_lowercase();
                    if !combined.contains(needle) {
                        return Ok("Task skipped due to condition".into());
                    }
                }
                agent.execute_task(Some(id), prompt, context)
            });
        }
        let parallel: Vec<ParallelTask> = self
            .tasks
            .iter()
            .enumerate()
            .map(|(i, (id, _))| ParallelTask {
                id,
                description: &descriptions[i],
                depends_on: &deps[i],
                agent: &task_agents[i],
            })
            .collect();
        if matches!(self.process, Process::Parallel) {
            let concurrency = self
                .config
                .max_concurrent_llm_calls
                .unwrap_or(NonZeroUsize::new(2).unwrap());
            return run_parallel(name, &parallel, inputs, concurrency)
                .map(WorkflowOutput::Tasks)
                .map_err(|e| e.to_string());
        }
        let tasks: Vec<_> = parallel
            .iter()
            .map(|t| Task {
                id: t.id,
                description: t.description,
                depends_on: t.depends_on,
                agent: t.agent as &dyn Agent,
            })
            .collect();
        if matches!(self.process, Process::Hierarchical) {
            let manager = self
                .manager_agent
                .as_ref()
                .and_then(|id| agents.get(id.as_str()))
                .ok_or("unknown managerAgent")?;
            let delegated = tasks
                .into_iter()
                .zip(roles)
                .map(|(task, worker_role)| DelegatedTask { task, worker_role })
                .collect::<Vec<_>>();
            return run_hierarchical(name, manager, &workers, &delegated, inputs)
                .map(WorkflowOutput::Tasks);
        }
        if matches!(self.process, Process::Iterative) {
            let manager = self
                .manager_agent
                .as_ref()
                .ok_or("ITERATIVE requires managerAgent")?;
            let mut process =
                IterativeProcess::new(agents.get(manager.as_str()).ok_or("unknown managerAgent")?);
            process.max_iterations = self.config.max_iterations.unwrap_or(3);
            process.quality_criteria = self.config.quality_criteria.as_deref().unwrap_or("");
            return process
                .run(name, &tasks, inputs)
                .map(WorkflowOutput::Iterative)
                .map_err(|e| e.to_string());
        }
        run_sequential(name, &tasks, inputs)
            .map(WorkflowOutput::Tasks)
            .map_err(|e| e.to_string())
    }
}

fn interpolate(value: &mut Value, variables: &BTreeMap<String, String>) -> Result<(), String> {
    match value {
        Value::String(text) => {
            let mut remaining = text.as_str();
            let mut result = String::new();
            while let Some((prefix, after)) = remaining.split_once("{{") {
                result.push_str(prefix);
                let Some((name, tail)) = after.split_once("}}") else {
                    result.push_str("{{");
                    remaining = after;
                    break;
                };
                if let Some(v) = variables.get(name.trim()) {
                    result.push_str(v);
                } else {
                    result.push_str("{{");
                    result.push_str(name);
                    result.push_str("}}");
                }
                remaining = tail;
            }
            result.push_str(remaining);
            *text = result;
        }
        Value::Sequence(items) => {
            for item in items {
                interpolate(item, variables)?;
            }
        }
        Value::Mapping(map) => {
            let mut rendered = serde_yaml_ng::Mapping::new();
            for (mut key, mut item) in std::mem::take(map) {
                interpolate(&mut key, variables)?;
                interpolate(&mut item, variables)?;
                if rendered.insert(key, item).is_some() {
                    return Err("duplicate YAML key after substitution".into());
                }
            }
            *map = rendered;
        }
        _ => {}
    }
    Ok(())
}
