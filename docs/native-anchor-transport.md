# Native signed-v2 companion (development)

`pv-anchor-native` is separate from the existing `pv-agent anchor` command.
It accepts a signed native request prepared and verified by the operator's
native SDK/codec. It does not duplicate commitment hashing or admission signing
and does not accept a signing seed. Existing commands remain compatible.

The public library supplies an explicit PV verification profile: original
canonical record and Ed25519 envelope, two actual PV verification passes,
canonical report, replay-check report, Markdown evidence and a supplemental
manifest. These are new artifacts; historical originals/manifests are untouched.
Replay means PV parsing/canonicalization/hash/signature verification, not ledger
or AgentOS replay. Classification is only labelled simulated when the signed
record declares `source_type=pv_simulator`; physical truth is never established.

`stable-profile --directory PROFILE_INDEX --record RECORD --envelope ENVELOPE`
allocates a durable local profile ordinal once per exact record/envelope pair.
It reuses the saved profile on retries. The ordinal is not UTC or AgentOS time.
Original record SHA-256, bundle identifier and full native commitment anchor
hash have distinct meanings. Supplemental JSON hashes use the existing native
PV canonical JSON implementation; Markdown hashes use exact UTF-8 bytes.

Prepare the externally signed native request before any network submission:

```text
pv-anchor-native prepare --directory JOB --request SIGNED_REQUEST.json --endpoint http://127.0.0.1:PORT --node-id EXPECTED_PUBLIC_NODE_ID
pv-anchor-native status --directory JOB
pv-anchor-native submit --directory JOB --token-env OPERATOR_SUPPLIED_TOKEN_ENV
pv-anchor-native reconcile --directory JOB
```

The bearer value is supplied by a protected operator facility in the child's
environment, never as an argument or in a job. Profile and outbox directories
must be private, backed up and used by one producer. Job locks are operating
system locks released on process exit; concurrent writers fail busy. Files are
synced before an atomic replacement. Prepare refuses changed requests/instances.

Before each send the client checks the pinned node identity, GETs the full
64-character anchor hash, checks the by-bundle result, and invokes native
verification with the expected commitment. Confirmation is separately checked
against the node-reported finalized round, block interval and finalization time.
This is not an independent full-ledger or anchor-in-round Merkle proof. HTTP
loopback identity pinning is a local binding, not remote identity attestation;
remote use requires a trusted HTTPS endpoint.

States: `not_sent`, `uncertain` (persisted before send), `submitted` (response
received), `rejected`, `registered`, `confirmed`. Lost responses reconcile before
any retry. An uncertain send followed by 404 is **not automatically repeated**.
Preserve the job and investigate/reconcile; exactly-once is not promised. A
restored pre-send job also reconciles first against the existing external ledger.
Never restore a ledger backwards merely to match an application backup.

Run `cargo test --locked`, `cargo fmt --all -- --check` and
`cargo clippy --locked --all-targets -- -D warnings`. With the built executable,
`PV_NATIVE_EXE=... python tests/native_transport.py` exercises synthetic HTTP
faults, concurrency, immutable requests, rejection, pending/confirmed distinction,
lost-response recovery and unavailable/wrong-instance behavior. Synthetic
transport fixtures are not real ledger proofs. Real integration evidence is
kept in the integrating application's private test environment, not this repo.
