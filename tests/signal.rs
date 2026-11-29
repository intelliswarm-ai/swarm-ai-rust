use std::time::Duration;
use swarm_ai::signal::{SignalDispatcher, WaitStatus};
#[test]
fn matches_fifo_and_never_replays_early_or_cancelled_signals() {
    let d = SignalDispatcher::default();
    assert!(!d.deliver("build", "early"));
    let a = d.register("build", "ci", None).unwrap();
    let b = d.register("build", "ci", None).unwrap();
    let c = d.register("build", "ci", None).unwrap();
    assert!(d
        .await_signal(&a, Duration::ZERO)
        .unwrap_err()
        .contains("pending"));
    assert!(d.cancel(&b));
    assert!(d.deliver("build", "first"));
    assert!(d.deliver("build", "third"));
    assert_eq!(d.await_signal(&a, Duration::ZERO).unwrap(), "first");
    assert_eq!(d.await_signal(&c, Duration::ZERO).unwrap(), "third");
    assert_eq!(d.pending_count(), 0);
    assert_eq!(d.dropped_signals(), 1);
}
#[test]
fn ttl_wakes_a_blocked_waiter_and_prevents_late_delivery() {
    let d = SignalDispatcher::default();
    let id = d
        .register("ci", "status", Some(Duration::from_millis(15)))
        .unwrap();
    assert!(d
        .await_signal(&id, Duration::from_secs(2))
        .unwrap_err()
        .contains("expired"));
    assert!(!d.deliver("ci", "late"));
    assert_eq!(d.all_waits()[0].status, WaitStatus::Expired);
}
