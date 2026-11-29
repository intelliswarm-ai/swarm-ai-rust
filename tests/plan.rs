use std::sync::{Arc, Mutex};
use swarm_ai::{
    bandit::{BanditApprovalPolicy, Decision},
    plan::{PlanChannel, PlanEntry, Risk, Status},
};

#[test]
fn trainer_scores_policy_approvals_once_using_previous_actor() {
    let mut channel = PlanChannel::default();
    let policy = Arc::new(Mutex::new(BanditApprovalPolicy::default()));
    channel.attach_trainer(
        policy.clone(),
        Some("PLAN_POLICY".into()),
        PlanEntry::bucket_key,
    );
    for (id, actor, status) in [
        ("1", "alice", Status::Executed),
        ("2", "PLAN_POLICY", Status::Executed),
        ("3", "PLAN_POLICY", Status::Rejected),
    ] {
        channel
            .append(PlanEntry::proposed(id, "worker", "task").unwrap())
            .unwrap();
        channel.transition(id, Status::Approved, actor, "").unwrap();
        channel.transition(id, status, "observer", "").unwrap();
        channel.transition(id, status, "observer", "").unwrap();
        assert!(channel.transition(id, Status::Approved, actor, "").is_err());
    }
    let learned = policy.lock().unwrap();
    let bucket = learned.bucket("worker:UNKNOWN").unwrap();
    assert_eq!(bucket.observations(), 2);
    assert_eq!(bucket.mean_auto(), 0.5);
}

#[test]
fn seed_and_drift_follow_insertion_order_and_failed_supersession_is_atomic() {
    let mut channel = PlanChannel::default();
    let mut incoming = PlanEntry::proposed("next", "worker", "task").unwrap();
    incoming.risk = Risk::Low;
    channel
        .append(PlanEntry::proposed("seed", "operator", "initial").unwrap())
        .unwrap();
    assert_eq!(
        channel.plan().risk_decision(&incoming, &[Risk::Low]),
        Decision::RequiresHuman
    );
    channel
        .transition("seed", Status::Approved, "alice", "")
        .unwrap();
    assert_eq!(
        channel.plan().risk_decision(&incoming, &[Risk::Low]),
        Decision::AutoApprove
    );
    channel.append(incoming).unwrap();
    assert_eq!(channel.plan().drift_decision(1), Decision::RequiresHuman);
    assert!(channel
        .supersede(
            "seed",
            PlanEntry::proposed("next", "operator", "different").unwrap(),
            "alice"
        )
        .is_err());
    assert_eq!(
        channel.plan().by_id("seed").unwrap().status,
        Status::Approved
    );
    channel
        .transition("next", Status::Rejected, "alice", "")
        .unwrap();
    assert_eq!(channel.plan().drift_decision(1), Decision::AutoApprove);
}
