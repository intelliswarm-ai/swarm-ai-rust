use postgres::{Client, NoTls};
use serde_json::{json, Map};
use swarm_ai::{memory::AgentMemory, postgres_memory::PostgresMemory};

#[test]
#[ignore = "requires SWARM_TEST_POSTGRES_URL pointing to a disposable PostgreSQL database"]
fn reads_java_rows_and_retains_ranked_scoped_history() {
    let config = std::env::var("SWARM_TEST_POSTGRES_URL").unwrap();
    let mut client = Client::connect(&config, NoTls).unwrap();
    client.batch_execute("CREATE TEMP TABLE swarmai_memory(id BIGSERIAL PRIMARY KEY, agent_id VARCHAR(255), content TEXT NOT NULL, metadata JSONB, created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP);
        INSERT INTO swarmai_memory(agent_id,content,metadata) VALUES ('team%:research','solar grid','{\"source\":\"java\"}'::jsonb),('teamX:research','solar grid',NULL);").unwrap();
    let db = PostgresMemory::with_client(client, false, 3).unwrap();
    db.remember(Some("team%:research"), "solar".into(), Map::new())
        .unwrap();
    let hits = db.search_by_agent_prefix("solar grid", "team%", 5).unwrap();
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].metadata["source"], json!("java"));
    assert_eq!(
        db.history(Some("teamX:research"), 1).unwrap()[0].content,
        "solar grid"
    );
    assert_eq!(db.clear_for_agent("teamX:research").unwrap(), 1);
    for n in 4..=200 {
        db.remember(None, n.to_string(), Map::new()).unwrap();
    }
    assert_eq!(db.entry_count().unwrap(), 3);
    assert_eq!(db.history(None, 1).unwrap()[0].content, "200");
    assert_eq!(db.clear().unwrap(), 3);
}
