use std::{
    cell::Cell,
    time::{Duration, SystemTime},
};
use swarm_ai::{
    checkpoint::{Checkpoint, CheckpointSaver, InMemoryCheckpointSaver},
    graph::{SwarmGraph, END, START},
    state::{Channel, StateSchema, Update},
};

#[test]
fn failed_action_resumes_without_replaying_committed_nodes_or_routes() {
    let starts = Cell::new(0);
    let routes = Cell::new(0);
    let attempts = Cell::new(0);
    let mut graph = SwarmGraph::new(StateSchema::default().channel("count", Channel::counter()));
    graph
        .add_node("first", |_| {
            starts.set(starts.get() + 1);
            Ok([("count".into(), 1.into())].into_iter().collect())
        })
        .unwrap();
    graph
        .add_node("second", |s| {
            attempts.set(attempts.get() + 1);
            assert_eq!(s.get::<u64>("count")?, 1);
            if attempts.get() == 1 {
                Err("temporary".into())
            } else {
                Ok([("count".into(), 1.into())].into_iter().collect())
            }
        })
        .unwrap();
    graph.add_edge(START, "first").unwrap();
    graph
        .add_conditional_edge("first", |_| {
            routes.set(routes.get() + 1);
            Ok("second".into())
        })
        .unwrap();
    graph.add_edge("second", END).unwrap();
    let graph = graph.compile().unwrap();
    let mut store = InMemoryCheckpointSaver::default();
    assert!(graph
        .run_checkpointed("run", Update::new(), 2, &mut store)
        .err()
        .unwrap()
        .contains("temporary"));
    let saved = store.latest("run").unwrap().unwrap();
    assert_eq!(saved.completed_node(), Some("first"));
    assert_eq!(saved.next_node.as_deref(), Some("second"));
    let mut restored = InMemoryCheckpointSaver::default();
    restored
        .save(serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap())
        .unwrap();
    assert!(graph.resume("run", 1, &mut restored).is_err());
    for _ in 0..2 {
        let run = graph.resume("run", 2, &mut restored).unwrap();
        assert_eq!(run.visited, ["first", "second"]);
        assert_eq!(run.state.get::<u64>("count").unwrap(), 2);
    }
    assert_eq!((starts.get(), routes.get(), attempts.get()), (1, 1, 2));
    assert_eq!(restored.history("run").unwrap().len(), 2);
}

#[test]
fn store_orders_replaces_and_isolates_workflow_history() {
    let mut store = InMemoryCheckpointSaver::default();
    for (workflow, id, seconds) in [("a", "2", 4), ("a", "1", 1), ("a", "1", 2), ("b", "1", 7)] {
        store
            .save(Checkpoint {
                id: id.into(),
                workflow_id: workflow.into(),
                next_node: None,
                visited: vec![],
                state: Update::new(),
                timestamp: SystemTime::UNIX_EPOCH + Duration::from_secs(seconds),
                metadata: Update::new(),
            })
            .unwrap();
    }
    let history = store.history("a").unwrap();
    assert_eq!(history.len(), 2);
    assert_eq!(
        history[0].timestamp,
        SystemTime::UNIX_EPOCH + Duration::from_secs(2)
    );
    assert_eq!(store.latest("a").unwrap().unwrap().id, "2");
    store.delete("a").unwrap();
    assert!(store.latest("a").unwrap().is_none());
    assert!(store.latest("b").unwrap().is_some());
}
