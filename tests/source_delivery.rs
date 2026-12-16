//! Actual source signatures; disposable HTTP transport fixture, not an L1 proof.
mod common;
use ippan_pv_agent::{
    bundle::{build_bundle, BuildOptions},
    demo::palermo_raw_input,
    signing::OperatorKey,
    source_delivery::*,
};
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc,
    },
    thread,
    time::Duration,
};

fn signed() -> (tempfile::TempDir, Vec<u8>, Vec<u8>) {
    let temp = tempfile::tempdir().unwrap();
    let key = OperatorKey::generate_demo("synthetic-delivery-key");
    let built = build_bundle(
        &common::make_config(temp.path()),
        &palermo_raw_input(),
        &[],
        &key,
        &BuildOptions::default(),
    )
    .unwrap();
    let r = std::fs::read(built.bundle_dir.join("canonical-record.json")).unwrap();
    let e = std::fs::read(built.bundle_dir.join("signature-envelope.json")).unwrap();
    (temp, r, e)
}
fn destination(endpoint: String) -> Destination {
    Destination {
        endpoint,
        organization: "alpha".into(),
        plant: "palermo-pv-001".into(),
        source_id: "pvlib-openmeteo-palermo-v2".into(),
    }
}

#[test]
fn preparation_keeps_original_signature_times_and_rejects_context_or_content_changes() {
    let (_source, r, e) = signed();
    let temp = tempfile::tempdir().unwrap();
    let d = destination("http://127.0.0.1:19000".into());
    let first = prepare(temp.path(), d.clone(), &r, &e).unwrap();
    assert_eq!(
        first.request,
        prepare(temp.path(), d.clone(), &r, &e).unwrap().request
    );
    assert_eq!(first.request, status(temp.path()).unwrap().request);
    let mut changed = d.clone();
    changed.endpoint = "http://127.0.0.1:19001".into();
    assert!(prepare(temp.path(), changed, &r, &e).is_err());
    let mut altered = r.clone();
    altered[1] = b'x';
    assert!(prepare(temp.path(), d, &altered, &e).is_err());
    let malicious = destination("http://user:password@127.0.0.1:19000".into());
    assert!(prepare(tempfile::tempdir().unwrap().path(), malicious, &r, &e).is_err());
}

#[test]
fn lost_l2_response_recovers_original_durable_delivery_without_another_post() {
    let (_source, r, e) = signed();
    let temp = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let first = prepare(temp.path(), destination(endpoint), &r, &e).unwrap();
    let view = json!({"schema":"energy.l2.source-record-view/1","custody":{"id":first.custody_id,"organization":"alpha","plant":"palermo-pv-001","source_id":first.destination.source_id,"record_sha256":first.record_sha256,"envelope_sha256":first.envelope_sha256},"checks":{"signature_valid_at_acceptance":true,"source_authorized_at_acceptance":true}});
    let posts = Arc::new(AtomicUsize::new(0));
    let done = Arc::new(AtomicBool::new(false));
    let p = posts.clone();
    let stop = done.clone();
    let expected = first.request.clone();
    let server = thread::spawn(move || {
        let mut accepted = false;
        while !stop.load(Ordering::SeqCst) {
            let (mut socket, _) = match listener.accept() {
                Ok(s) => s,
                Err(_) => {
                    thread::sleep(Duration::from_millis(5));
                    continue;
                }
            };
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut reader = BufReader::new(socket.try_clone().unwrap());
            let mut request = String::new();
            reader.read_line(&mut request).unwrap();
            let mut length = 0;
            let mut authorization = false;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" || line.is_empty() {
                    break;
                }
                if line.to_lowercase().starts_with("content-length:") {
                    length = line
                        .split(':')
                        .nth(1)
                        .unwrap()
                        .trim()
                        .parse::<usize>()
                        .unwrap();
                }
                if line.trim() == "Authorization: Bearer synthetic-delivery-bearer" {
                    authorization = true;
                }
            }
            assert!(authorization);
            let mut bytes = vec![0; length];
            reader.read_exact(&mut bytes).unwrap();
            if request.starts_with("POST ") {
                assert!(request.contains("/source-records "));
                assert_eq!(serde_json::from_slice::<Value>(&bytes).unwrap(), expected);
                p.fetch_add(1, Ordering::SeqCst);
                accepted = true;
                drop(socket);
                continue;
            }
            let (status, body) = if accepted {
                ("200 OK", serde_json::to_vec(&view).unwrap())
            } else {
                ("404 Not Found", b"{}".to_vec())
            };
            write!(socket,"HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",body.len()).unwrap();
            socket.write_all(&body).unwrap();
        }
    });
    assert!(deliver(
        temp.path(),
        "synthetic-delivery-bearer",
        Duration::from_secs(2)
    )
    .is_err());
    assert_eq!(status(temp.path()).unwrap().state, "uncertain");
    let resumed = deliver(
        temp.path(),
        "synthetic-delivery-bearer",
        Duration::from_secs(2),
    )
    .unwrap();
    assert_eq!(resumed.state, "delivered");
    assert_eq!(resumed.request, first.request);
    assert_eq!(resumed.attempts, 1);
    assert_eq!(posts.load(Ordering::SeqCst), 1);
    deliver(
        temp.path(),
        "synthetic-delivery-bearer",
        Duration::from_secs(2),
    )
    .unwrap();
    assert_eq!(posts.load(Ordering::SeqCst), 1);
    assert!(!std::fs::read_to_string(temp.path().join("delivery.json"))
        .unwrap()
        .contains("synthetic-delivery-bearer"));
    done.store(true, Ordering::SeqCst);
    server.join().unwrap();
}
