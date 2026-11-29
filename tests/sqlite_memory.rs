use serde_json::{json, Map};
use swarm_ai::{memory::AgentMemory, sqlite_memory::SqliteMemory};

#[test]
fn reopens_ranked_scoped_rows_and_deletes_by_agent() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history/db");
    let a = SqliteMemory::open(&path).unwrap();
    let b = SqliteMemory::with_options(&path, false, 0).unwrap();
    for (id, text) in [
        ("team%_1", "Äpfel forecast"),
        ("teamXY", "forecast"),
        ("team%_2", "Äpfel"),
    ] {
        a.remember(
            Some(id),
            text.into(),
            json!({"source":"report"}).as_object().unwrap().clone(),
        )
        .unwrap();
    }
    let hits = b
        .search_by_agent_prefix("äpfel forecast", "team%_", 3)
        .unwrap();
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].content, "Äpfel forecast");
    assert_eq!(hits[0].metadata["source"], "report");
    assert_eq!(b.history(Some("teamXY"), 5).unwrap().len(), 1);
    assert_eq!(a.clear_for_agent("team%_1").unwrap(), 1);
    assert_eq!(b.entry_count().unwrap(), 2);
    assert_eq!(b.clear().unwrap(), 2);
}

#[test]
fn trims_old_rows_across_connections() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db");
    for _ in 0..2 {
        let db = SqliteMemory::with_options(&path, true, 3).unwrap();
        for n in 0..100 {
            db.remember(None, n.to_string(), Map::new()).unwrap();
        }
    }
    let db = SqliteMemory::open(path).unwrap();
    assert_eq!(db.entry_count().unwrap(), 3);
    assert_eq!(db.history(None, 1).unwrap()[0].content, "99");
}
