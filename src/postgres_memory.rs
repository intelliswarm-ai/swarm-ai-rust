//! PostgreSQL agent memory using the swarmai_memory schema from Java JdbcMemory.
use crate::memory::{keywords, AgentMemory, MemoryEntry};
use postgres::{Client, NoTls, Row};
use serde_json::{Map, Value};
use std::sync::Mutex;

const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS swarmai_memory (
    id BIGSERIAL PRIMARY KEY, agent_id VARCHAR(255), content TEXT NOT NULL,
    metadata JSONB, created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP);
    CREATE INDEX IF NOT EXISTS idx_swarmai_memory_agent ON swarmai_memory(agent_id);
    CREATE INDEX IF NOT EXISTS idx_swarmai_memory_created ON swarmai_memory(created_at DESC);";

pub struct PostgresMemory {
    client: Mutex<Client>,
    max_entries: i64,
}
impl PostgresMemory {
    /// Connect using a local socket or a plaintext PostgreSQL connection.
    pub fn connect(config: &str) -> Result<Self, postgres::Error> {
        Self::with_client(Client::connect(config, NoTls)?, true, 100_000)
    }
    /// Accepts an established connection, including clients configured with TLS.
    pub fn with_client(
        mut client: Client,
        initialize: bool,
        max_entries: usize,
    ) -> Result<Self, postgres::Error> {
        if initialize {
            client.batch_execute(SCHEMA)?;
        }
        Ok(Self {
            client: Mutex::new(client),
            max_entries: limit(max_entries),
        })
    }
    pub fn clear(&self) -> Result<u64, postgres::Error> {
        self.client
            .lock()
            .unwrap()
            .execute("DELETE FROM swarmai_memory", &[])
    }
    pub fn clear_for_agent(&self, id: &str) -> Result<u64, postgres::Error> {
        self.client
            .lock()
            .unwrap()
            .execute("DELETE FROM swarmai_memory WHERE agent_id=$1", &[&id])
    }
    pub fn search_by_agent_prefix(
        &self,
        query: &str,
        prefix: &str,
        n: usize,
    ) -> Result<Vec<MemoryEntry>, String> {
        if n == 0 || query.trim().is_empty() {
            return Ok(Vec::new());
        }
        let query = query.to_lowercase();
        let mut words = keywords(&query);
        if words.is_empty() {
            words.push(&query);
        }
        let rows = self
            .client
            .lock()
            .unwrap()
            .query(
                "SELECT agent_id,content,metadata,created_at FROM swarmai_memory
             CROSS JOIN LATERAL (SELECT count(*) AS score FROM unnest($1::text[]) AS q(word)
                                 WHERE strpos(lower(content),word)>0) AS matches
             WHERE score>0 AND ($2::text='' OR starts_with(agent_id,$2))
             ORDER BY score DESC,created_at DESC,id DESC LIMIT $3",
                &[&words, &prefix, &limit(n)],
            )
            .map_err(|e| e.to_string())?;
        rows.iter().map(decode).collect()
    }
}
fn limit(n: usize) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}
fn decode(row: &Row) -> Result<MemoryEntry, String> {
    let metadata: Option<Value> = row.try_get(2).map_err(|e| e.to_string())?;
    let metadata = match metadata {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(m)) => m,
        _ => return Err("memory metadata must be a JSON object".into()),
    };
    Ok(MemoryEntry {
        agent_id: row.try_get(0).map_err(|e| e.to_string())?,
        content: row.try_get(1).map_err(|e| e.to_string())?,
        metadata,
        timestamp: row.try_get(3).map_err(|e| e.to_string())?,
    })
}
impl AgentMemory for PostgresMemory {
    fn history(&self, agent: Option<&str>, n: usize) -> Result<Vec<MemoryEntry>, String> {
        self.client.lock().unwrap().query("SELECT agent_id,content,metadata,created_at FROM swarmai_memory WHERE ($1::varchar IS NULL OR agent_id=$1) ORDER BY created_at DESC,id DESC LIMIT $2",&[&agent,&limit(n)]).map_err(|e|e.to_string())?.iter().map(decode).collect()
    }
    fn entry_count(&self) -> Result<usize, String> {
        let n: i64 = self
            .client
            .lock()
            .unwrap()
            .query_one("SELECT count(*) FROM swarmai_memory", &[])
            .map_err(|e| e.to_string())?
            .get(0);
        usize::try_from(n).map_err(|e| e.to_string())
    }
    fn recall(&self, query: &str, n: usize) -> Result<Vec<MemoryEntry>, String> {
        self.search_by_agent_prefix(query, "", n)
    }
    fn remember(
        &self,
        agent: Option<&str>,
        content: String,
        metadata: Map<String, Value>,
    ) -> Result<(), String> {
        let mut client = self.client.lock().unwrap();
        let mut tx = client.transaction().map_err(|e| e.to_string())?;
        let id:i64=tx.query_one("INSERT INTO swarmai_memory(agent_id,content,metadata,created_at) VALUES($1,$2,$3,now() AT TIME ZONE 'UTC') RETURNING id",&[&agent,&content,&Value::Object(metadata)]).map_err(|e|e.to_string())?.get(0);
        if self.max_entries > 0 && id % 200 == 0 {
            tx.execute("DELETE FROM swarmai_memory WHERE id <= (SELECT id FROM swarmai_memory ORDER BY id DESC LIMIT 1 OFFSET $1)",&[&self.max_entries]).map_err(|e|e.to_string())?;
        }
        tx.commit().map_err(|e| e.to_string())
    }
}
