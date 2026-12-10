//! Durable transport for an already prepared, native signed-v2 request.
//! Native commitment/signature construction belongs to the IPPANCENT SDK,
//! not the legacy PV hash-only request. No secret is persisted in a job.
use crate::{
    canonical::to_canonical_bytes,
    hashing::sha256_hex,
    signing::{verify_envelope, SignatureEnvelope},
    Error, Result,
};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

fn fail(code: &str) -> Error {
    Error::Anchor(code.into())
}
fn hex_size(s: &str, n: usize) -> bool {
    s.len() == n
        && s.bytes()
            .all(|v| v.is_ascii_digit() || (b'a'..=b'f').contains(&v))
}
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_millis() as u64
}

/// Verify exact record/envelope bytes with the existing PV native authorities.
pub fn verify_record(record: &[u8], envelope: &[u8]) -> Result<Value> {
    let value: Value = serde_json::from_slice(record)?;
    let env: SignatureEnvelope = serde_json::from_slice(envelope)?;
    if to_canonical_bytes(&value)? != record
        || value["schema"] != "ippan.pv.production.v2"
        || value["record_id"] != env.record_id
        || value["plant_id"] != env.plant_id
        || env.schema != "ippan.pv.evidence-envelope.v1"
        || env.canonical_hash != format!("sha256:{}", sha256_hex(record))
    {
        return Err(fail("PV_RECORD_BINDING_INVALID"));
    }
    verify_envelope(&env, record)?;
    Ok(
        json!({"schema":"ippan.pv.record-verification.v1","verifier_version":"ippan-pv-agent-record-v1",
  "record_id":env.record_id,"plant_id":env.plant_id,"record_sha256":sha256_hex(record),
  "envelope_sha256":sha256_hex(envelope),"pv_key_ref":env.signature.operator_key_ref,
  "canonical_reproducible":true,"canonical_hash_matches":true,"signature_valid":true,"overall_pass":true}),
    )
}

/// Supplemental, version-independent artifacts for the explicit PV workflow.
/// Runs the native PV checks twice. This is PV replay, not ledger/AgentOS replay.
pub fn profile_artifacts(
    record: &[u8],
    envelope: &[u8],
    produced_at_logical: u64,
) -> Result<Value> {
    if produced_at_logical == 0 {
        return Err(fail("PERSISTED_PRODUCER_ORDINAL_REQUIRED"));
    }
    let report = verify_record(record, envelope)?;
    // Reparse, canonicalize and verify independently a second time. This is a
    // replay of PV verification, not a claim that the ledger was replayed.
    let replayed = verify_record(record, envelope)?;
    if report != replayed {
        return Err(fail("PV_REPLAY_MISMATCH"));
    }
    let hash = |v: &Value| -> Result<String> { Ok(sha256_hex(&to_canonical_bytes(v)?)) };
    let identity = json!({"schema":"ippan.pv.anchor-bundle-id.v1","profile_version":"1","record_sha256":sha256_hex(record),"envelope_sha256":sha256_hex(envelope)});
    let bundle = hash(&identity)?;
    let replay = json!({"schema":"ippan.pv.anchor-replay-checks.v1","scope":"PV canonicalization/hash/signature only; no ledger or AgentOS replay",
  "record_reparsed":true,"canonical_bytes_reproduced":true,"signature_reverified":true,"report_reproduced":report==replayed,
  "record_sha256":sha256_hex(record),"envelope_sha256":sha256_hex(envelope),"first_report_sha256":hash(&report)?,"second_report_sha256":hash(&replayed)?});
    let original: Value = serde_json::from_slice(record)?;
    let classification = if original["source"]["source_type"] == "pv_simulator" {
        "simulated"
    } else {
        "source classification not established by this verifier"
    };
    let markdown=format!("# PV evidence verification\n\nRecord: {}\n\nOriginal canonical bytes: {}\n\nNative PV canonicalization and Ed25519 verification completed twice with identical results.\n\nCoverage: one signed PV record only. Input: {}. No physical, AgentOS or ledger replay certification.\n",report["record_id"].as_str().unwrap_or("unknown"),sha256_hex(record),classification);
    let manifest = json!({"schema":"ippan.pv.anchor-profile.v1","bundle_id":bundle,"record_id":report["record_id"],"plant_id":report["plant_id"],
  "profile_version":"1","verifier_version":"ippan-pv-agent-record-v1","logical_clock":{"origin":"PV profile producer durable preparation ordinal","unit":"profile tick","value":produced_at_logical},
  "files":{"canonical-record.json":sha256_hex(record),"signature-envelope.json":sha256_hex(envelope),"bundle-identity.json":hash(&identity)?,
   "canonical-report.json":hash(&report)?,"replay-checks.json":hash(&replay)?,"evidence.md":sha256_hex(markdown.as_bytes())}});
    let commitment = json!({"schema_version":"ippan.evidence-l1-anchor-record/1","workflow_type":"pv-evidence-verification","workflow_version":"1",
  "verifier_version":"ippan-pv-agent-record-v1","evidence_bundle_id":bundle,"input_hash":sha256_hex(record),"canonical_report_hash":hash(&report)?,
  "manifest_hash":hash(&manifest)?,"replay_checks_hash":hash(&replay)?,"evidence_md_hash":sha256_hex(markdown.as_bytes()),"produced_at_logical":produced_at_logical});
    Ok(
        json!({"bundle_identity":identity,"canonical_report":report,"replay_checks":replay,"evidence_md":markdown,"manifest":manifest,"commitment":commitment}),
    )
}

