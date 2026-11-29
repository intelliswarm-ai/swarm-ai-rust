//! Immutable state snapshots and per-key merge rules for graph workflows.
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use std::{collections::BTreeMap, sync::Arc};

pub type Update = Map<String, Value>;
type Reducer = dyn Fn(Option<&Value>, Value) -> Result<Value, String> + Send + Sync;

#[derive(Clone)]
pub struct Channel {
    default: Option<Value>,
    reducer: Arc<Reducer>,
}

impl Channel {
    pub fn with_reducer(
        default: Option<Value>,
        reducer: impl Fn(Option<&Value>, Value) -> Result<Value, String> + Send + Sync + 'static,
    ) -> Self {
        Self {
            default,
            reducer: Arc::new(reducer),
        }
    }

    pub fn with_default(mut self, value: Value) -> Self {
        self.default = Some(value);
        self
    }
    pub fn replace(default: Option<Value>) -> Self {
        Self::with_reducer(default, |_, new| Ok(new))
    }

    pub fn counter() -> Self {
        Self::with_reducer(Some(0.into()), |old, new| {
            fn integer(v: &Value) -> Result<i64, String> {
                if v.is_null() {
                    Ok(0)
                } else {
                    v.as_i64().ok_or("counter requires integer values".into())
                }
            }
            Ok(integer(old.unwrap_or(&Value::Null))?
                .wrapping_add(integer(&new)?)
                .into())
        })
    }

    pub fn string_appender() -> Self {
        Self::with_reducer(Some("".into()), |old, new| {
            let old = old
                .filter(|v| !v.is_null())
                .map(|v| v.as_str().ok_or("expected text"))
                .transpose()?
                .unwrap_or("");
            if old.is_empty() && new.is_null() {
                return Ok(Value::Null);
            }
            let text = if new.is_null() {
                ""
            } else {
                new.as_str().ok_or("expected text")?
            };
            Ok([old, text]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join("\n")
                .into())
        })
    }

    pub fn appender(allow_duplicates: bool) -> Self {
        Self::with_reducer(Some(Value::Array(vec![])), move |old, new| {
            fn list(value: &Value) -> Result<&[Value], String> {
                if value.is_null() {
                    Ok(&[])
                } else {
                    value
                        .as_array()
                        .map(Vec::as_slice)
                        .ok_or("appender requires arrays".into())
                }
            }
            let incoming = list(&new)?;
            let Some(existing) = old.filter(|v| !v.is_null()) else {
                return Ok(incoming.to_vec().into());
            };
            let previous = list(existing)?;
            let mut out = Vec::new();
            for item in previous.iter().chain(incoming) {
                if allow_duplicates || incoming.is_empty() || !out.contains(item) {
                    out.push(item.clone());
                }
            }
            Ok(out.into())
        })
    }
}

#[derive(Clone, Default)]
pub struct StateSchema {
    channels: BTreeMap<String, Channel>,
    pub allow_undeclared: bool,
}

impl StateSchema {
    pub fn permissive() -> Self {
        Self {
            allow_undeclared: true,
            ..Self::default()
        }
    }
    pub fn channel(mut self, key: impl Into<String>, channel: Channel) -> Self {
        self.channels.insert(key.into(), channel);
        self
    }

    fn check(&self, key: &str) -> Result<(), String> {
        if self.allow_undeclared || self.channels.contains_key(key) {
            Ok(())
        } else {
            Err(format!("undeclared state key {key}"))
        }
    }
}

#[derive(Clone)]
pub struct AgentState {
    schema: Arc<StateSchema>,
    data: Update,
}

impl AgentState {
    pub fn new(schema: Arc<StateSchema>, mut data: Update) -> Result<Self, String> {
        for key in data.keys() {
            schema.check(key)?;
        }
        for (key, channel) in &schema.channels {
            if let Some(default) = &channel.default {
                data.entry(key.clone()).or_insert_with(|| default.clone());
            }
        }
        Ok(Self { schema, data })
    }
    pub fn data(&self) -> &Update {
        &self.data
    }
    pub fn get<T: DeserializeOwned>(&self, key: &str) -> Result<T, String> {
        let value = self
            .data
            .get(key)
            .ok_or_else(|| format!("missing state key {key}"))?;
        T::deserialize(value).map_err(|e| format!("state key {key}: {e}"))
    }
    pub fn updated(&self, changes: Update) -> Result<Self, String> {
        let mut data = self.data.clone();
        for (key, value) in changes {
            self.schema.check(&key)?;
            let merged = match self.schema.channels.get(&key) {
                Some(channel) => (channel.reducer)(data.get(&key), value)
                    .map_err(|e| format!("state key {key}: {e}"))?,
                None => value,
            };
            data.insert(key, merged);
        }
        Ok(Self {
            schema: self.schema.clone(),
            data,
        })
    }
}
