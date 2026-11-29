//! SQLite FTS5 transcript index shared with the Java SessionIndex.
use crate::llm::{Tool, ToolDefinition};
use rusqlite::{params, Connection};
use serde_json::{json, Map, Value};
use std::{path::Path, sync::Mutex};

pub struct SessionIndex {
    db: Mutex<Connection>,
}

pub struct Turn<'a> {
    pub role: &'a str,
    pub content: &'a str,
    pub timestamp: Option<&'a str>,
}

#[derive(Debug)]
pub struct SearchHit {
    pub session_id: String,
    pub agent_id: String,
    pub role: String,
    pub content: String,
    pub timestamp: String,
    pub snippet: String,
    pub rank: f64,
}

impl SessionIndex {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, String> {
        let path = path.as_ref();
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let db = Connection::open(path).map_err(|e| e.to_string())?;
        db.execute_batch("CREATE VIRTUAL TABLE IF NOT EXISTS session_turns USING fts5(session_id UNINDEXED, agent_id UNINDEXED, role UNINDEXED, content, timestamp UNINDEXED)").map_err(|e|e.to_string())?;
        Ok(Self { db: Mutex::new(db) })
    }

    pub fn add_turns(
        &self,
        session: &str,
        agent: Option<&str>,
        turns: &[Turn<'_>],
    ) -> rusqlite::Result<()> {
        if turns.is_empty() {
            return Ok(());
        }
        let mut db = self.db.lock().unwrap();
        let tx = db.transaction()?;
        {
            let mut insert=tx.prepare("INSERT INTO session_turns(session_id,agent_id,role,content,timestamp) VALUES (?1,?2,?3,?4,coalesce(?5,strftime('%Y-%m-%dT%H:%M:%fZ','now')))")?;
            for turn in turns {
                insert.execute(params![
                    session,
                    agent.unwrap_or_default(),
                    turn.role,
                    turn.content,
                    turn.timestamp
                ])?;
            }
        }
        tx.commit()
    }
    pub fn search(
        &self,
        query: &str,
        agent: Option<&str>,
        limit: i64,
    ) -> rusqlite::Result<Vec<SearchHit>> {
        let db = self.db.lock().unwrap();
        let mut stmt=db.prepare("SELECT session_id,agent_id,role,content,timestamp,snippet(session_turns,3,'<b>','</b>','…',16),bm25(session_turns) AS rank FROM session_turns WHERE session_turns MATCH ?1 AND (?2 IS NULL OR agent_id=?2) ORDER BY rank,rowid LIMIT ?3")?;
        let rows = stmt.query_map(
            params![query, agent, if limit <= 0 { 10 } else { limit }],
            |r| {
                Ok(SearchHit {
                    session_id: r.get(0)?,
                    agent_id: r.get(1)?,
                    role: r.get(2)?,
                    content: r.get(3)?,
                    timestamp: r.get(4)?,
                    snippet: r.get(5)?,
                    rank: r.get(6)?,
                })
            },
        )?;
        rows.collect()
    }
    pub fn total_turns(&self) -> rusqlite::Result<u64> {
        self.db
            .lock()
            .unwrap()
            .query_row("SELECT count(*) FROM session_turns", [], |row| row.get(0))
    }
    pub fn forget_session(&self, session: &str) -> rusqlite::Result<usize> {
        self.db
            .lock()
            .unwrap()
            .execute("DELETE FROM session_turns WHERE session_id=?1", [session])
    }
}

impl Tool for SessionIndex {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition{name:"session_search".into(),description:"Search indexed conversation transcripts for past decisions. Returns ranked snippets with their session and timestamp.".into(),parameters:json!({"type":"object","required":["query"],"properties":{"query":{"type":"string","description":"FTS5 query, including phrases, prefixes and boolean operators"},"agentId":{"type":"string"},"limit":{"type":"integer","default":5,"maximum":50}}})}
    }
    fn invoke(&self, args: &Map<String, Value>) -> Result<String, String> {
        let Some(query) = args
            .get("query")
            .and_then(Value::as_str)
            .filter(|q| !q.trim().is_empty())
        else {
            return Ok(json!({"ok":false,"error":"Missing or invalid 'query'"}).to_string());
        };
        let limit = args
            .get("limit")
            .and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()))
            .unwrap_or(5)
            .clamp(1, 50);
        let response = match self.search(query, args.get("agentId").and_then(Value::as_str), limit)
        {
            Ok(hits) => {
                let rows:Vec<_>=hits.into_iter().map(|h|json!({"sessionId":h.session_id,"agentId":h.agent_id,"role":h.role,"timestamp":h.timestamp,"snippet":h.snippet,"rank":h.rank})).collect();
                json!({"ok":true,"query":query,"hits":rows,"count":rows.len()})
            }
            Err(error) => json!({"ok":false,"error":format!("Search failed: {error}")}),
        };
        Ok(response.to_string())
    }
}
