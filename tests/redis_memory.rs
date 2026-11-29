use serde_json::{json, Map};
use swarm_ai::{memory::AgentMemory, redis_memory::RedisMemory};

#[test]
#[ignore = "requires SWARM_TEST_REDIS_URL pointing to a disposable empty Redis database"]
fn retention_ranking_scoping_and_java_records() {
    let url = std::env::var("SWARM_TEST_REDIS_URL").unwrap();
    let mem = RedisMemory::new(&url, 4.try_into().unwrap()).unwrap();
    assert!(mem.is_empty().unwrap());
    let mut conn = redis::Client::open(url).unwrap().get_connection().unwrap();
    redis::cmd("ZADD")
        .arg("swarmai:memory:global")
        .arg(1)
        .arg("legacy facts [metadata:version=1]")
        .query::<i64>(&mut conn)
        .unwrap();
    assert_eq!(mem.recall("facts", 1).unwrap()[0].content, "legacy facts");
    for agent in ["unit*:alpha", "unitX:beta"] {
        mem.save(Some(agent), "solar grid", Map::new()).unwrap();
    }
    mem.save(
        Some("unit*:alpha"),
        "solar peaks",
        json!({"phase":"collect"}).as_object().unwrap().clone(),
    )
    .unwrap();
    mem.save(None, "grid update", Map::new()).unwrap();
    assert_eq!(mem.len().unwrap(), 4);
    assert_eq!(
        mem.recall("solar grid", 1).unwrap()[0].content,
        "solar grid"
    );
    let scoped = mem.search_by_agent_prefix("solar", "unit*", 5).unwrap();
    assert_eq!(scoped.len(), 2);
    assert!(scoped
        .iter()
        .all(|e| e.agent_id.as_deref() == Some("unit*:alpha")));
    assert!(scoped
        .iter()
        .any(|e| e.metadata.get("phase") == Some(&json!("collect"))));
    mem.clear_for_agent("unit*:alpha").unwrap();
    assert_eq!(mem.recall("solar", 5).unwrap().len(), 1);
    mem.clear().unwrap();
    assert!(mem.is_empty().unwrap());
}
