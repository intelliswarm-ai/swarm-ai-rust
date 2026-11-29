use serde_json::json;
use std::{sync::mpsc, time::Duration};
use swarm_ai::{
    llm::ToolCall,
    reliability::{
        circuit::{CircuitBreaker, Phase, ResilienceConfig},
        classify,
        FailoverReason::*,
        ToolCallSafetyAnalyzer,
    },
};

#[test]
fn half_open_probe_limit_and_stale_calls_preserve_new_window() {
    let breaker = CircuitBreaker::new(ResilienceConfig {
        window: 1,
        probes: 1,
        attempts: 1,
        open_for: Duration::ZERO,
        ..Default::default()
    })
    .unwrap();
    std::thread::scope(|scope| {
        let (start, started) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        let b = &breaker;
        let first = scope.spawn(move || {
            b.execute(|| {
                start.send(()).unwrap();
                wait.recv().unwrap();
                Err::<(), _>("stale".into())
            })
        });
        started.recv().unwrap();
        assert!(breaker.execute(|| Err::<(), _>("upstream".into())).is_err());
        assert_eq!(breaker.phase(), Phase::Open);
        breaker
            .execute(|| {
                assert_eq!(breaker.phase(), Phase::HalfOpen);
                assert!(breaker
                    .execute::<()>(|| panic!("extra probe admitted"))
                    .is_err());
                Ok(())
            })
            .unwrap();
        release.send(()).unwrap();
        first.join().unwrap().unwrap_err();
        assert_eq!(breaker.phase(), Phase::Closed);
    });
}

#[test]
fn status_precedence_and_retry_limits() {
    for (status, message, expected) in [
        (403, "overloaded", RotateCredential),
        (422, "maximum context", Compress),
        (404, "overloaded", NotRecoverable),
        (503, "", Fallback),
        (502, "", Retryable),
    ] {
        assert_eq!(classify(Some(status), message), expected);
    }
    let b = CircuitBreaker::new(ResilienceConfig {
        initial_delay: Duration::ZERO,
        ..Default::default()
    })
    .unwrap();
    for (message, expected) in [
        ("connection reset", 3),
        ("HTTP 401 unauthorized", 1),
        ("port 4000 timed out", 3),
    ] {
        let mut attempts = 0;
        assert!(b
            .execute(|| {
                attempts += 1;
                Err::<(), _>(message.into())
            })
            .is_err());
        assert_eq!(attempts, expected);
    }
}

#[test]
fn read_write_path_conflicts_split_in_both_orders() {
    let call = |name: &str, path: &str| ToolCall {
        name: name.into(),
        id: String::new(),
        arguments: json!({"path":path}).as_object().unwrap().clone(),
    };
    let analyzer = ToolCallSafetyAnalyzer::default();
    for calls in [
        [call("edit", "src/"), call("file_read", "src//lib.rs")],
        [call("file_read", "src/lib.rs"), call("edit", "src")],
    ] {
        assert_eq!(analyzer.groups(&calls).len(), 2);
    }
    let calls = [call("edit", "src"), call("edit", "src2")];
    assert_eq!(analyzer.groups(&calls).len(), 1);
}
