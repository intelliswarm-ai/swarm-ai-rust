use super::*;
use crate::{
    graph::{SwarmGraph, END, START},
    state::{Channel, StateSchema, Update},
    TaskOutput,
};
use serde_json::Value as Json;
use std::{cell::RefCell, time::SystemTime};

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct StateSpec {
    channels: IndexMap<String, ChannelSpec>,
    allow_undeclared_keys: Option<bool>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct ChannelSpec {
    #[serde(rename = "type")]
    kind: String,
    default_value: Option<Json>,
}
impl StateSpec {
    fn schema(&self) -> Result<StateSchema, String> {
        let mut schema = if self.allow_undeclared_keys.unwrap_or(true) {
            StateSchema::permissive()
        } else {
            StateSchema::default()
        };
        for (id, ch) in &self.channels {
            let mut channel = match ch.kind.as_str() {
                "lastWriteWins" => Channel::replace(None),
                "counter" => Channel::counter(),
                "stringAppender" => Channel::string_appender(),
                "appender" => Channel::appender(true),
                other => return Err(format!("unknown state channel type {other}")),
            };
            if let Some(value) = &ch.default_value {
                channel = channel.with_default(value.clone());
            }
            schema = schema.channel(id, channel);
        }
        Ok(schema)
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct GraphSpec {
    nodes: IndexMap<String, Node>,
    edges: Vec<Edge>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Node {
    agent: String,
    task: String,
    expected_output: Option<String>,
    #[serde(default)]
    writes: Update,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edge {
    from: String,
    to: Option<String>,
    conditional: Option<Vec<Branch>>,
}
#[derive(Deserialize)]
#[serde(untagged)]
enum Branch {
    When {
        when: String,
        to: String,
    },
    Default {
        #[serde(rename = "default")]
        target: String,
    },
}
struct Condition {
    key: String,
    op: String,
    value: Json,
}
impl Condition {
    fn parse(expr: &str) -> Result<Self, String> {
        for op in ["==", "!=", "<=", ">=", "<", ">"] {
            if let Some((key, value)) = expr.split_once(op) {
                let key = key.trim();
                if key.is_empty() || !key.chars().all(|c| c.is_alphanumeric() || c == '_') {
                    break;
                }
                let raw = value.trim();
                let value =
                    if let Some(text) = raw.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')) {
                        Json::String(text.into())
                    } else {
                        serde_json::from_str(raw)
                            .map_err(|_| format!("invalid graph comparison literal {raw}"))?
                    };
                return Ok(Self {
                    key: key.into(),
                    op: op.into(),
                    value,
                });
            }
        }
        Err(format!("unsupported graph condition {expr}"))
    }
    fn matches(&self, state: &Update) -> Result<bool, String> {
        let a = state.get(&self.key).unwrap_or(&Json::Null);
        if self.op == "==" {
            return Ok(a == &self.value);
        }
        if self.op == "!=" {
            return Ok(a != &self.value);
        }
        let (a, b) = a
            .as_f64()
            .zip(self.value.as_f64())
            .ok_or_else(|| format!("numeric comparison requires numbers: {}", self.key))?;
        Ok(match self.op.as_str() {
            "<" => a < b,
            ">" => a > b,
            "<=" => a <= b,
            _ => a >= b,
        })
    }
}
fn endpoint(id: &str) -> &str {
    match id {
        "START" => START,
        "END" => END,
        _ => id,
    }
}
impl GraphSpec {
    pub(super) fn validate(&self, w: &Workflow) -> Result<(), String> {
        w.state.schema()?;
        if self.nodes.is_empty() {
            return Err("graph requires nodes".into());
        }
        let mut graph = SwarmGraph::new(StateSchema::default());
        for (id, node) in &self.nodes {
            if matches!(id.as_str(), "START" | "END")
                || node.task.trim().is_empty()
                || !w.agents.contains_key(&node.agent)
            {
                return Err(format!("invalid graph node {id} or agent {}", node.agent));
            }
            graph.add_node(id, |_| Ok(Update::new()))?;
        }
        self.edges(&mut graph)?;
        graph.compile().map(|_| ())
    }
    fn edges(&self, g: &mut SwarmGraph<'_>) -> Result<(), String> {
        for e in &self.edges {
            match (&e.to, &e.conditional) {
                (Some(to), None) => g.add_edge(endpoint(&e.from), endpoint(to))?,
                (None, Some(branches)) => {
                    let mut rules = Vec::new();
                    let mut fallback = None;
                    let mut targets = Vec::new();
                    for branch in branches {
                        if fallback.is_some() {
                            return Err("default graph branch must be last".into());
                        }
                        let target = match branch {
                            Branch::When { when, to } => {
                                rules.push((Condition::parse(when)?, endpoint(to).to_owned()));
                                to
                            }
                            Branch::Default { target } => {
                                fallback = Some(endpoint(target).to_owned());
                                target
                            }
                        };
                        if target == "START"
                            || (target != "END" && !self.nodes.contains_key(target))
                        {
                            return Err(format!("unknown branch target {target}"));
                        }
                        let target = endpoint(target);
                        if !targets.contains(&target) {
                            targets.push(target);
                        }
                    }
                    let fallback = fallback.ok_or("conditional edge requires a default")?;
                    g.add_branch_routes(
                        endpoint(&e.from),
                        targets.into_iter().map(|t| (t, t)),
                        move |s| {
                            for (rule, to) in &rules {
                                if rule.matches(s.data())? {
                                    return Ok(to.clone());
                                }
                            }
                            Ok(fallback.clone())
                        },
                    )?;
                }
                _ => {
                    return Err(format!(
                        "edge {} requires one destination or a conditional",
                        e.from
                    ))
                }
            }
        }
        Ok(())
    }
    pub(super) fn run(
        &self,
        w: &Workflow,
        agents: &IndexMap<&str, ModelAgent<'_>>,
        inputs: &BTreeMap<String, String>,
    ) -> Result<SwarmOutput, String> {
        let started_at = SystemTime::now();
        let outputs = RefCell::new(Vec::new());
        let mut graph = SwarmGraph::new(w.state.schema()?);
        for (id, node) in &self.nodes {
            let agent = &agents[node.agent.as_str()];
            let outputs = &outputs;
            graph.add_node(id, move |s| {
                let prompt = format!(
                    "{}\nExpected output: {}\nCurrent workflow state:\n{}",
                    node.task,
                    node.expected_output
                        .as_deref()
                        .unwrap_or("a response to the task"),
                    Json::Object(s.data().clone())
                );
                let text = agent.run(&prompt)?.text;
                let mut update = node.writes.clone();
                for v in update.values_mut() {
                    if v.as_str() == Some("$output") {
                        *v = Json::String(text.clone());
                    }
                }
                outputs.borrow_mut().push(TaskOutput {
                    task_id: id.clone(),
                    result: Ok(text),
                });
                Ok(update)
            })?;
        }
        self.edges(&mut graph)?;
        let initial = inputs
            .iter()
            .map(|(k, v)| (k.clone(), Json::String(v.clone())))
            .collect();
        graph.compile()?.run(initial, 128)?;
        Ok(SwarmOutput {
            swarm_id: w.name.clone().unwrap_or_else(|| "graph".into()),
            task_outputs: outputs.into_inner(),
            started_at,
            ended_at: SystemTime::now(),
        })
    }
}
