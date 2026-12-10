use ippan_pv_agent::{
    canonical::to_canonical_bytes,
    hashing::sha256_hex,
    native_anchor::*,
    signing::{build_envelope, OperatorKey},
};
use serde_json::json;
#[test]
fn genuine_pv_profile_is_stable_and_tamper_fails() {
    let key = OperatorKey::generate_demo("key:disposable-profile-test");
    let record=to_canonical_bytes(&json!({"schema":"ippan.pv.production.v2","record_id":"synthetic-only","plant_id":"test","timestamp":"2026-01-01T00:00:00Z"})).unwrap();
    let env = build_envelope(
        &key,
        "synthetic-only",
        "test",
        &format!("sha256:{}", sha256_hex(&record)),
        &record,
        "2026-01-01T00:00:00Z",
    );
    let envelope = serde_json::to_vec(&env).unwrap();
    let temp = tempfile::tempdir().unwrap();
    let first = stable_profile(temp.path(), &record, &envelope).unwrap();
    assert_eq!(
        first,
        stable_profile(temp.path(), &record, &envelope).unwrap()
    );
    assert_eq!(first["commitment"]["produced_at_logical"], 1);
    assert_ne!(
        first["commitment"]["input_hash"],
        first["commitment"]["canonical_report_hash"]
    );
    assert_ne!(
        first["commitment"]["manifest_hash"],
        first["commitment"]["replay_checks_hash"]
    );
    let changed = String::from_utf8(record)
        .unwrap()
        .replace("synthetic-only", "modified-only");
    assert!(profile_artifacts(changed.as_bytes(), &envelope, 2).is_err());
    assert!(profile_artifacts(b"{}", &envelope, 0).is_err());
}
