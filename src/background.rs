//! Run queued background jobs and expose their lifecycle to a foreground agent.
use crate::{
    llm::{Tool, ToolDefinition},
    subagent::Status,
};
use indexmap::IndexMap;
use serde_json::{json, Map, Value};
use std::{
    num::NonZeroUsize,
    panic::{catch_unwind, AssertUnwindSafe},
    sync::{mpsc, Arc, Condvar, Mutex},
    thread,
    time::{Duration, Instant},
};

type Listener = Arc<dyn Fn(&BackgroundTask) + Send + Sync>;
type Listeners = Arc<Mutex<Vec<Listener>>>;

struct State {
    status: Status,
    output: String,
    finished: Option<Instant>,
}
pub struct BackgroundTask {
    pub id: String,
    pub prompt: String,
    started: Instant,
    state: Mutex<State>,
    changed: Condvar,
}
impl BackgroundTask {
    pub fn snapshot(&self) -> (Status, String, Duration) {
        let s = self.state.lock().unwrap();
        (
            s.status,
            s.output.clone(),
            s.finished.unwrap_or_else(Instant::now) - self.started,
        )
    }
    pub fn await_terminal(&self, timeout: Duration) -> bool {
        let (state, _) = self
            .changed
            .wait_timeout_while(self.state.lock().unwrap(), timeout, |s| {
                s.finished.is_none()
            })
            .unwrap();
        state.finished.is_some()
    }
    fn finish(&self, status: Status, output: String, listeners: &Listeners) -> bool {
        {
            let mut s = self.state.lock().unwrap();
            if s.finished.is_some() {
                return false;
            }
            s.status = status;
            s.output = output;
            s.finished = Some(Instant::now());
            self.changed.notify_all();
        }
        let callbacks = listeners.lock().unwrap().clone();
        for callback in callbacks {
            let _ = catch_unwind(AssertUnwindSafe(|| callback(self)));
        }
        true
    }
}

pub struct BackgroundRegistry {
    tasks: Mutex<IndexMap<String, Arc<BackgroundTask>>>,
    queue: mpsc::Sender<Arc<BackgroundTask>>,
    listeners: Listeners,
}
impl BackgroundRegistry {
    pub fn new(
        concurrency: NonZeroUsize,
        runner: impl Fn(&BackgroundTask) -> Result<String, String> + Send + Sync + 'static,
    ) -> Result<Self, String> {
        let (queue, rx) = mpsc::channel::<Arc<BackgroundTask>>();
        let rx = Arc::new(Mutex::new(rx));
        let listeners: Listeners = Default::default();
        let runner = Arc::new(runner);
        for _ in 0..concurrency.get() {
            let rx = rx.clone();
            let runner = runner.clone();
            let listeners = listeners.clone();
            thread::Builder::new()
                .name("swarm-background".into())
                .spawn(move || loop {
                    let Ok(task) = ({ rx.lock().unwrap().recv() }) else {
                        break;
                    };
                    {
                        let mut s = task.state.lock().unwrap();
                        if s.finished.is_some() {
                            continue;
                        }
                        s.status = Status::Running;
                    }
                    let result = catch_unwind(AssertUnwindSafe(|| runner(&task)))
                        .unwrap_or_else(|_| Err("background runner panicked".into()));
                    let (status, output) = match result {
                        Ok(s) => (Status::Completed, s),
                        Err(e) => (Status::Failed, e),
                    };
                    task.finish(status, output, &listeners);
                })
                .map_err(|e| e.to_string())?;
        }
        Ok(Self {
            tasks: Mutex::default(),
            queue,
            listeners,
        })
    }
    pub fn on_completion(&self, listener: impl Fn(&BackgroundTask) + Send + Sync + 'static) {
        self.listeners.lock().unwrap().push(Arc::new(listener));
    }
    pub fn spawn(&self, prompt: &str) -> Result<Arc<BackgroundTask>, String> {
        if prompt.trim().is_empty() {
            return Err("prompt is required".into());
        }
        let mut tasks = self.tasks.lock().unwrap();
        let task = Arc::new(BackgroundTask {
            id: format!("bg_{}", tasks.len() + 1),
            prompt: prompt.into(),
            started: Instant::now(),
            state: Mutex::new(State {
                status: Status::Pending,
                output: String::new(),
                finished: None,
            }),
            changed: Condvar::new(),
        });
        self.queue
            .send(task.clone())
            .map_err(|_| "background workers unavailable")?;
        tasks.insert(task.id.clone(), task.clone());
        Ok(task)
    }
    pub fn all(&self) -> Vec<Arc<BackgroundTask>> {
        self.tasks.lock().unwrap().values().cloned().collect()
    }
    pub fn get(&self, id: &str) -> Result<Arc<BackgroundTask>, String> {
        self.tasks
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .ok_or_else(|| format!("no task with id '{id}'"))
    }
    /// In-flight runners may observe cancellation through the task snapshot.
    pub fn stop(&self, id: &str) -> Result<bool, String> {
        Ok(self
            .get(id)?
            .finish(Status::Cancelled, String::new(), &self.listeners))
    }
    pub fn tools(&self) -> [BackgroundTool<'_>; 4] {
        [
            Operation::Spawn,
            Operation::List,
            Operation::Output,
            Operation::Stop,
        ]
        .map(|op| BackgroundTool { registry: self, op })
    }
}

