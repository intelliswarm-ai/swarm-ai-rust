use serde_json::json;
use std::sync::Arc;
use swarm_ai::{
    graph::{SwarmGraph, END, START},
    state::{AgentState, Channel, StateSchema, Update},
};

#[test]
fn snapshot_updates_apply_reducers_atomically() {
    let schema = StateSchema::default()
        .channel("calls", Channel::counter())
        .channel("sources", Channel::appender(false))
        .channel("log", Channel::string_appender());
    let state = AgentState::new(
        Arc::new(schema),
        [("calls".into(), 4.into())].into_iter().collect(),
    )
    .unwrap();
    let next = state
        .updated(
            [
                ("calls".into(), 1.into()),
                ("sources".into(), json!(["a", "a"])),
                ("log".into(), "first".into()),
            ]
            .into_iter()
            .collect(),
        )
        .unwrap();
    let last = next
        .updated(
            [
                ("sources".into(), json!(["a", "b"])),
                ("log".into(), "second".into()),
            ]
            .into_iter()
            .collect(),
        )
        .unwrap();
    assert_eq!(state.get::<i64>("calls").unwrap(), 4);
    assert_eq!(last.get::<i64>("calls").unwrap(), 5);
    assert_eq!(last.get::<Vec<String>>("sources").unwrap(), ["a", "b"]);
    assert_eq!(last.get::<String>("log").unwrap(), "first\nsecond");
    assert!(last
        .updated(
            [("calls".into(), 1.into()), ("unknown".into(), true.into())]
                .into_iter()
                .collect()
        )
        .is_err());
    assert_eq!(last.get::<i64>("calls").unwrap(), 5);
}

#[test]
fn stale_and_invalid_routes_fail_before_visiting_the_destination() {
    let mut graph = SwarmGraph::new(StateSchema::permissive());
    graph.add_edge(START, "missing").unwrap();
    assert!(graph.compile().err().unwrap().contains("missing"));
    let mut graph = SwarmGraph::new(StateSchema::permissive());
    graph
        .add_conditional_edge(START, |_| Ok("missing".into()))
        .unwrap();
    let graph = graph.compile().unwrap();
    assert!(graph
        .run(Update::new(), 1)
        .err()
        .unwrap()
        .contains("missing"));
}

#[test]
fn cyclic_graph_counts_steps_and_keeps_runs_independent() {
    let mut graph = SwarmGraph::new(StateSchema::default().channel("n", Channel::counter()));
    graph
        .add_node("count", |_| {
            Ok([("n".into(), 1.into())].into_iter().collect())
        })
        .unwrap();
    graph.add_edge(START, "count").unwrap();
    graph
        .add_conditional_edge("count", |s| {
            Ok(if s.get::<i64>("n")? == 3 {
                END
            } else {
                "count"
            }
            .into())
        })
        .unwrap();
    let compiled = graph.compile().unwrap();
    assert!(compiled
        .run(Update::new(), 2)
        .err()
        .unwrap()
        .contains("limit"));
    for _ in 0..2 {
        let run = compiled.run(Update::new(), 3).unwrap();
        assert_eq!(run.visited, ["count", "count", "count"]);
        assert_eq!(run.state.get::<i64>("n").unwrap(), 3);
    }
}
