use swarm_ai::{
    bandit::Decision,
    mutation::{MutationPlan, PlanAwareMutationGuard, Verdict, POLICY_ACTOR},
    plan::{PlanChannel, Status},
};

#[test]
fn policy_sees_pre_append_state_and_observations_are_idempotent() {
    let mut guard = PlanAwareMutationGuard::new(
        PlanChannel::default(),
        |plan, entry| {
            assert!(plan.by_id(&entry.id).is_none());
            assert_eq!(entry.metadata["opCount"], 0);
            Decision::AutoApprove
        },
        |_| panic!("unexpected human review"),
    );
    let plan = MutationPlan::new("journal", "record note");
    let id = guard.check(&plan).unwrap().correlation_id;
    guard.observe(&id, false, "disk full").unwrap();
    guard.observe(&id, true, "retried").unwrap();
    let entry = guard.channel.plan().by_id(&id).unwrap();
    assert_eq!(entry.status, Status::Rejected);
    assert_eq!(entry.decided_by.as_deref(), Some(POLICY_ACTOR));
    assert_eq!(entry.reason, "execution failed: disk full");
    let second = guard.check(&plan).unwrap().correlation_id;
    guard
        .channel
        .transition(&second, Status::Rejected, "operator", "cancelled")
        .unwrap();
    guard.observe(&second, true, "").unwrap();
    assert_eq!(
        guard.channel.plan().by_id(&second).unwrap().reason,
        "operator: cancelled"
    );
}

#[test]
fn human_decisions_preserve_attribution_and_rejections_ignore_observations() {
    let mut guard = PlanAwareMutationGuard::new(
        PlanChannel::default(),
        |_, _| Decision::RequiresHuman,
        |plan| Verdict {
            approved: plan.summary == "allow",
            decided_by: "alice".into(),
            reason: "reviewed".into(),
        },
    );
    for (summary, status) in [("allow", Status::Executed), ("deny", Status::Rejected)] {
        let decision = guard.check(&MutationPlan::new("journal", summary)).unwrap();
        guard.observe(&decision.correlation_id, true, "").unwrap();
        let entry = guard
            .channel
            .plan()
            .by_id(&decision.correlation_id)
            .unwrap();
        assert_eq!(entry.status, status);
        assert_eq!(entry.decided_by.as_deref(), Some("alice"));
        assert_eq!(
            entry.reason,
            if summary == "allow" {
                "tool reported success"
            } else {
                "alice: reviewed"
            }
        );
    }
}
