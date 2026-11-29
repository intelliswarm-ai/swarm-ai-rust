use serde_json::json;
use swarm_ai::evidence::*;

#[test]
fn signature_binds_policy_and_ordered_events_to_pinned_signer() {
    let signer = EvidenceSigner::generate().unwrap();
    let mut ledger = EvidenceLedger::new(b"policy");
    for actor in ["writer", "editor"] {
        ledger.record("change", actor, json!({"status":"done"}));
    }
    let mut manifest = ledger.attest(&signer);
    let lines = ledger.json_lines();
    let key = signer.public_key();
    assert_eq!(manifest.verify(b"policy", &lines, &key).unwrap().len(), 2);
    assert!(manifest.verify(b"policy2", &lines, &key).is_err());
    assert!(manifest
        .verify(b"policy", &lines.replacen("writer", "reader", 1), &key)
        .unwrap_err()
        .contains("entry 1"));
    assert!(manifest
        .verify(b"policy", lines.lines().next().unwrap(), &key)
        .is_err());
    assert!(manifest
        .verify(
            b"policy",
            &lines,
            &EvidenceSigner::generate().unwrap().public_key()
        )
        .is_err());
    manifest.signature.clear();
    assert!(manifest.verify(b"policy", &lines, &key).is_err());
}
