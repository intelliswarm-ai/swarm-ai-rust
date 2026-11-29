use swarm_ai::{
    checkpoint::{CheckpointSaver, InMemoryCheckpointSaver},
    graph::{NodePhase, SwarmGraph, END, START},
    state::{Channel, StateSchema, Update},
};

#[test]
fn hook_updates_reach_the_node_router_and_checkpoint_in_order() {
    let mut graph = SwarmGraph::new(StateSchema::default().channel("n", Channel::counter()));
    graph
        .add_node("work", |s| {
            assert_eq!(s.get::<i32>("n")?, 3);
            Ok([("n".into(), 4.into())].into_iter().collect())
        })
        .unwrap();
    graph.add_edge(START, "work").unwrap();
    graph
        .add_conditional_edge("work", |s| {
            assert_eq!(s.get::<i32>("n")?, 15);
            Ok(END.into())
        })
        .unwrap();
    for (phase, prior, increment) in [
        (NodePhase::Before, 0, 1),
        (NodePhase::Before, 1, 2),
        (NodePhase::After, 7, 8),
    ] {
        graph.add_node_hook(phase, move |node, s| {
            assert_eq!(node, "work");
            assert_eq!(s.get::<i32>("n")?, prior);
            Ok([("n".into(), increment.into())].into_iter().collect())
        });
    }
    let mut store = InMemoryCheckpointSaver::default();
    graph
        .compile()
        .unwrap()
        .run_checkpointed("test", Update::new(), 1, &mut store)
        .unwrap();
    assert_eq!(store.latest("test").unwrap().unwrap().state["n"], 15);
}