/// Reserve a producer ordinal durably before building the profile. Repeated
/// preparation of identical original bytes reuses the same immutable profile.
pub fn stable_profile(directory: &Path, record: &[u8], envelope: &[u8]) -> Result<Value> {
    let _lock = lock(directory)?;
    verify_record(record, envelope)?;
    let identity = format!("{}:{}", sha256_hex(record), sha256_hex(envelope));
    let path = directory.join("profiles.json");
    let mut index: Value = if path.exists() {
        serde_json::from_slice(&fs::read(&path)?)?
    } else {
        json!({"next":1,"profiles":{}})
    };
    if let Some(old) = index["profiles"].get(&identity) {
        let tick = old["commitment"]["produced_at_logical"]
            .as_u64()
            .ok_or_else(|| fail("PV_PROFILE_INDEX_INVALID"))?;
        if *old != profile_artifacts(record, envelope, tick)? {
            return Err(fail("PV_PROFILE_INDEX_MISMATCH"));
        }
        return Ok(old.clone());
    }
    let tick = index["next"]
        .as_u64()
        .ok_or_else(|| fail("PV_PROFILE_INDEX_INVALID"))?;
    let profile = profile_artifacts(record, envelope, tick)?;
    index["next"] = json!(tick
        .checked_add(1)
        .ok_or_else(|| fail("PV_PROFILE_INDEX_EXHAUSTED"))?);
    index["profiles"][&identity] = profile.clone();
    let temporary = directory.join("profiles.tmp");
    let mut f = File::create(&temporary)?;
    f.write_all(&serde_json::to_vec(&index)?)?;
    f.sync_all()?;
    drop(f);
    fs::rename(temporary, path)?;
    Ok(profile)
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Instance {
    pub endpoint: String,
    pub node_id: String,
}
impl Instance {
    pub fn validate(&self) -> Result<()> {
        let u = url::Url::parse(&self.endpoint).map_err(|_| fail("NATIVE_ENDPOINT_INVALID"))?;
        if !u.username().is_empty()
            || u.password().is_some()
            || u.query().is_some()
            || u.fragment().is_some()
            || !["", "/"].contains(&u.path())
            || !hex_size(&self.node_id, 64)
            || !(u.scheme() == "https"
                || (u.scheme() == "http"
                    && matches!(u.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))))
        {
            return Err(fail("NATIVE_ENDPOINT_OR_IDENTITY_INVALID"));
        }
        Ok(())
    }
}

