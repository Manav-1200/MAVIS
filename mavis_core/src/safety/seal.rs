// mavis_core/src/safety/seal.rs
//! What the gate let through, sealed. A plan runs only if the gate approved
//! exactly that plan, and each approval runs once: a plan changed after its
//! yes, or one that never passed the gate, has no seal and is refused.

use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How long an approval waits to be run.
const KEPT: Duration = Duration::from_secs(600);

/// The plan's fingerprint: SHA-256 of exactly what would run.
pub fn fingerprint(plan: &serde_json::Value) -> String {
    Sha256::digest(plan.to_string().as_bytes()).iter().map(|b| format!("{:02x}", b)).collect()
}

/// Approvals not yet run, by fingerprint: the score each was approved at.
#[derive(Default)]
pub struct Seals {
    approved: Mutex<HashMap<String, Vec<(u8, Instant)>>>,
}

impl Seals {
    /// Approve this plan at this score; its seal goes with it.
    pub fn seal(&self, plan: &serde_json::Value, score: u8) -> String {
        let print = fingerprint(plan);
        let mut approved = self.approved.lock().unwrap_or_else(|p| p.into_inner());
        approved.retain(|_, waiting| {
            waiting.retain(|(_, at)| at.elapsed() < KEPT);
            !waiting.is_empty()
        });
        approved.entry(print.clone()).or_default().push((score, Instant::now()));
        print
    }

    /// The score this plan was approved at, if this exact plan carries its
    /// own seal and hasn't run yet. Using it up: it runs once.
    pub fn take(&self, plan: &serde_json::Value, seal: &str) -> Option<u8> {
        let print = fingerprint(plan);
        if print != seal {
            return None;
        }
        let mut approved = self.approved.lock().unwrap_or_else(|p| p.into_inner());
        let waiting = approved.get_mut(&print)?;
        let (score, at) = waiting.remove(0);
        if waiting.is_empty() {
            approved.remove(&print);
        }
        (at.elapsed() < KEPT).then_some(score)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A seal fits only the plan it was given for, and runs it once.
    #[test]
    fn a_seal_fits_one_plan_once() {
        let seals = Seals::default();
        let plan = serde_json::json!([{"type": "shell", "command": "mv ~/alpha ~/beta"}]);
        let seal = seals.seal(&plan, 8);
        let changed = serde_json::json!([{"type": "shell", "command": "mv ~/alpha /tmp/beta"}]);
        assert_eq!(seals.take(&changed, &seal), None, "a changed plan isn't the approved one");
        assert_eq!(seals.take(&plan, "made-up"), None, "a seal the gate never gave");
        assert_eq!(seals.take(&plan, &seal), Some(8));
        assert_eq!(seals.take(&plan, &seal), None, "used once");

        // The same plan approved twice runs twice.
        let a = seals.seal(&plan, 2);
        let b = seals.seal(&plan, 2);
        assert_eq!((seals.take(&plan, &a), seals.take(&plan, &b), seals.take(&plan, &a)), (Some(2), Some(2), None));
    }
}