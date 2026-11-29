//! Compile and run functional workflow graphs over immutable state.
use crate::checkpoint::{Checkpoint, CheckpointSaver};
use crate::state::{AgentState, StateSchema, Update};
use std::{
    collections::{btree_map::Entry, BTreeMap},
    sync::Arc,
};

pub const START: &str = "__START__";
pub const END: &str = "__END__";

type Action<'a> = Box<dyn Fn(&AgentState) -> Result<Update, String> + 'a>;
type Router<'a> = Box<dyn Fn(&AgentState) -> Result<String, String> + 'a>;
enum Edge<'a> {
    Direct(String),
    Conditional(Router<'a>),
    Branches(BTreeMap<String, String>, Router<'a>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodePhase {
    Before,
    After,
}
type NodeHook<'a> = Box<dyn Fn(&str, &AgentState) -> Result<Update, String> + 'a>;

pub struct SwarmGraph<'a> {
    hooks: Vec<(NodePhase, NodeHook<'a>)>,
    nodes: BTreeMap<String, Action<'a>>,
    edges: BTreeMap<String, Edge<'a>>,
    schema: Arc<StateSchema>,
}

impl<'a> SwarmGraph<'a> {
    pub fn new(schema: StateSchema) -> Self {
        Self {
            hooks: Vec::new(),
            nodes: BTreeMap::new(),
            edges: BTreeMap::new(),
            schema: Arc::new(schema),
        }
    }
    /// Hooks run in registration order. Each update is visible to subsequent hooks and routing.
    pub fn add_node_hook(
        &mut self,
        phase: NodePhase,
        hook: impl Fn(&str, &AgentState) -> Result<Update, String> + 'a,
    ) {
        self.hooks.push((phase, Box::new(hook)));
    }
    pub fn add_node(
        &mut self,
        name: &str,
        action: impl Fn(&AgentState) -> Result<Update, String> + 'a,
    ) -> Result<(), String> {
        if matches!(name, START | END | "") {
            return Err(format!("invalid node ID {name:?}"));
        }
        match self.nodes.entry(name.into()) {
            Entry::Vacant(e) => {
                e.insert(Box::new(action));
                Ok(())
            }
            Entry::Occupied(_) => Err(format!("duplicate node {name}")),
        }
    }
    pub fn add_edge(&mut self, from: &str, to: &str) -> Result<(), String> {
        self.insert_edge(from, Edge::Direct(to.into()))
    }
    pub fn add_conditional_edge(
        &mut self,
        from: &str,
        route: impl Fn(&AgentState) -> Result<String, String> + 'a,
    ) -> Result<(), String> {
        self.insert_edge(from, Edge::Conditional(Box::new(route)))
    }
    /// The router returns a branch label. Declared destinations are checked at compile time.
    pub fn add_branches<const N: usize>(
        &mut self,
        from: &str,
        branches: [(&str, &str); N],
        route: impl Fn(&AgentState) -> Result<String, String> + 'a,
    ) -> Result<(), String> {
        self.add_branch_routes(from, branches, route)
    }
    pub fn add_branch_routes<'b>(
        &mut self,
        from: &str,
        branches: impl IntoIterator<Item = (&'b str, &'b str)>,
        route: impl Fn(&AgentState) -> Result<String, String> + 'a,
    ) -> Result<(), String> {
        let mut targets = BTreeMap::new();
        for (label, to) in branches {
            if targets.insert(label.into(), to.into()).is_some() {
                return Err(format!("duplicate branch {label} from {from}"));
            }
        }
        if targets.is_empty() {
            return Err(format!("no branches from {from}"));
        }
        self.insert_edge(from, Edge::Branches(targets, Box::new(route)))
    }
    fn insert_edge(&mut self, from: &str, edge: Edge<'a>) -> Result<(), String> {
        match self.edges.entry(from.into()) {
            Entry::Vacant(e) => {
                e.insert(edge);
                Ok(())
            }
            Entry::Occupied(_) => Err(format!("multiple outgoing routes from {from}")),
        }
    }
    pub fn compile(self) -> Result<CompiledGraph<'a>, String> {
        for source in std::iter::once(START).chain(self.nodes.keys().map(String::as_str)) {
            if !self.edges.contains_key(source) {
                return Err(format!("missing outgoing route from {source}"));
            }
        }
        for (from, edge) in &self.edges {
            if from != START && !self.nodes.contains_key(from) {
                return Err(format!("unknown edge source {from}"));
            }
            let check = |to: &str| {
                if to != END && !self.nodes.contains_key(to) {
                    Err(format!("unknown destination {to} from {from}"))
                } else {
                    Ok(())
                }
            };
            match edge {
                Edge::Direct(to) => check(to)?,
                Edge::Branches(targets, _) => {
                    for to in targets.values() {
                        check(to)?;
                    }
                }
                Edge::Conditional(_) => {}
            }
        }
        Ok(CompiledGraph(self))
    }
}