/// Validate only the transport shape. Native SDK construction/validation is
/// mandatory before preparation; the ledger independently validates v2.
fn validate_request(v: &Value) -> Result<()> {
    let fields = [
        "schema_version",
        "anchor_hash",
        "operator_key_ref",
        "operator_public_key",
        "signature",
        "commitment",
    ];
    let obj = v
        .as_object()
        .ok_or_else(|| fail("NATIVE_REQUEST_INVALID"))?;
    let commitment = v["commitment"]
        .as_object()
        .ok_or_else(|| fail("NATIVE_COMMITMENT_INVALID"))?;
    let names = [
        "schema_version",
        "workflow_type",
        "workflow_version",
        "verifier_version",
        "evidence_bundle_id",
        "input_hash",
        "canonical_report_hash",
        "manifest_hash",
        "replay_checks_hash",
        "evidence_md_hash",
        "produced_at_logical",
    ];
    if obj.len() != fields.len()
        || fields.iter().any(|k| !obj.contains_key(*k))
        || commitment.len() != names.len()
        || names.iter().any(|k| !commitment.contains_key(*k))
        || v["schema_version"] != "ippan.evidence-l1-anchor-submit-request/2"
        || commitment["schema_version"] != "ippan.evidence-l1-anchor-record/1"
        || !commitment["produced_at_logical"].is_u64()
    {
        return Err(fail("NATIVE_SIGNED_V2_REQUIRED"));
    }
    for name in ["anchor_hash", "operator_public_key"] {
        if !v[name].as_str().is_some_and(|s| hex_size(s, 64)) {
            return Err(fail("NATIVE_HEX_INVALID"));
        }
    }
    if !v["signature"].as_str().is_some_and(|s| hex_size(s, 128)) {
        return Err(fail("NATIVE_SIGNATURE_INVALID"));
    }
    for name in [
        "evidence_bundle_id",
        "input_hash",
        "canonical_report_hash",
        "manifest_hash",
        "replay_checks_hash",
        "evidence_md_hash",
    ] {
        if !commitment[name].as_str().is_some_and(|s| hex_size(s, 64)) {
            return Err(fail("NATIVE_HEX_INVALID"));
        }
    }
    if !v["operator_key_ref"]
        .as_str()
        .is_some_and(|s| s.starts_with("key:"))
    {
        return Err(fail("NATIVE_OPERATOR_INVALID"));
    }
    Ok(())
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Job {
    pub schema: String,
    pub instance: Instance,
    pub anchor_hash: String,
    pub evidence_bundle_id: String,
    pub request: Value,
    pub request_sha256: String,
    pub state: String,
    pub attempts: u64,
    pub native_response: Option<Value>,
    pub observation: Option<Value>,
    pub last_error: Option<String>,
    pub recovered_after_uncertain: bool,
}
fn lock(directory: &Path) -> Result<File> {
    fs::create_dir_all(directory)?;
    let f = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join("job.lock"))?;
    f.try_lock_exclusive()
        .map_err(|_| fail("NATIVE_JOB_BUSY"))?;
    Ok(f)
}
fn persist(directory: &Path, j: &Job) -> Result<()> {
    let temporary = directory.join("job.tmp");
    let mut f = File::create(&temporary)?;
    f.write_all(&serde_json::to_vec_pretty(j)?)?;
    f.sync_all()?;
    drop(f);
    fs::rename(temporary, directory.join("job.json"))?;
    Ok(())
}
fn load(directory: &Path) -> Result<Job> {
    let j: Job = serde_json::from_slice(&fs::read(directory.join("job.json"))?)?;
    j.instance.validate()?;
    validate_request(&j.request)?;
    if j.schema != "ippan.pv.native-anchor-job.v1"
        || j.anchor_hash != j.request["anchor_hash"]
        || j.evidence_bundle_id != j.request["commitment"]["evidence_bundle_id"]
        || j.request_sha256 != sha256_hex(&serde_json::to_vec(&j.request)?)
    {
        return Err(fail("NATIVE_JOB_INTEGRITY_FAILURE"));
    }
    Ok(j)
}
pub fn prepare(directory: &Path, instance: Instance, request: Value) -> Result<Job> {
    let _lock = lock(directory)?;
    instance.validate()?;
    validate_request(&request)?;
    let digest = sha256_hex(&serde_json::to_vec(&request)?);
    if directory.join("job.json").exists() {
        let j = load(directory)?;
        if j.instance != instance || j.request_sha256 != digest {
            return Err(fail("NATIVE_JOB_IMMUTABLE_BINDING_MISMATCH"));
        }
        return Ok(j);
    }
    let j = Job {
        schema: "ippan.pv.native-anchor-job.v1".into(),
        instance,
        anchor_hash: request["anchor_hash"].as_str().unwrap().into(),
        evidence_bundle_id: request["commitment"]["evidence_bundle_id"]
            .as_str()
            .unwrap()
            .into(),
        request,
        request_sha256: digest,
        state: "not_sent".into(),
        attempts: 0,
        native_response: None,
        observation: None,
        last_error: None,
        recovered_after_uncertain: false,
    };
    persist(directory, &j)?;
    Ok(j)
}
pub fn status(directory: &Path) -> Result<Job> {
    let _lock = lock(directory)?;
    load(directory)
}

