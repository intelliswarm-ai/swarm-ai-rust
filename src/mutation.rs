//! Route proposed tool mutations through an approval policy and record their outcomes.
use crate::bandit::Decision;
use crate::plan::{EvolvingPlan, PlanChannel, PlanEntry, Risk, Status};
use serde::Serialize;
use serde_json::{json, Map, Value};
use std::collections::HashSet;

pub const POLICY_ACTOR: &str = "PLAN_POLICY";

#[derive(Clone, Debug, Serialize)]
pub struct MutationOp {
    #[serde(rename = "type")]
    pub operation_type: String,
    pub target: String,
    pub details: Map<String, Value>,
}

#[derive(Clone, Debug)]
pub struct MutationPlan {
    pub summary: String,
    pub tool_name: String,
    pub ops: Vec<MutationOp>,
    pub risk: Risk,
    pub metadata: Map<String, Value>,
}

impl MutationPlan {
    pub fn new(tool_name: impl Into<String>, summary: impl Into<String>) -> Self {
        Self {
            tool_name: tool_name.into(),
            summary: summary.into(),
            ops: Vec::new(),
            risk: Risk::Medium,
            metadata: Map::new(),
        }
    }

    fn entry(&self) -> Result<PlanEntry, String> {
        if self.tool_name.trim().is_empty() || self.summary.trim().is_empty() {
            return Err("mutation plan requires a tool name and summary".into());
        }
        let id = format!("{:032x}", rand::random::<u128>());
        let payload = json!({"toolName":self.tool_name,"summary":self.summary,"ops":self.ops,"riskLevel":self.risk.as_str(),"metadata":self.metadata});
        let mut entry = PlanEntry::proposed(id, format!("tool:{}", self.tool_name), payload)?;
        entry.risk = self.risk;
        entry.payload_type = "MutationPlan".into();
        entry.metadata.insert("summary".into(), json!(self.summary));
        entry
            .metadata
            .insert("opCount".into(), json!(self.ops.len()));
        if !self.metadata.is_empty() {
            entry
                .metadata
                .insert("toolMetadata".into(), json!(self.metadata));
        }
        Ok(entry)
    }
}

#[derive(Clone, Debug)]
pub struct Verdict {
    pub approved: bool,
    pub decided_by: String,
    pub reason: String,
}

#[derive(Clone, Debug)]
pub struct MutationDecision {
    pub verdict: Verdict,
    pub correlation_id: String,
}

pub struct PlanAwareMutationGuard<P, H> {
    pub channel: PlanChannel,
    policy: P,
    human: H,
    pending: HashSet<String>,
}

impl<P, H> PlanAwareMutationGuard<P, H>
where
    P: FnMut(&EvolvingPlan, &PlanEntry) -> Decision,
    H: FnMut(&MutationPlan) -> Verdict,
{
    pub fn new(channel: PlanChannel, policy: P, human: H) -> Self {
        Self {
            channel,
            policy,
            human,
            pending: HashSet::new(),
        }
    }
    pub fn check(&mut self, plan: &MutationPlan) -> Result<MutationDecision, String> {
        let proposed = plan.entry()?;
        let id = proposed.id.clone();
        let decision = (self.policy)(self.channel.plan(), &proposed);
        self.channel.append(proposed.clone())?;
        let (verdict, reason) = match decision {
            Decision::AutoApprove => (
                Verdict {
                    approved: true,
                    decided_by: POLICY_ACTOR.into(),
                    reason: format!("policy auto-approved (entry {id})"),
                },
                "policy auto-approved".into(),
            ),
            Decision::RequiresHuman => {
                let verdict = (self.human)(plan);
                let reason = if verdict.reason.is_empty() {
                    verdict.decided_by.clone()
                } else {
                    format!("{}: {}", verdict.decided_by, verdict.reason)
                };
                (verdict, reason)
            }
        };
        let mut entry = proposed;
        entry.status = if verdict.approved {
            Status::Approved
        } else {
            Status::Rejected
        };
        entry.decided_by = Some(verdict.decided_by.clone());
        entry.reason = reason;
        self.channel.append(entry)?;
        if verdict.approved {
            self.pending.insert(id.clone());
        }
        Ok(MutationDecision {
            verdict,
            correlation_id: id,
        })
    }

    /// Consume each approval once, preserving intervening operator decisions and approval attribution.
    pub fn observe(&mut self, id: &str, success: bool, reason: &str) -> Result<(), String> {
        if !self.pending.contains(id) {
            return Ok(());
        }
        if let Some(current) = self
            .channel
            .plan()
            .by_id(id)
            .filter(|e| e.status == Status::Approved)
        {
            let mut entry = current.clone();
            entry.status = if success {
                Status::Executed
            } else {
                Status::Rejected
            };
            entry.reason = match (success, reason.trim().is_empty()) {
                (true, true) => "tool reported success".into(),
                (true, false) => reason.into(),
                (false, true) => "execution failed".into(),
                (false, false) => format!("execution failed: {reason}"),
            };
            self.channel.append(entry)?;
        }
        self.pending.remove(id);
        Ok(())
    }
}
