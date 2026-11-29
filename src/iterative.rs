//! Sequential worker passes with a separate reviewer and bounded refinement.
use super::{
    execute_task, execution_order, render_description, Agent, Task, TaskOutput, WorkflowError,
};
use std::{collections::BTreeMap, fmt::Write, time::SystemTime};

pub struct IterativeProcess<'a> {
    pub reviewer: &'a dyn Agent,
    pub max_iterations: usize,
    pub quality_criteria: &'a str,
}

#[derive(Debug)]
pub struct Iteration {
    pub workers: Vec<TaskOutput>,
    pub review: TaskOutput,
}

#[derive(Debug)]
pub struct IterativeOutput {
    pub swarm_id: String,
    pub iterations: Vec<Iteration>,
    pub max_iterations: usize,
    pub approved: bool,
    pub started_at: SystemTime,
    pub ended_at: SystemTime,
}

impl IterativeOutput {
    pub fn final_output(&self) -> Option<&Result<String, String>> {
        Some(&self.iterations.last()?.workers.last()?.result)
    }

    pub fn successful(&self) -> bool {
        self.iterations.iter().all(|pass| {
            pass.review.result.is_ok() && pass.workers.iter().all(|worker| worker.result.is_ok())
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Event<'a> {
    ProcessStarted,
    ProcessFailed(&'a WorkflowError),
    IterationStarted(usize),
    TaskStarted(&'a str),
    TaskCompleted(&'a str),
    ReviewPassed(usize),
    ReviewFailed { iteration: usize, feedback: &'a str },
    IterationCompleted { iteration: usize, approved: bool },
}

impl<'a> IterativeProcess<'a> {
    pub fn new(reviewer: &'a dyn Agent) -> Self {
        Self {
            reviewer,
            max_iterations: 3,
            quality_criteria: "",
        }
    }

    pub fn run(
        &self,
        swarm_id: &str,
        tasks: &[Task<'_>],
        inputs: &BTreeMap<String, String>,
    ) -> Result<IterativeOutput, WorkflowError> {
        self.run_with_events(swarm_id, tasks, inputs, |_| {})
    }

    pub fn run_with_events(
        &self,
        swarm_id: &str,
        tasks: &[Task<'_>],
        inputs: &BTreeMap<String, String>,
        mut emit: impl FnMut(Event<'_>),
    ) -> Result<IterativeOutput, WorkflowError> {
        let started_at = SystemTime::now();
        emit(Event::ProcessStarted);
        let order = execution_order(tasks).inspect_err(|err| emit(Event::ProcessFailed(err)))?;
        let mut objectives = String::new();
        for (index, task) in tasks.iter().enumerate() {
            let description = render_description(task.description, inputs);
            writeln!(
                objectives,
                "{}. {}",
                index + 1,
                truncate(&description, 300, "...")
            )
            .unwrap();
        }
        if !self.quality_criteria.is_empty() {
            writeln!(objectives, "\nQUALITY CRITERIA:\n{}", self.quality_criteria).unwrap();
        }
        let max_iterations = self.max_iterations.max(1);
        let mut iterations = Vec::new();
        let mut feedback = None;
        let mut approved = false;
        for number in 1..=max_iterations {
            emit(Event::IterationStarted(number));
            let mut workers = Vec::with_capacity(tasks.len());
            for &index in &order {
                let task = &tasks[index];
                emit(Event::TaskStarted(task.id));
                workers.push(execute_task(task, inputs, &workers, feedback.as_ref()));
                emit(Event::TaskCompleted(task.id));
            }
            let last = workers
                .last()
                .unwrap()
                .result
                .as_deref()
                .unwrap_or("No output");
            let excerpt = truncate(last, 5000, "\n...[truncated]");
            let prompt = format!("You are reviewing the output of iteration {number}.\n\nTASK OBJECTIVES:\n{objectives}\nOUTPUT TO REVIEW:\n{excerpt}\n\nEvaluate the output against the objectives and quality criteria. Begin with APPROVED if it meets them, or NEEDS_REFINEMENT followed by specific, actionable feedback.");
            let review = TaskOutput {
                task_id: format!("review-iteration-{number}"),
                result: self.reviewer.execute(&prompt, &[]),
            };
            let text = review.result.as_deref().unwrap_or("");
            approved = is_approved(text);
            if approved {
                emit(Event::ReviewPassed(number));
            } else {
                let advice = if text.is_empty() {
                    "No specific feedback provided"
                } else {
                    text
                };
                emit(Event::ReviewFailed {
                    iteration: number,
                    feedback: advice,
                });
                feedback = Some(TaskOutput {
                    task_id: "reviewer-feedback".into(),
                    result: Ok(format!(
                        "REVIEWER FEEDBACK FROM PREVIOUS ITERATION:\n{advice}"
                    )),
                });
            }
            emit(Event::IterationCompleted {
                iteration: number,
                approved,
            });
            iterations.push(Iteration { workers, review });
            if approved {
                break;
            }
        }
        Ok(IterativeOutput {
            swarm_id: swarm_id.into(),
            iterations,
            approved,
            max_iterations,
            started_at,
            ended_at: SystemTime::now(),
        })
    }
}

fn truncate(text: &str, limit: usize, suffix: &str) -> String {
    match text.char_indices().nth(limit) {
        Some((end, _)) => format!("{}{suffix}", &text[..end]),
        None => text.into(),
    }
}

fn is_approved(text: &str) -> bool {
    let header = truncate(text, 200, "").to_ascii_uppercase();
    header.find("APPROVED").is_some_and(|approved| {
        header
            .find("NEEDS_REFINEMENT")
            .is_none_or(|refine| approved < refine)
    })
}
