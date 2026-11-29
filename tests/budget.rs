use swarm_ai::budget::*;
#[test]
fn cached_input_has_separate_cost_and_full_token_weight() {
    let usage = Usage {
        prompt: 100,
        cache_write: 200,
        cache_read: 300,
        completion: 400,
    };
    let mut tracker = BudgetTracker::new(BudgetPolicy {
        max_tokens: 1000,
        on_exceeded: BudgetAction::HardStop,
        ..Default::default()
    });
    assert!(tracker
        .record(usage, "CLAUDE-SONNET-4")
        .unwrap_err()
        .contains("1000"));
    let snapshot = tracker.snapshot();
    assert_eq!(usage.cache_hit_rate(), 0.5);
    assert_eq!(snapshot.prompt_tokens, 600);
    assert!((snapshot.estimated_cost_usd - 0.00714).abs() < 1e-10);
    tracker.reset();
    assert_eq!(tracker.snapshot().total_tokens(), 0);
}
#[test]
fn concurrent_calls_accumulate_and_warn_mode_continues() {
    let tracker = BudgetTracker::new(BudgetPolicy {
        max_tokens: 10,
        max_cost_usd: 0.1,
        ..Default::default()
    });
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                for _ in 0..100 {
                    tracker
                        .record(
                            Usage {
                                prompt: 2500,
                                ..Default::default()
                            },
                            "gpt-4o-mini-2024",
                        )
                        .unwrap();
                }
            });
        }
    });
    let snapshot = tracker.snapshot();
    assert_eq!(snapshot.total_tokens(), 1_000_000);
    assert!((snapshot.estimated_cost_usd - 0.15).abs() < 1e-10);
    assert!(snapshot.warning(tracker.policy) && snapshot.exceeded(tracker.policy));
}
