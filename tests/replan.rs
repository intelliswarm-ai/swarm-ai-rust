use swarm_ai::{
    plan::{PlanChannel, PlanEntry, Status},
    replan::{Amendments, ReplannerLoop},
};
#[test]
fn supersession_retains_attribution_and_loop_skips_its_own_writes() {
    let mut channel = PlanChannel::default();
    channel
        .append(PlanEntry::proposed("old", "operator", "initial").unwrap())
        .unwrap();
    channel.set_replanner(Some(ReplannerLoop::new(
        |_, _, _| true,
        |_| {
            let mut entry = PlanEntry::proposed("new", "agent", "replacement").unwrap();
            entry.supersedes = Some("old".into());
            Amendments {
                entries: vec![entry],
                rationale: "recovery".into(),
            }
        },
    )));
    channel
        .transition("old", Status::Rejected, "alice", "held")
        .unwrap();
    let old = channel.plan().by_id("old").unwrap();
    assert_eq!(old.status, Status::Superseded);
    assert_eq!(old.decided_by.as_deref(), Some("REPLANNER"));
    assert_eq!(
        channel.plan().by_id("new").unwrap().status,
        Status::Proposed
    );
}