pub struct CompiledGraph<'a>(SwarmGraph<'a>);
pub struct GraphRun {
    pub state: AgentState,
    pub visited: Vec<String>,
}
impl CompiledGraph<'_> {
    /// Renders declared topology without invoking nodes or conditional routers.
    pub fn mermaid(&self) -> String {
        use std::fmt::Write;
        let mut diagram =
            String::from("flowchart TD\n    start_node([Start])\n    end_node([End])\n");
        let mut ids = BTreeMap::from([
            (START, "start_node".to_owned()),
            (END, "end_node".to_owned()),
        ]);
        for (index, name) in self.0.nodes.keys().enumerate() {
            let id = format!("n{index}");
            writeln!(diagram, "    {id}[\"{}\"]", crate::diagram::label(name)).unwrap();
            ids.insert(name, id);
        }
        for (from, edge) in &self.0.edges {
            let id = &ids[from.as_str()];
            match edge {
                Edge::Direct(to) => writeln!(diagram, "    {id} --> {}", ids[to.as_str()]).unwrap(),
                Edge::Branches(targets, _) => {
                    for (label, to) in targets {
                        writeln!(
                            diagram,
                            "    {id} -->|\"{}\"| {}",
                            crate::diagram::label(label),
                            ids[to.as_str()]
                        )
                        .unwrap();
                    }
                }
                Edge::Conditional(_) => {
                    writeln!(diagram, "    {id} -.-> dynamic_{id}{{Dynamic route}}").unwrap()
                }
            }
        }
        diagram
    }
    pub fn run(&self, inputs: Update, max_steps: usize) -> Result<GraphRun, String> {
        let state = AgentState::new(self.0.schema.clone(), inputs)?;
        let next = self.route(START, &state)?;
        self.execute(
            GraphRun {
                state,
                visited: Vec::new(),
            },
            next,
            max_steps,
            |_, _| Ok(()),
        )
    }

    /// Saves the initial state and the result of each successful node and routing decision.
    /// A workflow ID identifies one run. Resume an existing run or delete its history to reuse the ID.
    pub fn run_checkpointed(
        &self,
        workflow_id: &str,
        inputs: Update,
        max_steps: usize,
        store: &mut dyn CheckpointSaver,
    ) -> Result<GraphRun, String> {
        if store.latest(workflow_id)?.is_some() {
            return Err(format!("workflow {workflow_id} already has a checkpoint"));
        }
        let state = AgentState::new(self.0.schema.clone(), inputs)?;
        let next = self.route(START, &state)?;
        let run = GraphRun {
            state,
            visited: Vec::new(),
        };
        save_checkpoint(store, workflow_id, &run, &next)?;
        self.execute(run, next, max_steps, |run, next| {
            save_checkpoint(store, workflow_id, run, next)
        })
    }

    /// The step limit includes nodes completed before the checkpoint.
    pub fn resume(
        &self,
        workflow_id: &str,
        max_steps: usize,
        store: &mut dyn CheckpointSaver,
    ) -> Result<GraphRun, String> {
        let snapshot = store
            .latest(workflow_id)?
            .ok_or_else(|| format!("no checkpoint for workflow {workflow_id}"))?;
        let run = GraphRun {
            state: AgentState::new(self.0.schema.clone(), snapshot.state)?,
            visited: snapshot.visited,
        };
        self.execute(
            run,
            snapshot.next_node.unwrap_or_else(|| END.into()),
            max_steps,
            |run, next| save_checkpoint(store, workflow_id, run, next),
        )
    }

    fn route(&self, current: &str, state: &AgentState) -> Result<String, String> {
        let next = match &self.0.edges[current] {
            Edge::Direct(to) => to.clone(),
            Edge::Branches(targets, router) => {
                let label = router(state).map_err(|e| format!("route from {current}: {e}"))?;
                targets
                    .get(&label)
                    .ok_or_else(|| format!("unknown branch {label} from {current}"))?
                    .clone()
            }
            Edge::Conditional(router) => {
                router(state).map_err(|e| format!("route from {current}: {e}"))?
            }
        };
        if next != END && !self.0.nodes.contains_key(&next) {
            return Err(format!("unknown destination {next} from {current}"));
        }
        Ok(next)
    }

    fn apply_hooks(
        &self,
        phase: NodePhase,
        node: &str,
        state: &mut AgentState,
    ) -> Result<(), String> {
        for (at, hook) in &self.0.hooks {
            if *at == phase {
                let update =
                    hook(node, state).map_err(|e| format!("{phase:?} hook for {node}: {e}"))?;
                if !update.is_empty() {
                    *state = state
                        .updated(update)
                        .map_err(|e| format!("{phase:?} hook for {node}: {e}"))?;
                }
            }
        }
        Ok(())
    }

    fn execute(
        &self,
        mut run: GraphRun,
        mut next: String,
        max_steps: usize,
        mut saved: impl FnMut(&GraphRun, &str) -> Result<(), String>,
    ) -> Result<GraphRun, String> {
        while next != END {
            if run.visited.len() >= max_steps {
                return Err(format!(
                    "graph reached its limit of {max_steps} steps before {next}"
                ));
            }
            let action = self
                .0
                .nodes
                .get(&next)
                .ok_or_else(|| format!("missing graph node {next}"))?;
            self.apply_hooks(NodePhase::Before, &next, &mut run.state)?;
            let update = action(&run.state).map_err(|e| format!("node {next}: {e}"))?;
            run.state = run
                .state
                .updated(update)
                .map_err(|e| format!("node {next}: {e}"))?;
            self.apply_hooks(NodePhase::After, &next, &mut run.state)?;
            let following = self.route(&next, &run.state)?;
            run.visited.push(next);
            next = following;
            saved(&run, &next)?;
        }
        Ok(run)
    }
}

fn save_checkpoint(
    store: &mut dyn CheckpointSaver,
    workflow_id: &str,
    run: &GraphRun,
    next: &str,
) -> Result<(), String> {
    store.save(Checkpoint {
        id: format!("{}:{}", workflow_id, run.visited.len()),
        workflow_id: workflow_id.into(),
        next_node: (next != END).then(|| next.into()),
        visited: run.visited.clone(),
        state: run.state.data().clone(),
        timestamp: std::time::SystemTime::now(),
        metadata: Update::new(),
    })
}
