//! Thompson-sampled approval decisions with per-bucket feedback and promotion gates.
use rand::Rng;
use rand_distr::{Beta, Distribution};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, io, path::Path};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BucketState {
    #[serde(deserialize_with = "positive")]
    alpha_auto: f64,
    #[serde(deserialize_with = "positive")]
    beta_auto: f64,
    #[serde(deserialize_with = "positive")]
    alpha_human: f64,
    #[serde(deserialize_with = "positive")]
    beta_human: f64,
}

fn positive<'de, D: serde::Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
    let value = f64::deserialize(d)?;
    if value.is_finite() && value > 0.0 {
        Ok(value)
    } else {
        Err(serde::de::Error::custom(
            "expected a finite positive beta parameter",
        ))
    }
}

impl Default for BucketState {
    fn default() -> Self {
        Self {
            alpha_auto: 1.,
            beta_auto: 1.,
            alpha_human: 1.,
            beta_human: 1.,
        }
    }
}

impl BucketState {
    pub fn observations(&self) -> u64 {
        (self.alpha_auto + self.beta_auto - 2.).round() as u64
    }
    pub fn mean_auto(&self) -> f64 {
        self.alpha_auto / (self.alpha_auto + self.beta_auto)
    }
    pub fn half_width(&self) -> f64 {
        let mean = self.mean_auto();
        1.96 * (mean * (1. - mean) / (self.alpha_auto + self.beta_auto + 1.)).sqrt()
    }
}

#[derive(Default, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BanditState {
    pub buckets: BTreeMap<String, BucketState>,
}

impl BanditState {
    pub fn load(path: impl AsRef<Path>) -> io::Result<Self> {
        match fs::File::open(path) {
            Ok(file) => Ok(serde_json::from_reader(file)?),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(err) => Err(err),
        }
    }
    pub fn save(&self, path: impl AsRef<Path>) -> io::Result<()> {
        let path = path.as_ref();
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        fs::create_dir_all(parent)?;
        let tmp = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer_pretty(tmp.as_file(), self)?;
        tmp.as_file().sync_all()?;
        tmp.persist(path)?;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    AutoApprove,
    RequiresHuman,
}

pub struct BanditApprovalPolicy {
    state: BanditState,
    warmup: u64,
}

impl Default for BanditApprovalPolicy {
    fn default() -> Self {
        Self::new(10)
    }
}

impl BanditApprovalPolicy {
    pub fn new(warmup: u64) -> Self {
        Self {
            state: BanditState::default(),
            warmup,
        }
    }
    pub fn snapshot(&self) -> BanditState {
        self.state.clone()
    }
    pub fn restore(&mut self, snapshot: BanditState) {
        self.state.buckets.extend(snapshot.buckets);
    }
    pub fn bucket(&self, key: &str) -> Option<&BucketState> {
        self.state.buckets.get(key)
    }
    pub fn record_outcome(&mut self, key: &str, reward: f64) {
        let bucket = self.state.buckets.entry(key.to_owned()).or_default();
        if reward > 0. {
            bucket.alpha_auto += 1.;
            bucket.beta_human += 1.;
        } else {
            bucket.beta_auto += 1.;
            bucket.alpha_human += 1.;
        }
    }
    pub fn decide(&mut self, key: &str, rng: &mut impl Rng) -> Decision {
        let bucket = self.state.buckets.entry(key.to_owned()).or_default();
        if bucket.observations() < self.warmup {
            return Decision::RequiresHuman;
        }
        let sample = |a, b, rng: &mut _| {
            Beta::new(a, b)
                .expect("positive posterior parameters")
                .sample(rng)
        };
        if sample(bucket.alpha_auto, bucket.beta_auto, rng)
            >= sample(bucket.alpha_human, bucket.beta_human, rng)
        {
            Decision::AutoApprove
        } else {
            Decision::RequiresHuman
        }
    }
}

pub struct BanditPromotionGate {
    min_observations: u64,
    max_half_width: f64,
}

impl Default for BanditPromotionGate {
    fn default() -> Self {
        Self {
            min_observations: 30,
            max_half_width: 0.10,
        }
    }
}

impl BanditPromotionGate {
    pub fn new(min_observations: u64, max_half_width: f64) -> Result<Self, &'static str> {
        if !(max_half_width > 0. && max_half_width < 1.) {
            return Err("confidence interval half-width must be between zero and one");
        }
        Ok(Self {
            min_observations,
            max_half_width,
        })
    }
    pub fn is_ready(&self, policy: &BanditApprovalPolicy, key: &str) -> bool {
        policy.bucket(key).is_some_and(|b| {
            b.observations() >= self.min_observations && b.half_width() <= self.max_half_width
        })
    }
    pub fn decide(
        &self,
        policy: &mut BanditApprovalPolicy,
        key: &str,
        rng: &mut impl Rng,
        fallback: impl FnOnce() -> Decision,
    ) -> Decision {
        if self.is_ready(policy, key) {
            policy.decide(key, rng)
        } else {
            fallback()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restored_java_snapshot_preserves_other_buckets_and_gate_checks_both_thresholds() {
        let mut policy = BanditApprovalPolicy::default();
        policy.record_outcome("other", -1.);
        let json =
            r#"{"buckets":{"a":{"alphaAuto":16,"betaAuto":16,"alphaHuman":16,"betaHuman":16}}}"#;
        policy.restore(serde_json::from_str(json).unwrap());
        let gate = BanditPromotionGate::default();
        assert_eq!(policy.bucket("a").unwrap().observations(), 30);
        assert!(!gate.is_ready(&policy, "a"));
        assert_eq!(policy.bucket("other").unwrap().observations(), 1);
        for _ in 0..200 {
            policy.record_outcome("a", 1.);
        }
        assert!(gate.is_ready(&policy, "a"));
        assert!(serde_json::from_str::<BanditState>(&json.replace(":16", ":0")).is_err());
    }
}
