//! Sliding-window circuit breaker with bounded half-open probes and retry backoff.
use crate::llm::{ChatRequest, ChatResponse, LlmClient};
use std::{
    collections::VecDeque,
    sync::Mutex,
    time::{Duration, Instant},
};

pub struct ResilienceConfig {
    pub window: usize,
    pub failure_percent: u8,
    pub slow_percent: u8,
    pub slow_after: Duration,
    pub open_for: Duration,
    pub probes: usize,
    pub attempts: usize,
    pub initial_delay: Duration,
    pub multiplier: u32,
}
impl Default for ResilienceConfig {
    fn default() -> Self {
        Self {
            window: 10,
            failure_percent: 50,
            slow_percent: 80,
            slow_after: Duration::from_secs(30),
            open_for: Duration::from_secs(30),
            probes: 3,
            attempts: 3,
            initial_delay: Duration::from_secs(1),
            multiplier: 2,
        }
    }
}
#[derive(Debug, PartialEq, Eq, Copy, Clone)]
pub enum Phase {
    Closed,
    Open,
    HalfOpen,
}
struct State {
    phase: Phase,
    since: Instant,
    generation: u64,
    admitted: usize,
    results: VecDeque<(bool, bool)>,
}
impl State {
    fn transition(&mut self, to: Phase) {
        self.phase = to;
        self.since = Instant::now();
        self.generation += 1;
        self.admitted = 0;
        self.results.clear();
    }
}
pub struct CircuitBreaker {
    config: ResilienceConfig,
    state: Mutex<State>,
}
impl CircuitBreaker {
    pub fn new(config: ResilienceConfig) -> Result<Self, String> {
        if config.window == 0
            || config.probes == 0
            || config.attempts == 0
            || config.multiplier == 0
            || !(1..=100).contains(&config.failure_percent)
            || !(1..=100).contains(&config.slow_percent)
        {
            return Err("invalid circuit breaker configuration".into());
        }
        Ok(Self {
            config,
            state: Mutex::new(State {
                phase: Phase::Closed,
                since: Instant::now(),
                generation: 0,
                admitted: 0,
                results: VecDeque::new(),
            }),
        })
    }
    pub fn phase(&self) -> Phase {
        self.state.lock().unwrap().phase
    }
    fn admit(&self) -> Result<u64, String> {
        let mut s = self.state.lock().unwrap();
        if s.phase == Phase::Open {
            if s.since.elapsed() < self.config.open_for {
                return Err("model circuit is open".into());
            }
            s.transition(Phase::HalfOpen);
        }
        if s.phase == Phase::HalfOpen {
            if s.admitted == self.config.probes {
                return Err("model circuit probes in progress".into());
            }
            s.admitted += 1;
        }
        Ok(s.generation)
    }
    fn record(&self, generation: u64, failed: bool, slow: bool) {
        let mut s = self.state.lock().unwrap();
        if generation != s.generation {
            return;
        }
        let count = if s.phase == Phase::HalfOpen {
            self.config.probes
        } else {
            self.config.window
        };
        if s.results.len() == count {
            s.results.pop_front();
        }
        s.results.push_back((failed, slow));
        if s.results.len() < count {
            return;
        }
        let failure = s.results.iter().filter(|(f, _)| *f).count() as u128 * 100;
        let slow = s.results.iter().filter(|(_, v)| *v).count() as u128 * 100;
        if failure >= count as u128 * u128::from(self.config.failure_percent)
            || slow >= count as u128 * u128::from(self.config.slow_percent)
        {
            s.transition(Phase::Open);
        } else if s.phase == Phase::HalfOpen {
            s.transition(Phase::Closed);
        }
    }
    pub fn execute<T>(&self, mut call: impl FnMut() -> Result<T, String>) -> Result<T, String> {
        let generation = self.admit()?;
        let start = Instant::now();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut delay = self.config.initial_delay;
            for _ in 1..self.config.attempts {
                match call() {
                    Err(e) if retryable(&e) => {
                        std::thread::sleep(delay);
                        delay = delay.saturating_mul(self.config.multiplier);
                    }
                    result => return result,
                }
            }
            call()
        }));
        self.record(
            generation,
            !matches!(result, Ok(Ok(_))),
            start.elapsed() >= self.config.slow_after,
        );
        result.unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    }
}
fn retryable(error: &str) -> bool {
    !error.contains("NonTransient")
        && !error.contains("context_length_exceeded")
        && !error
            .split(|c: char| !c.is_alphanumeric() && c != '_')
            .any(|s| matches!(s, "400" | "401" | "403"))
}
pub struct ProtectedClient<'a> {
    pub client: &'a dyn LlmClient,
    pub breaker: &'a CircuitBreaker,
}
impl LlmClient for ProtectedClient<'_> {
    fn send(&self, r: &ChatRequest) -> Result<ChatResponse, String> {
        self.breaker.execute(|| self.client.send(r))
    }
}
