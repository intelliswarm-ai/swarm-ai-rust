use swarm_ai::{
    context::ModelContext,
    memory::{InMemoryMemory, Memory},
};
#[test]
fn ranking_scoping_recency_and_eviction() {
    let store = InMemoryMemory::new(3.try_into().unwrap());
    for (id, text) in [
        ("x:a", "noise"),
        ("x:a", "battery storage"),
        ("y:b", "STORAGE only"),
        ("x:c", "battery only"),
    ] {
        store.save(Some(id), text.into(), Default::default());
    }
    let hits = store.search("please use battery battery storage", 10);
    assert_eq!(
        hits.iter().map(|e| e.content.as_str()).collect::<Vec<_>>(),
        ["battery storage", "battery only", "STORAGE only"]
    );
    assert_eq!(
        store
            .search_by_agent_prefix("battery storage", "x:", 10)
            .len(),
        2
    );
    assert_eq!(store.recent(Some("x:a"), 3).len(), 1);
    assert_eq!(store.search("Y", 1)[0].content, "battery only");
    store.clear_for_agent("x:a");
    assert_eq!(store.len(), 2);
    store.clear();
    assert!(store.is_empty());
}

#[test]
fn concurrent_saves_respect_capacity() {
    let store = InMemoryMemory::new(7.try_into().unwrap());
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                for i in 0..100 {
                    store.save(Some("one"), i.to_string(), Default::default());
                }
            });
        }
    });
    assert_eq!(store.len(), 7);
    assert_eq!(store.recent(None, 99).len(), 7);
}

#[test]
fn model_table_sets_memory_budget_before_injection() {
    assert_eq!(
        ModelContext::for_model("GPT-4O-MINI").memory_chars(),
        25_600
    );
    assert_eq!(ModelContext::for_model("unknown").memory_chars(), 3200);
    assert_eq!(ModelContext::for_model("llama3.2").tokens, 128000);
}