#[derive(Clone, Copy)]
enum Operation {
    Spawn,
    List,
    Output,
    Stop,
}
pub struct BackgroundTool<'a> {
    registry: &'a BackgroundRegistry,
    op: Operation,
}
impl Tool for BackgroundTool<'_> {
    fn definition(&self) -> ToolDefinition {
        let id = json!({"type":"object","properties":{"id":{"type":"string"}},"required":["id"]});
        let (name, description, parameters) = match self.op {
            Operation::Spawn => (
                "background_spawn",
                "Queue a prompt and return its task id immediately.",
                json!({"type":"object","properties":{"prompt":{"type":"string"}},"required":["prompt"]}),
            ),
            Operation::List => (
                "background_list",
                "List tasks, optionally filtering by status.",
                json!({"type":"object","properties":{"status":{"type":"string","enum":["PENDING","RUNNING","COMPLETED","FAILED","CANCELLED"]}}}),
            ),
            Operation::Output => (
                "background_output",
                "Get the current status and output of a task.",
                id,
            ),
            Operation::Stop => ("background_stop", "Cancel a pending or running task.", id),
        };
        ToolDefinition {
            name: name.into(),
            description: description.into(),
            parameters,
        }
    }
    fn invoke(&self, args: &Map<String, Value>) -> Result<String, String> {
        let arg = |name: &str| {
            args.get(name)
                .and_then(Value::as_str)
                .filter(|v| !v.trim().is_empty())
                .ok_or_else(|| format!("{name} is required"))
        };
        let run = || match self.op {
            Operation::Spawn => Ok(json!({"id":self.registry.spawn(arg("prompt")?)?.id})),
            Operation::List => {
                let filter = args
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_uppercase();
                if !matches!(
                    filter.as_str(),
                    "" | "PENDING" | "RUNNING" | "COMPLETED" | "FAILED" | "CANCELLED"
                ) {
                    return Err(format!("unknown status {filter}"));
                }
                let rows: Vec<_> = self
                    .registry
                    .all()
                    .into_iter()
                    .filter_map(|task| {
                        let (status, _, age) = task.snapshot();
                        let status = json!(status);
                        (filter.is_empty() || status == filter).then(
                            || json!({"id":task.id,"status":status,"age_seconds":age.as_secs()}),
                        )
                    })
                    .collect();
                Ok(json!(rows))
            }
            Operation::Output => {
                let task = self.registry.get(arg("id")?)?;
                let (status, output, age) = task.snapshot();
                Ok(
                    json!({"id":task.id,"status":status,"output":output,"age_seconds":age.as_secs()}),
                )
            }
            Operation::Stop => Ok(json!({"cancelled":self.registry.stop(arg("id")?)?})),
        };
        Ok(match run() {
            Ok(value) => value.to_string(),
            Err(e) => format!("Error: {e}"),
        })
    }
}
