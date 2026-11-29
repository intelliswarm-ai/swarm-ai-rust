//! Event-driven amendments to evolving plans.
use crate::{
    bandit::Decision,
    llm::ModelAgent,
    plan::{EvolvingPlan, PlanChannel, PlanEntry, Risk, Status},
};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Default)]
pub struct Amendments {
    /// A replacement names its old entry in PlanEntry::supersedes.
    pub entries: Vec<PlanEntry>,
    pub rationale: String,
}

pub struct ReplanContext {
    pub goal: String,
    pub observations: Vec<String>,
}
impl ReplanContext {
    pub fn from_plan(plan: &EvolvingPlan, goal: &str, limit: usize) -> Self {
        let mut observations: Vec<_> = plan
            .entries()
            .rev()
            .filter(|e| matches!(e.status, Status::Rejected | Status::Executed))
            .take(limit)
            .map(|e| {
                let mut line = format!(
                    "{} {}",
                    format!("{:?}", e.status).to_lowercase(),
                    e.metadata
                        .get("summary")
                        .and_then(Value::as_str)
                        .unwrap_or(&e.proposed_by)
                );
                if let Some(actor) = &e.decided_by {
                    line.push_str(&format!(" (by {actor})"));
                }
                if !e.reason.is_empty() {
                    line.push_str(&format!(" — {}", e.reason));
                }
                line
            })
            .collect();
        observations.reverse();
        Self {
            goal: goal.into(),
            observations,
        }
    }
}

type Trigger = Box<dyn FnMut(&EvolvingPlan, Option<&PlanEntry>, &PlanEntry) -> bool + Send>;
type Amend = Box<dyn FnMut(&EvolvingPlan) -> Amendments + Send>;
type Gate = Box<dyn FnMut(&EvolvingPlan, &PlanEntry) -> Decision + Send>;
pub struct ReplannerLoop {
    trigger: Trigger,
    amend: Amend,
    gate: Option<Gate>,
}
impl ReplannerLoop {
    pub fn new(
        trigger: impl FnMut(&EvolvingPlan, Option<&PlanEntry>, &PlanEntry) -> bool + Send + 'static,
        amend: impl FnMut(&EvolvingPlan) -> Amendments + Send + 'static,
    ) -> Self {
        Self {
            trigger: Box::new(trigger),
            amend: Box::new(amend),
            gate: None,
        }
    }
    pub fn with_policy(
        mut self,
        gate: impl FnMut(&EvolvingPlan, &PlanEntry) -> Decision + Send + 'static,
    ) -> Self {
        self.gate = Some(Box::new(gate));
        self
    }
    pub(crate) fn on_event(
        &mut self,
        channel: &mut PlanChannel,
        old: Option<&PlanEntry>,
        current: &PlanEntry,
    ) -> Result<(), String> {
        if !(self.trigger)(channel.plan(), old, current) {
            return Ok(());
        }
        let changes = (self.amend)(channel.plan());
        if changes.entries.is_empty() {
            return Ok(());
        }
        channel.update(|plan| {
            for mut entry in changes.entries {
                if plan.by_id(&entry.id).is_some() {
                    return Err(format!("amendment id already exists: {}", entry.id));
                }
                if let Some(old_id) = &entry.supersedes {
                    let mut old = plan
                        .by_id(old_id)
                        .ok_or_else(|| format!("unknown supersession target {old_id}"))?
                        .clone();
                    old.status = Status::Superseded;
                    old.reason = format!("superseded by {}", entry.id);
                    old.decided_by = Some("REPLANNER".into());
                    plan.insert(old)?;
                }
                plan.insert(entry.clone())?;
                if self
                    .gate
                    .as_mut()
                    .is_some_and(|gate| gate(plan, &entry) == Decision::AutoApprove)
                {
                    entry.status = Status::Approved;
                    entry.reason = "policy auto-approved amendment".into();
                    entry.decided_by = Some(crate::mutation::POLICY_ACTOR.into());
                    plan.insert(entry)?;
                }
            }
            Ok(())
        })
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
struct Reply {
    new_entries: Option<Vec<Option<NewEntry>>>,
    supersessions: Option<Vec<Option<Replacement>>>,
    rationale: Option<String>,
}
#[derive(Deserialize, JsonSchema)]
struct NewEntry {
    summary: Option<String>,
    risk: Option<String>,
    rationale: Option<String>,
}
#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
struct Replacement {
    old_id: Option<String>,
    replacement_summary: Option<String>,
    replacement_risk: Option<String>,
    rationale: Option<String>,
}
fn proposal(
    summary: Option<String>,
    risk: Option<String>,
    rationale: Option<String>,
) -> Option<PlanEntry> {
    let summary = summary.filter(|s| !s.trim().is_empty())?;
    let mut entry = PlanEntry::proposed(
        format!("{:032x}", rand::random::<u128>()),
        "replanner:llm",
        rationale
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| summary.clone()),
    )
    .ok()?;
    entry.metadata.insert("summary".into(), summary.into());
    entry.risk = match risk
        .unwrap_or_default()
        .trim()
        .to_ascii_uppercase()
        .as_str()
    {
        "LOW" => Risk::Low,
        "MEDIUM" => Risk::Medium,
        "HIGH" => Risk::High,
        "CRITICAL" => Risk::Critical,
        _ => Risk::Unknown,
    };
    Some(entry)
}

pub fn model_amendments(
    agent: &ModelAgent<'_>,
    plan: &EvolvingPlan,
    context: &ReplanContext,
) -> Amendments {
    let entries:Vec<_>=plan.entries().map(|e|json!({"id":e.id,"status":format!("{:?}",e.status),"risk":e.risk.as_str(),"summary":e.metadata.get("summary"),"payload":e.payload,"reason":e.reason,"metadata":e.metadata})).collect();
    let prompt=format!("Goal: {}\nCurrent plan: {}\nRecent observations: {}\nPropose recovery steps if necessary. Use existing IDs for supersessions. Return empty lists if no change is needed.",context.goal,json!(entries),json!(context.observations));
    let reply = match agent
        .run_typed::<Reply>(&prompt)
        .and_then(|r| r.value.map_err(|e| e.to_string()))
    {
        Ok(value) => value,
        Err(error) => {
            log::warn!("replanner response failed: {error}");
            return Amendments {
                rationale: error,
                ..Default::default()
            };
        }
    };
    let mut entries: Vec<_> = reply
        .new_entries
        .unwrap_or_default()
        .into_iter()
        .flatten()
        .filter_map(|e| proposal(e.summary, e.risk, e.rationale))
        .collect();
    for replacement in reply
        .supersessions
        .unwrap_or_default()
        .into_iter()
        .flatten()
    {
        let Some(id) = replacement.old_id.filter(|s| !s.trim().is_empty()) else {
            continue;
        };
        if let Some(mut entry) = proposal(
            replacement.replacement_summary,
            replacement.replacement_risk,
            replacement.rationale,
        ) {
            entry.supersedes = Some(id);
            entries.push(entry);
        }
    }
    Amendments {
        entries,
        rationale: reply.rationale.unwrap_or_default(),
    }
}
