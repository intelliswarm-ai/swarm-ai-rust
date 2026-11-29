//! Per-workflow budget accounting using the Java framework's model pricing table.
use crate::llm::{ChatRequest, ChatResponse, LlmClient, StreamingLlmClient};
use serde::Deserialize;
use std::sync::Mutex;

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum BudgetAction {
    #[default]
    Warn,
    HardStop,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct BudgetPolicy {
    pub max_tokens: u64,
    pub max_cost_usd: f64,
    pub warning_threshold_percent: f64,
    pub on_exceeded: BudgetAction,
}
impl Default for BudgetPolicy {
    fn default() -> Self {
        Self {
            max_tokens: 1_000_000,
            max_cost_usd: 10.0,
            warning_threshold_percent: 80.0,
            on_exceeded: BudgetAction::Warn,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Usage {
    pub prompt: u64,
    pub cache_write: u64,
    pub cache_read: u64,
    pub completion: u64,
}

impl Usage {
    pub fn input_tokens(self) -> u64 {
        self.prompt
            .saturating_add(self.cache_write)
            .saturating_add(self.cache_read)
    }
    pub fn cache_hit_rate(self) -> f64 {
        if self.input_tokens() == 0 {
            0.0
        } else {
            self.cache_read as f64 / self.input_tokens() as f64
        }
    }
    pub fn estimated_cost_usd(self, model: &str) -> f64 {
        let (input, write, read, output) = rates(model);
        (self.prompt as f64 * input
            + self.cache_write as f64 * write
            + self.cache_read as f64 * read
            + self.completion as f64 * output)
            / 1_000_000.0
    }
}

fn rates(model: &str) -> (f64, f64, f64, f64) {
    let model = model.to_ascii_lowercase();
    for (fragment, input, output) in [
        ("gpt-4.1-nano", 0.10, 0.40),
        ("gpt-4.1-mini", 0.40, 1.60),
        ("gpt-4.1", 2.0, 8.0),
        ("gpt-4o-mini", 0.15, 0.60),
        ("gpt-4o", 2.50, 10.0),
        ("gpt-4", 10.0, 30.0),
        ("gpt-3.5", 0.50, 1.50),
        ("claude-3-haiku", 0.25, 1.25),
        ("claude-haiku-3", 0.25, 1.25),
    ] {
        if model.contains(fragment) {
            return (input, 0.0, 0.0, output);
        }
    }
    if model.contains("claude") {
        for (family, input, write, read, output) in [
            ("haiku", 1.0, 1.25, 0.1, 5.0),
            ("sonnet", 3.0, 3.75, 0.3, 15.0),
            ("opus", 15.0, 18.75, 1.5, 75.0),
        ] {
            if model.contains(family) {
                return (input, write, read, output);
            }
        }
    }
    (0.0, 0.0, 0.0, 0.0)
}

#[derive(Clone, Copy, Debug, Default)]
pub struct BudgetSnapshot {
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub estimated_cost_usd: f64,
}
impl BudgetSnapshot {
    pub fn total_tokens(self) -> u64 {
        self.prompt_tokens.saturating_add(self.completion_tokens)
    }
    pub fn exceeded(self, policy: BudgetPolicy) -> bool {
        self.total_tokens() >= policy.max_tokens || self.estimated_cost_usd >= policy.max_cost_usd
    }
    pub fn warning(self, policy: BudgetPolicy) -> bool {
        (policy.max_tokens > 0
            && self.total_tokens() as f64 * 100.0 / policy.max_tokens as f64
                > policy.warning_threshold_percent)
            || (policy.max_cost_usd > 0.0
                && self.estimated_cost_usd * 100.0 / policy.max_cost_usd
                    > policy.warning_threshold_percent)
    }
}

pub struct BudgetTracker {
    pub policy: BudgetPolicy,
    totals: Mutex<BudgetSnapshot>,
}
impl BudgetTracker {
    pub fn new(policy: BudgetPolicy) -> Self {
        Self {
            policy,
            totals: Mutex::default(),
        }
    }
    pub fn snapshot(&self) -> BudgetSnapshot {
        *self.totals.lock().unwrap()
    }
    pub fn reset(&mut self) {
        *self.totals.get_mut().unwrap() = BudgetSnapshot::default();
    }
    pub fn record(&self, usage: Usage, model: &str) -> Result<BudgetSnapshot, String> {
        let snapshot = {
            let mut totals = self.totals.lock().unwrap();
            totals.prompt_tokens = totals.prompt_tokens.saturating_add(usage.input_tokens());
            totals.completion_tokens = totals.completion_tokens.saturating_add(usage.completion);
            totals.estimated_cost_usd += usage.estimated_cost_usd(model);
            *totals
        };
        if snapshot.warning(self.policy) || snapshot.exceeded(self.policy) {
            log::warn!(
                "Workflow budget usage: {} tokens, estimated USD {:.6}",
                snapshot.total_tokens(),
                snapshot.estimated_cost_usd
            );
        }
        self.check(snapshot)?;
        Ok(snapshot)
    }
    fn check(&self, snapshot: BudgetSnapshot) -> Result<(), String> {
        if self.policy.on_exceeded == BudgetAction::HardStop && snapshot.exceeded(self.policy) {
            Err(format!(
                "workflow budget exceeded at {} tokens, estimated USD {:.6}",
                snapshot.total_tokens(),
                snapshot.estimated_cost_usd
            ))
        } else {
            Ok(())
        }
    }
    pub fn check_budget(&self) -> Result<(), String> {
        self.check(self.snapshot())
    }
}

/// Share one tracker across every agent in a run, including reviewers and tool turns.
pub struct BudgetedClient<'a, C: ?Sized> {
    pub inner: &'a C,
    pub tracker: &'a BudgetTracker,
}
impl<C: ?Sized> BudgetedClient<'_, C> {
    fn account(&self, response: ChatResponse) -> Result<ChatResponse, String> {
        self.tracker.record(
            Usage {
                prompt: response.usage.prompt,
                completion: response.usage.completion,
                ..Default::default()
            },
            &response.model,
        )?;
        Ok(response)
    }
}
impl<C: LlmClient + ?Sized> LlmClient for BudgetedClient<'_, C> {
    fn send(&self, request: &ChatRequest) -> Result<ChatResponse, String> {
        self.tracker.check_budget()?;
        self.account(self.inner.send(request)?)
    }
}
impl<C: StreamingLlmClient + ?Sized> StreamingLlmClient for BudgetedClient<'_, C> {
    fn stream(
        &self,
        request: &ChatRequest,
        on_delta: &mut dyn FnMut(&str),
    ) -> Result<ChatResponse, String> {
        self.tracker.check_budget()?;
        self.account(self.inner.stream(request, on_delta)?)
    }
}
