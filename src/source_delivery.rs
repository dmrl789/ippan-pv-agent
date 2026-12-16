//! Durable authenticated delivery of existing signed PV bytes to Energy L2.
//! No signing seed, source regeneration or L1 publication is performed here.
use crate::{
    canonical::to_canonical_bytes, hashing::sha256_hex, native_anchor::verify_record, Error, Result,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::Path,
    time::Duration,
};

fn fail(code: &str) -> Error {
    Error::Anchor(code.into())
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Destination {
    pub endpoint: String,
    pub organization: String,
    pub plant: String,
    pub source_id: String,
}
impl Destination {
    fn validate(&self) -> Result<()> {
        let u = url::Url::parse(&self.endpoint).map_err(|_| fail("L2_ENDPOINT_INVALID"))?;
        if !u.username().is_empty()
            || u.password().is_some()
            || u.query().is_some()
            || u.fragment().is_some()
            || u.path() != "/"
            || (u.scheme() != "https"
                && !(u.scheme() == "http"
                    && matches!(u.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"))))
        {
            return Err(fail("L2_ENDPOINT_INVALID"));
        }
        for id in [&self.organization, &self.plant, &self.source_id] {
            if id.is_empty()
                || id.len() > 160
                || !id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "._:-".contains(c))
            {
                return Err(fail("L2_SCOPE_INVALID"));
            }
        }
        Ok(())
    }
    fn url(&self, suffix: &str) -> String {
        format!(
            "{}/api/custody/v1/orgs/{}/plants/{}/source-records{}",
            self.endpoint.trim_end_matches('/'),
            self.organization,
            self.plant,
            suffix
        )
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeliveryJob {
    pub schema: String,
    pub destination: Destination,
    pub custody_id: String,
    pub record_id: String,
    pub record_sha256: String,
    pub envelope_sha256: String,
    pub request_sha256: String,
    pub request: Value,
    pub state: String,
    pub attempts: u64,
    pub last_error: Option<String>,
    pub receipt: Option<Value>,
}
fn lock(directory: &Path) -> Result<File> {
    fs::create_dir_all(directory)?;
    let f = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join("delivery.lock"))?;
    f.try_lock_exclusive()
        .map_err(|_| fail("L2_DELIVERY_BUSY"))?;
    Ok(f)
}
fn hash(value: &Value) -> Result<String> {
    Ok(sha256_hex(&to_canonical_bytes(value)?))
}
fn persist(directory: &Path, job: &DeliveryJob) -> Result<()> {
    let tmp = directory.join("delivery.tmp");
    let mut f = File::create(&tmp)?;
    f.write_all(&serde_json::to_vec_pretty(job)?)?;
    f.sync_all()?;
    drop(f);
    fs::rename(tmp, directory.join("delivery.json"))?;
    Ok(())
}
fn load(directory: &Path) -> Result<DeliveryJob> {
    let j: DeliveryJob = serde_json::from_slice(&fs::read(directory.join("delivery.json"))?)?;
    j.destination.validate()?;
    let record = STANDARD
        .decode(
            j.request["record_b64"]
                .as_str()
                .ok_or_else(|| fail("L2_DELIVERY_CORRUPT"))?,
        )
        .map_err(|_| fail("L2_DELIVERY_CORRUPT"))?;
    let envelope = STANDARD
        .decode(
            j.request["envelope_b64"]
                .as_str()
                .ok_or_else(|| fail("L2_DELIVERY_CORRUPT"))?,
        )
        .map_err(|_| fail("L2_DELIVERY_CORRUPT"))?;
    verify_record(&record, &envelope)?;
    if j.schema != "ippan.pv.l2-delivery/1"
        || hash(&j.request)? != j.request_sha256
        || sha256_hex(&record) != j.record_sha256
        || sha256_hex(&envelope) != j.envelope_sha256
        || j.request["source_id"] != j.destination.source_id
    {
        return Err(fail("L2_DELIVERY_CORRUPT"));
    }
    let value: Value = serde_json::from_slice(&record)?;
    if value["record_id"] != j.record_id
        || value["plant_id"] != j.destination.plant
        || value["source"]["source_id"] != j.destination.source_id
        || custody_id(&j.destination, &j.record_id)? != j.custody_id
    {
        return Err(fail("L2_DELIVERY_CORRUPT"));
    }
    Ok(j)
}
pub fn custody_id(d: &Destination, record_id: &str) -> Result<String> {
    hash(
        &json!({"domain":"energy.l2.source-record-id/1","organization":d.organization,"plant":d.plant,"source_id":d.source_id,"record_id":record_id}),
    )
}
pub fn prepare(
    directory: &Path,
    destination: Destination,
    record: &[u8],
    envelope: &[u8],
) -> Result<DeliveryJob> {
    let _lock = lock(directory)?;
    destination.validate()?;
    let verified = verify_record(record, envelope)?;
    let value: Value = serde_json::from_slice(record)?;
    if value["plant_id"] != destination.plant
        || value["source"]["source_id"] != destination.source_id
    {
        return Err(fail("L2_DELIVERY_SOURCE_CONTEXT_MISMATCH"));
    }
    let request = json!({"schema":"energy.l2.source-delivery/1","source_id":destination.source_id,"record_b64":STANDARD.encode(record),"envelope_b64":STANDARD.encode(envelope)});
    let request_sha256 = hash(&request)?;
    if directory.join("delivery.json").exists() {
        let j = load(directory)?;
        if j.destination != destination || j.request_sha256 != request_sha256 {
            return Err(fail("L2_DELIVERY_IMMUTABLE"));
        }
        return Ok(j);
    }
    let record_id = verified["record_id"]
        .as_str()
        .ok_or_else(|| fail("L2_DELIVERY_CORRUPT"))?
        .to_owned();
    let job = DeliveryJob {
        schema: "ippan.pv.l2-delivery/1".into(),
        custody_id: custody_id(&destination, &record_id)?,
        destination,
        record_id,
        record_sha256: sha256_hex(record),
        envelope_sha256: sha256_hex(envelope),
        request_sha256,
        request,
        state: "prepared".into(),
        attempts: 0,
        last_error: None,
        receipt: None,
    };
    persist(directory, &job)?;
    Ok(job)
}
pub fn status(directory: &Path) -> Result<DeliveryJob> {
    let _lock = lock(directory)?;
    load(directory)
}
fn matched(j: &DeliveryJob, view: &Value) -> bool {
    view["schema"] == "energy.l2.source-record-view/1"
        && view["custody"]["id"] == j.custody_id
        && view["custody"]["organization"] == j.destination.organization
        && view["custody"]["plant"] == j.destination.plant
        && view["custody"]["source_id"] == j.destination.source_id
        && view["custody"]["record_sha256"] == j.record_sha256
        && view["custody"]["envelope_sha256"] == j.envelope_sha256
        && view["checks"]["signature_valid_at_acceptance"] == true
        && view["checks"]["source_authorized_at_acceptance"] == true
}
pub fn deliver(directory: &Path, token: &str, timeout: Duration) -> Result<DeliveryJob> {
    let _lock = lock(directory)?;
    let mut j = load(directory)?;
    if token.is_empty() || token.chars().any(char::is_control) {
        return Err(fail("L2_DELIVERY_CREDENTIAL_INVALID"));
    }
    let agent = ureq::AgentBuilder::new()
        .redirects(0)
        .timeout(timeout)
        .build();
    match agent
        .get(&j.destination.url(&format!("/{}", j.custody_id)))
        .set("Authorization", &format!("Bearer {token}"))
        .call()
    {
        Ok(r) => {
            let view: Value = r
                .into_json()
                .map_err(|_| fail("L2_DELIVERY_RESPONSE_INVALID"))?;
            if matched(&j, &view) {
                j.state = "delivered".into();
                j.last_error = None;
                j.receipt = Some(view);
                persist(directory, &j)?;
                return Ok(j);
            }
        }
        Err(ureq::Error::Status(404, _)) => {}
        Err(_) => {
            j.last_error = Some("L2_DELIVERY_LOOKUP_UNAVAILABLE_OR_DENIED".into());
            persist(directory, &j)?;
            return Err(fail("L2_DELIVERY_LOOKUP_UNAVAILABLE_OR_DENIED"));
        }
    }
    j.state = "uncertain".into();
    j.attempts += 1;
    persist(directory, &j)?;
    match agent
        .post(&j.destination.url(""))
        .set("Authorization", &format!("Bearer {token}"))
        .send_json(j.request.clone())
    {
        Ok(r) => {
            let response: Value = r
                .into_json()
                .map_err(|_| fail("L2_DELIVERY_RESPONSE_INVALID"))?;
            if !matched(&j, &response["record"]) {
                j.last_error = Some("L2_DELIVERY_RECEIPT_MISMATCH".into());
                persist(directory, &j)?;
                return Err(fail("L2_DELIVERY_RECEIPT_MISMATCH"));
            }
            j.receipt = Some(response["record"].clone());
            j.state = "delivered".into();
            j.last_error = None;
            persist(directory, &j)?;
            Ok(j)
        }
        Err(ureq::Error::Status(status, _)) => {
            j.state = "rejected".into();
            j.last_error = Some(format!("L2_DELIVERY_HTTP_{status}"));
            persist(directory, &j)?;
            Err(fail(
                j.last_error.as_deref().unwrap_or("L2_DELIVERY_REJECTED"),
            ))
        }
        Err(_) => {
            j.last_error = Some("L2_DELIVERY_UNCERTAIN".into());
            persist(directory, &j)?;
            Err(fail("L2_DELIVERY_UNCERTAIN"))
        }
    }
}
