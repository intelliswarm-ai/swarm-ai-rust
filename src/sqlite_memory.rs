//! Relational agent memory backed by a local SQLite database.
use crate::memory::{keywords, AgentMemory, MemoryEntry};
use rusqlite::{
    functions::FunctionFlags, params, params_from_iter, types::Value as SqlValue, Connection, Row,
};
use serde_json::{Map, Value};
use std::{
    path::Path,
    sync::Mutex,
    time::{Duration, UNIX_EPOCH},
};

const COLUMNS: &str =
    "agent_id, content, metadata, CAST(round(unixepoch(created_at, 'subsec') * 1000) AS INTEGER)";
const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS swarmai_memory (
    id INTEGER PRIMARY KEY, agent_id TEXT, content TEXT NOT NULL, metadata TEXT,
    created_at TIMESTAMP NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f', 'now'))
);
CREATE INDEX IF NOT EXISTS idx_swarmai_memory_agent ON swarmai_memory(agent_id);
CREATE INDEX IF NOT EXISTS idx_swarmai_memory_created ON swarmai_memory(created_at DESC);";

pub struct SqliteMemory {
    connection: Mutex<Connection>,
    max_entries: usize,
}
impl SqliteMemory {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, String> {
        Self::with_options(path, true, 100_000)
    }

    /// Set max_entries to zero for unlimited retention. Disable initialization for an existing schema.
    pub fn with_options(
        path: impl AsRef<Path>,
        initialize: bool,
        max_entries: usize,
    ) -> Result<Self, String> {
        let path = path.as_ref();
        if initialize {
            if let Some(dir) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
                std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            }
        }
        let connection = Connection::open(path).map_err(|e| e.to_string())?;
        connection
            .create_scalar_function(
                "swarm_lower",
                1,
                FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
                |ctx| Ok(ctx.get::<String>(0)?.to_lowercase()),
            )
            .map_err(|e| e.to_string())?;
        if initialize {
            connection
                .execute_batch(SCHEMA)
                .map_err(|e| e.to_string())?;
        }
        Ok(Self {
            connection: Mutex::new(connection),
            max_entries,
        })
    }
    pub fn search_by_agent_prefix(
        &self,
        query: &str,
        prefix: &str,
        limit: usize,
    ) -> Result<Vec<MemoryEntry>, String> {
        if query.trim().is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let lower = query.to_lowercase();
        let mut words = keywords(&lower);
        if words.is_empty() {
            words.push(&lower);
        }
        let score = vec!["(instr(swarm_lower(content), ?) > 0)"; words.len()].join(" + ");
        let sql=format!("SELECT {COLUMNS}, {score} AS relevance FROM swarmai_memory WHERE (? = '' OR instr(agent_id, ?) = 1) AND relevance > 0 ORDER BY relevance DESC, created_at DESC, id DESC LIMIT ?");
        let mut args: Vec<SqlValue> = words.into_iter().map(|s| s.to_owned().into()).collect();
        args.extend([
            prefix.to_owned().into(),
            prefix.to_owned().into(),
            sql_limit(limit).into(),
        ]);
        self.query(&sql, args)
    }
    fn query(&self, sql: &str, args: Vec<SqlValue>) -> Result<Vec<MemoryEntry>, String> {
        let connection = self.connection.lock().unwrap();
        let mut stmt = connection.prepare(sql).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params_from_iter(args), read_entry)
            .map_err(|e| e.to_string())?;
        rows.collect::<rusqlite::Result<_>>()
            .map_err(|e| e.to_string())
    }
    pub fn clear(&self) -> rusqlite::Result<usize> {
        self.connection
            .lock()
            .unwrap()
            .execute("DELETE FROM swarmai_memory", [])
    }
    pub fn clear_for_agent(&self, agent: &str) -> rusqlite::Result<usize> {
        self.connection
            .lock()
            .unwrap()
            .execute("DELETE FROM swarmai_memory WHERE agent_id=?", [agent])
    }
}

fn sql_limit(n: usize) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}
fn read_entry(row: &Row<'_>) -> rusqlite::Result<MemoryEntry> {
    let metadata = match row.get::<_, Option<String>>(2)? {
        None => Map::new(),
        Some(text) => serde_json::from_str(&text).map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(2, rusqlite::types::Type::Text, Box::new(e))
        })?,
    };
    let millis: i64 = row.get(3)?;
    let duration = Duration::from_millis(millis.unsigned_abs());
    Ok(MemoryEntry {
        agent_id: row.get(0)?,
        content: row.get(1)?,
        metadata,
        timestamp: if millis < 0 {
            UNIX_EPOCH - duration
        } else {
            UNIX_EPOCH + duration
        },
    })
}
impl AgentMemory for SqliteMemory {
    fn remember(
        &self,
        agent: Option<&str>,
        content: String,
        metadata: Map<String, Value>,
    ) -> Result<(), String> {
        let mut connection = self.connection.lock().unwrap();
        let tx = connection.transaction().map_err(|e| e.to_string())?;
        tx.execute(
            "INSERT INTO swarmai_memory(agent_id,content,metadata) VALUES (?,?,?)",
            params![agent, content, Value::Object(metadata).to_string()],
        )
        .map_err(|e| e.to_string())?;
        // Use the persisted insertion sequence so retention also runs across short-lived connections.
        if self.max_entries > 0 && tx.last_insert_rowid() % 200 == 0 {
            tx.execute("DELETE FROM swarmai_memory WHERE id <= (SELECT id FROM swarmai_memory ORDER BY id DESC LIMIT 1 OFFSET ?)",[sql_limit(self.max_entries)]).map_err(|e|e.to_string())?;
        }
        tx.commit().map_err(|e| e.to_string())
    }
    fn history(&self, agent: Option<&str>, limit: usize) -> Result<Vec<MemoryEntry>, String> {
        let sql=format!("SELECT {COLUMNS} FROM swarmai_memory WHERE (?1 IS NULL OR agent_id=?1) ORDER BY created_at DESC,id DESC LIMIT ?2");
        self.query(
            &sql,
            vec![
                agent
                    .map(|s| SqlValue::Text(s.into()))
                    .unwrap_or(SqlValue::Null),
                sql_limit(limit).into(),
            ],
        )
    }
    fn entry_count(&self) -> Result<usize, String> {
        self.connection
            .lock()
            .unwrap()
            .query_row("SELECT count(*) FROM swarmai_memory", [], |r| r.get(0))
            .map_err(|e| e.to_string())
    }
    fn recall(&self, query: &str, limit: usize) -> Result<Vec<MemoryEntry>, String> {
        self.search_by_agent_prefix(query, "", limit)
    }
}