pub struct Client {
    instance: Instance,
    agent: ureq::Agent,
    token: Option<String>,
}
impl Client {
    pub fn new(instance: Instance, token: Option<String>, timeout: Duration) -> Result<Self> {
        instance.validate()?;
        if token
            .as_ref()
            .is_some_and(|s| s.is_empty() || s.chars().any(char::is_control))
        {
            return Err(fail("NATIVE_TOKEN_INVALID"));
        }
        Ok(Self {
            instance,
            agent: ureq::AgentBuilder::new()
                .redirects(0)
                .timeout(timeout)
                .build(),
            token,
        })
    }
    fn url(&self, path: &str) -> String {
        format!("{}{}", self.instance.endpoint.trim_end_matches('/'), path)
    }
    fn get(&self, path: &str) -> Result<Option<Value>> {
        match self.agent.get(&self.url(path)).call() {
            Ok(r) => Ok(Some(
                r.into_json().map_err(|_| fail("NATIVE_RESPONSE_INVALID"))?,
            )),
            Err(ureq::Error::Status(404, _)) => Ok(None),
            Err(ureq::Error::Status(code, _)) => Err(fail(&format!("NATIVE_HTTP_{code}"))),
            Err(_) => Err(fail("NATIVE_UNAVAILABLE")),
        }
    }
    pub fn identity(&self) -> Result<()> {
        let v = self
            .get("/v1/network/nodes")?
            .ok_or_else(|| fail("NATIVE_IDENTITY_UNAVAILABLE"))?;
        let nodes = v["nodes"]
            .as_array()
            .ok_or_else(|| fail("NATIVE_IDENTITY_INVALID"))?;
        if nodes.len() != 1 || nodes[0]["node_id"] != self.instance.node_id {
            return Err(fail("NATIVE_INSTANCE_MISMATCH"));
        }
        Ok(())
    }
    pub fn observe(&self, request: &Value) -> Result<Value> {
        validate_request(request)?;
        self.identity()?;
        let hash = request["anchor_hash"].as_str().unwrap();
        let bundle = request["commitment"]["evidence_bundle_id"]
            .as_str()
            .unwrap();
        let view = match self.get(&format!("/v1/anchors/{hash}"))? {
            Some(v) => v,
            None => {
                return Ok(
                    json!({"state":"not_found","anchor_hash":hash,"instance":self.instance,"checked_at_unix_ms":now_ms()}),
                )
            }
        };
        let by_bundle = self
            .get(&format!("/v1/anchors/by-bundle/{bundle}"))?
            .ok_or_else(|| fail("NATIVE_BUNDLE_LOOKUP_MISSING"))?;
        if view["anchor_hash"] != request["anchor_hash"]
            || by_bundle["anchor_hash"] != request["anchor_hash"]
            || view["commitment"] != request["commitment"]
            || view["evidence_bundle_id"] != bundle
            || view["operator_key_ref"] != request["operator_key_ref"]
            || view["operator_public_key"] != request["operator_public_key"]
            || view["signature"] != request["signature"]
        {
            return Err(fail("NATIVE_COMMITMENT_OR_OPERATOR_MISMATCH"));
        }
        let verify = match self
            .agent
            .post(&self.url("/v1/anchors/verify"))
            .send_json(json!({"anchor_hash":hash,"commitment":request["commitment"]}))
        {
            Ok(r) => r
                .into_json::<Value>()
                .map_err(|_| fail("NATIVE_RESPONSE_INVALID"))?,
            Err(_) => return Err(fail("NATIVE_VERIFICATION_UNAVAILABLE")),
        };
        if verify["verified"] != true
            || verify["anchor_hash_match"] != true
            || verify["commitment_match"] != true
            || verify["anchor_hash"] != hash
        {
            return Err(fail("NATIVE_CORRESPONDENCE_MISMATCH"));
        }
        let round = if let Some(id) = view["round_id"].as_u64() {
            self.get(&format!("/v1/rounds/{id}"))?
        } else {
            None
        };
        let state = if view["status"] == "confirmed"
            && view["round_id"].is_u64()
            && view["confirmed_at_logical"].is_u64()
        {
            let r = round
                .as_ref()
                .ok_or_else(|| fail("NATIVE_ROUND_UNAVAILABLE"))?;
            let submitted = view["submitted_at_logical"]
                .as_u64()
                .ok_or_else(|| fail("NATIVE_ROUND_BINDING_MISMATCH"))?;
            if r["round_id"] != view["round_id"]
                || r["status"] != "finalized"
                || r["finalized_at_unix_secs"] != view["confirmed_at_logical"]
                || r["first_block_number"]
                    .as_u64()
                    .map_or(true, |v| submitted < v)
                || r["last_block_number"]
                    .as_u64()
                    .map_or(true, |v| submitted > v)
            {
                return Err(fail("NATIVE_ROUND_BINDING_MISMATCH"));
            }
            "confirmed"
        } else {
            "registered"
        };
        Ok(
            json!({"state":state,"instance":self.instance,"anchor_hash":hash,"anchor":view,"native_verify":verify,
   "round":round,"checked_at_unix_ms":now_ms(),"claim":"native commitment correspondence and node-reported confirmation; no independent full-ledger proof"}),
        )
    }
    fn reconcile_locked(&self, directory: &Path, j: &mut Job) -> Result<()> {
        if self.instance != j.instance {
            return Err(fail("NATIVE_INSTANCE_MISMATCH"));
        }
        match self.observe(&j.request) {
            Ok(value) => {
                let state = value["state"].as_str().unwrap_or("unavailable");
                if state != "not_found" {
                    j.recovered_after_uncertain |= j.state == "uncertain";
                    j.state = state.into();
                    j.last_error = None;
                }
                j.observation = Some(value);
                persist(directory, j)?;
            }
            Err(e) => {
                j.last_error = Some(e.to_string());
                persist(directory, j)?;
                return Err(e);
            }
        }
        Ok(())
    }
    pub fn reconcile(&self, directory: &Path) -> Result<Job> {
        let _lock = lock(directory)?;
        let mut j = load(directory)?;
        self.reconcile_locked(directory, &mut j)?;
        Ok(j)
    }
    pub fn submit(&self, directory: &Path) -> Result<Job> {
        let _lock = lock(directory)?;
        let mut j = load(directory)?;
        self.reconcile_locked(directory, &mut j)?;
        if ["registered", "confirmed"].contains(&j.state.as_str()) {
            return Ok(j);
        }
        // An uncertain send is never automatically repeated merely because GET is
        // currently 404. A later reconcile can recover it; no exactly-once claim.
        if j.state == "uncertain" {
            return Ok(j);
        }
        if !["not_sent", "rejected"].contains(&j.state.as_str()) {
            return Err(fail("NATIVE_JOB_NOT_SUBMITTABLE"));
        }
        let token = self
            .token
            .as_ref()
            .ok_or_else(|| fail("NATIVE_API_TOKEN_REQUIRED"))?;
        j.state = "uncertain".into();
        j.attempts += 1;
        persist(directory, &j)?; // before network
        match self
            .agent
            .post(&self.url("/v1/anchors"))
            .set("authorization", &format!("Bearer {token}"))
            .send_json(j.request.clone())
        {
            Ok(r) => {
                match r.into_json::<Value>() {
                    Ok(v) => {
                        j.native_response = Some(v);
                        j.state = "submitted".into();
                    }
                    Err(_) => j.last_error = Some("NATIVE_RESPONSE_INVALID".into()),
                };
            }
            Err(ureq::Error::Status(code, _)) => {
                j.last_error = Some(format!("NATIVE_HTTP_{code}"));
                if [400, 401, 403, 422].contains(&code) {
                    j.state = "rejected".into();
                }
            }
            Err(_) => j.last_error = Some("NATIVE_SEND_OUTCOME_UNCERTAIN".into()),
        }
        persist(directory, &j)?;
        // A lost response or duplicate rejection may already have durable state.
        let _ = self.reconcile_locked(directory, &mut j);
        Ok(j)
    }
}
