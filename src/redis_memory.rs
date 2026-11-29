//! Persistent agent memory using the Java Redis sorted-set keys and tagged members.
use crate::memory::{keywords, AgentMemory, MemoryEntry};
use redis::{Commands, Connection, RedisResult};
use serde_json::{json, Map, Value};
use std::{
    cmp::Reverse,
    collections::BTreeSet,
    num::NonZeroUsize,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const GLOBAL: &str = "swarmai:memory:global";
const PREFIX: &str = "swarmai:memory:agent:";

pub struct RedisMemory {
    client: redis::Client,
    capacity: i64,
}
impl RedisMemory {
    pub fn new(url: &str, capacity: NonZeroUsize) -> RedisResult<Self> {
        Ok(Self {
            client: redis::Client::open(url)?,
            capacity: i64::try_from(capacity.get())
                .unwrap_or(i64::MAX - 1)
                .min(i64::MAX - 1),
        })
    }
    pub fn save(
        &self,
        agent: Option<&str>,
        content: &str,
        metadata: Map<String, Value>,
    ) -> RedisResult<()> {
        // Java decodes c and m. The extra agent field keeps identical text from different agents independent.
        let member = if agent.is_none() && metadata.is_empty() {
            format!("\0{content}")
        } else {
            format!("\u{1}{}", json!({"c":content,"m":metadata,"a":agent}))
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        let mut pipe = redis::pipe();
        pipe.atomic();
        for key in std::iter::once(GLOBAL.to_owned()).chain(agent.map(|a| format!("{PREFIX}{a}"))) {
            pipe.cmd("ZADD")
                .arg(&key)
                .arg(now)
                .arg(&member)
                .ignore()
                .cmd("ZREMRANGEBYRANK")
                .arg(&key)
                .arg(0)
                .arg(-self.capacity - 1)
                .ignore();
        }
        pipe.query(&mut self.client.get_connection()?)
    }
    fn keys(conn: &mut Connection, prefix: &str) -> RedisResult<BTreeSet<String>> {
        let literal = format!("{PREFIX}{prefix}");
        let mut pattern = String::new();
        for c in literal.chars() {
            if matches!(c, '*' | '?' | '[' | ']' | '\\') {
                pattern.push('\\');
            }
            pattern.push(c);
        }
        pattern.push('*');
        let mut cursor = 0u64;
        let mut keys = BTreeSet::new();
        loop {
            let (next, batch): (u64, Vec<String>) = redis::cmd("SCAN")
                .arg(cursor)
                .arg("MATCH")
                .arg(&pattern)
                .arg("COUNT")
                .arg(500)
                .query(conn)?;
            keys.extend(batch.into_iter().filter(|k| k.starts_with(&literal)));
            if next == 0 {
                return Ok(keys);
            }
            cursor = next;
        }
    }
    pub fn recent(&self, agent: Option<&str>, limit: usize) -> RedisResult<Vec<MemoryEntry>> {
        if limit == 0 {
            return Ok(vec![]);
        }
        let key = agent
            .map(|a| format!("{PREFIX}{a}"))
            .unwrap_or_else(|| GLOBAL.into());
        let rows: Vec<(String, f64)> = self.client.get_connection()?.zrevrange_withscores(
            key,
            0,
            limit.saturating_sub(1).min(isize::MAX as usize) as isize,
        )?;
        Ok(rows
            .into_iter()
            .map(|(raw, score)| decode(raw, score, agent))
            .collect())
    }
    pub fn search_by_agent_prefix(
        &self,
        query: &str,
        prefix: &str,
        limit: usize,
    ) -> RedisResult<Vec<MemoryEntry>> {
        if query.trim().is_empty() || limit == 0 {
            return Ok(vec![]);
        }
        let mut conn = self.client.get_connection()?;
        let keys = if prefix.is_empty() {
            BTreeSet::from([GLOBAL.to_owned()])
        } else {
            Self::keys(&mut conn, prefix)?
        };
        let query = query.to_lowercase();
        let words = keywords(&query);
        let mut matches = Vec::new();
        for key in keys {
            let mut offset = 0isize;
            let mut full = 0;
            loop {
                let batch: Vec<(String, f64)> =
                    conn.zrevrange_withscores(&key, offset, offset + 99)?;
                let len = batch.len();
                for (raw, time) in batch {
                    let entry = decode(raw, time, key.strip_prefix(PREFIX));
                    let content = entry.content.to_lowercase();
                    let score = if words.is_empty() {
                        usize::from(content.contains(&query))
                    } else {
                        words.iter().filter(|word| content.contains(**word)).count()
                    };
                    if score > 0 {
                        matches.push((score, entry));
                        if score == words.len().max(1) {
                            full += 1;
                        }
                    }
                }
                if len < 100 || full >= limit {
                    break;
                }
                offset += 100;
            }
        }
        matches.sort_by_key(|(score, entry)| Reverse((*score, entry.timestamp)));
        Ok(matches.into_iter().take(limit).map(|(_, e)| e).collect())
    }
    pub fn len(&self) -> RedisResult<usize> {
        self.client.get_connection()?.zcard(GLOBAL)
    }
    pub fn is_empty(&self) -> RedisResult<bool> {
        Ok(self.len()? == 0)
    }
    pub fn clear_for_agent(&self, agent: &str) -> RedisResult<()> {
        let key = format!("{PREFIX}{agent}");
        let script="local rows=redis.call('ZRANGE',KEYS[1],0,-1); for _,v in ipairs(rows) do redis.call('ZREM',KEYS[2],v) end; redis.call('DEL',KEYS[1]); return 1";
        redis::cmd("EVAL")
            .arg(script)
            .arg(2)
            .arg(key)
            .arg(GLOBAL)
            .query::<i64>(&mut self.client.get_connection()?)?;
        Ok(())
    }
    pub fn clear(&self) -> RedisResult<()> {
        let mut conn = self.client.get_connection()?;
        let mut keys = Self::keys(&mut conn, "")?;
        keys.insert(GLOBAL.into());
        conn.del(keys.into_iter().collect::<Vec<_>>())
    }
}
fn decode(raw: String, score: f64, agent: Option<&str>) -> MemoryEntry {
    let mut agent_id = agent.map(str::to_owned);
    let mut metadata = Map::new();
    let content = if let Some(s) = raw.strip_prefix('\0') {
        s.to_owned()
    } else if let Some(s) = raw.strip_prefix('\u{1}') {
        let val: Value = serde_json::from_str(s).unwrap_or(Value::Null);
        metadata = val["m"].as_object().cloned().unwrap_or_default();
        if agent_id.is_none() {
            agent_id = val["a"].as_str().map(str::to_owned);
        }
        val["c"].as_str().unwrap_or(s).to_owned()
    } else {
        raw.rsplit_once(" [metadata:")
            .filter(|(s, _)| !s.is_empty())
            .map(|(s, _)| s.to_owned())
            .unwrap_or(raw)
    };
    MemoryEntry {
        content,
        metadata,
        agent_id,
        timestamp: UNIX_EPOCH + Duration::from_millis(score as u64),
    }
}
impl AgentMemory for RedisMemory {
    fn history(&self, agent: Option<&str>, limit: usize) -> Result<Vec<MemoryEntry>, String> {
        self.recent(agent, limit).map_err(|e| e.to_string())
    }
    fn entry_count(&self) -> Result<usize, String> {
        self.len().map_err(|e| e.to_string())
    }
    fn recall(&self, query: &str, limit: usize) -> Result<Vec<MemoryEntry>, String> {
        self.search_by_agent_prefix(query, "", limit)
            .map_err(|e| e.to_string())
    }
    fn remember(
        &self,
        agent: Option<&str>,
        content: String,
        metadata: Map<String, Value>,
    ) -> Result<(), String> {
        self.save(agent, &content, metadata)
            .map_err(|e| e.to_string())
    }
}
