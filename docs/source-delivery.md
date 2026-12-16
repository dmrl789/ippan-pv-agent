# Deliver existing signed records to Energy L2

This candidate is stacked on PR #5 (`4a7a24c70b7c12fb9d017309cba764fa968aeb14`). It adds the `pv-source-delivery` companion; existing direct native-anchor commands remain available and are not invoked by this path. It requires the signed-source Energy L2 addition stacked on Energy PR #2. The dashboard consumer is stacked on dashboard PR #10.

Build the source bundle **once** with the existing PV Agent signing functions. Keep the signing key in the authorized PV component. Disable direct publication (`ippan.submit_anchors=false`) for this flow. The companion reads only existing `canonical-record.json` and `signature-envelope.json`, verifies them with the existing PV verifier, and copies their exact bytes into a durable delivery outbox. The record may contain multiple telemetry values for one interval; it is not the 36-column historical CSV. Values already computed by the source are retained as received. No dashboard calculations are signed.

```powershell
pv-source-delivery prepare --directory <private-outbox> --bundle <existing-bundle> --endpoint http://127.0.0.1:8820 --organization alpha --plant palermo-pv-001 --source-id <authorized-source>
pv-source-delivery deliver --directory <private-outbox> --token-env SOURCE_L2_DELIVERY_TOKEN
pv-source-delivery status --directory <private-outbox>
```

The token is supplied through the process environment by the existing protected credential boundary; never put its value in command arguments or logs. `prepare` accepts no private key. The L2 must independently authorize the actual public key for the organization/plant/source; a matching key label does not establish trust.

The outbox fixes endpoint, scope, source ID, derived custody ID, hashes, original byte strings, signature and source time. An OS lock, flushed atomic writes and persisted uncertain intent cover interruption. `deliver` first reconciles the known custody ID and checks exact accepted record/envelope/context. A lost L2 response is recovered from that receipt; where no receipt exists, only the same idempotent L2 payload can be retried. Recreating the source bundle to retry would change the evidence and is not supported. Same identity/different content is sent to L2 quarantine and fails delivery rather than replacing the accepted record.

`delivered` means **L2 custody acknowledged**, not L1 finalized. The L2 alone controls the authorized native publisher and its stricter uncertain-native-attempt policy; this companion never starts an L1 publisher or needs its admission key/bearer.

Validation on Windows using the existing Rust 1.94 toolchain: 96 tests passed, including two new tests using real generated Ed25519 source signatures and a disposable HTTP server losing the first custody response; recovery used the same original outbox and one POST in that fixture. Fmt, Clippy with warnings denied and release binaries passed. These HTTP fixtures are not real-ledger proofs. The separate integrated local proof registered one simulated source record on the unchanged native node, while L2 tests rejected a second actual public key with the same key_ref, wrong-plant authorization, altered signed data and a revoked key after checkpoint restore. See the Energy source validation report for exact native references and limitations.
