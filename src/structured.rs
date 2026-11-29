//! Derive a model-facing JSON schema and deserialize output using the same Rust type.
use crate::{
    llm::{ChatResponse, ModelAgent},
    Agent, AssignedTask, ParallelTask, Task, TaskOutput,
};
use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use std::marker::PhantomData;

fn format_prompt(description: &str, schema: &schemars::Schema) -> String {
    let schema = schema.as_value();
    format!("{description}\n\nReturn one JSON value matching this JSON schema:\n{schema}")
}

fn decode<T: DeserializeOwned>(raw: &str) -> Result<T, serde_json::Error> {
    let body = raw.trim();
    let json = body
        .strip_prefix("```")
        .and_then(|fenced| {
            let (_, body) = fenced.split_once('\n')?;
            body.strip_suffix("```").map(str::trim)
        })
        .unwrap_or(body);
    serde_json::from_str(json)
}

pub struct StructuredResponse<T> {
    pub response: ChatResponse,
    pub value: Result<T, serde_json::Error>,
}
impl ModelAgent<'_> {
    pub fn run_typed<T: JsonSchema + DeserializeOwned>(
        &self,
        description: &str,
    ) -> Result<StructuredResponse<T>, String> {
        let response = self.run(&format_prompt(description, &schemars::schema_for!(T)))?;
        let value = decode(&response.text);
        Ok(StructuredResponse { response, value })
    }
}

pub struct StructuredTask<'a, A: Agent + ?Sized, T> {
    task: AssignedTask<'a, A>,
    schema: schemars::Schema,
    target: PhantomData<fn() -> T>,
}

impl<'a, A: Agent + ?Sized> AssignedTask<'a, A> {
    pub fn with_output_type<T: JsonSchema + DeserializeOwned>(self) -> StructuredTask<'a, A, T> {
        StructuredTask {
            task: self,
            schema: schemars::schema_for!(T),
            target: PhantomData,
        }
    }
}

impl<A: Agent + ?Sized, T> Agent for StructuredTask<'_, A, T> {
    fn execute(&self, description: &str, context: &[&TaskOutput]) -> Result<String, String> {
        self.task
            .agent
            .execute(&format_prompt(description, &self.schema), context)
    }
}

impl<A: Agent + ?Sized, T: DeserializeOwned> StructuredTask<'_, A, T> {
    pub fn as_task(&self) -> Task<'_> {
        Task {
            id: self.task.id,
            description: self.task.description,
            depends_on: self.task.depends_on,
            agent: self,
        }
    }

    pub fn read(&self, output: &TaskOutput) -> Result<T, String> {
        if output.task_id != self.task.id {
            return Err(format!(
                "expected output for {}, received {}",
                self.task.id, output.task_id
            ));
        }
        output.parse_as()
    }
}
impl<A: Agent + Sync + ?Sized, T> StructuredTask<'_, A, T> {
    pub fn as_parallel_task(&self) -> ParallelTask<'_> {
        ParallelTask {
            id: self.task.id,
            description: self.task.description,
            depends_on: self.task.depends_on,
            agent: self,
        }
    }
}

impl TaskOutput {
    pub fn parse_as<T: DeserializeOwned>(&self) -> Result<T, String> {
        let raw = self.result.as_ref().map_err(Clone::clone)?;
        decode(raw).map_err(|e| {
            format!(
                "task {} returned invalid structured output: {e}",
                self.task_id
            )
        })
    }
}
