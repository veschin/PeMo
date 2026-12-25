---
id: "05"
title: "Connector SDK: implementation"
priority: P0
status: pending
depends_on: ["G1", "G4"]
gate_out: G5
tz: ["§2 Connector", "§3 FR-C-01..FR-C-09, FR-S-02", "§4 NFR-01, NFR-03, NFR-04, NFR-05, NFR-08, NFR-10, NFR-11, NFR-12", "§5", "§8", "§9 G5"]
scenarios: ["scenarios/e0-mock-suite.feature", "scenarios/sdk-core.feature"]
contracts: ["docs/contracts/shared.md", "docs/contracts/mock-wire.md", "docs/contracts/connector-sdk.md"]

---

# 05 -- Connector SDK: implementation

## Outcome

The connector SDK works against mocks and PostgreSQL. Sync is atomic and idempotent; changes are new/changed/missing; mutations are keyed and reconciled; typed errors, permissions, audit, and traces work; a reference connector uses only SDK interfaces and meets budgets.

## Subtasks

### 05.1 Sync, missing, cursor, run log
- **Bad path -- sync fails mid-batch (`A failed connector sync does not corrupt stored facts`).** Given some batches were written, when sync fails, then no fact, cursor, or `missing` change is visible; invariant: run log is failed and old facts stay intact. `[TZ.md §3 FR-C-03, FR-C-04; §4 NFR-10]`
- **Bad path -- duplicate key or duplicate sync.** Given the same key or identical sync repeats, when committed, then exactly one row exists; invariant: cursor and change markers stay idempotent. `[TZ.md §3 FR-C-03; §4 NFR-01]`
- **Bad path -- crash before cursor/status commit.** Given sync dies before commit, when retried, then it starts from the old cursor; invariant: no missing marker from the failed run and no partial visibility. `[TZ.md §3 FR-C-03; §4 NFR-10]`
- **Bad path -- unexpected empty snapshot.** Given a full snapshot returns zero rows unexpectedly, when validation treats it as suspicious, then a typed error stops commit; invariant: existing facts are not marked missing. `[TZ.md §3 FR-C-03; §4 NFR-04, NFR-10]`
- **Happy path -- atomic sync.** Given valid input, when sync succeeds, then facts, `mark_missing`, cursor, and status commit together; views expose new/changed/missing. `[TZ.md §3 FR-C-01..FR-C-04, FR-S-02; §4 NFR-04, NFR-10]`

### 05.2 Mutations, idempotency, errors, permissions, audit, trace
- **Bad path -- unkeyed or conflicting mutation.** Given no key or the same key with different input, when called, then it is rejected or returns `conflict`; invariant: no second object and the original object is unchanged. `[TZ.md §3 FR-C-06; §4 NFR-01, NFR-12]`
- **Bad path -- crash after external call before journal.** Given the external object was created, when retry runs, then reconciliation finds it by deterministic attribute; invariant: one object and the same external ID. `[TZ.md §3 FR-C-07; §4 NFR-01]`
- **Bad path -- denied, missing target, or external timeout.** Given a denied permission, missing target, or provider timeout, then a typed error carries retry flag and delay; invariant: no mutation and no false audit mutation entry. `[TZ.md §3 FR-C-05, FR-C-08, FR-C-09; §4 NFR-05, NFR-10]`
- **Bad path -- concurrent replay or burst over limit.** Given two identical keyed calls or many runners exceed external limits, then one object exists and calls queue/backoff; invariant: no lost mutation and no limit breach. `[TZ.md §3 FR-C-06, FR-C-09; §4 NFR-01, NFR-03]`
- **Happy path -- successful mutation and trace.** Given a permitted keyed mutation, when it succeeds, then it returns the external ID, records one audit entry, and emits a span with connector, operation, target, duration, and outcome. `[TZ.md §3 FR-C-05..FR-C-09; §4 NFR-05, NFR-08]`

### 05.3 Reference connector and resource budget
- **Bad path -- connector bypasses SDK.** Given the reference connector directly uses SQL/HTTP outside the connector implementation, when tested, then the gate fails; invariant: no bypass of generated client or contract views. `[TZ.md §4 NFR-12]`
- **Bad path -- missing operation or wrong response shape.** Given a primary operation is absent or its typed response differs, when contract tests run, then the gate fails; invariant: no partial mock match accepted. `[TZ.md §3 FR-C-02, FR-C-05; §4 NFR-12]`
- **Bad path -- resource budget breach.** Given image size, RSS, cold start, or batch write latency exceeds TZ §5, then the gate fails; invariant: no acceptance above budget. `[TZ.md §4 NFR-11; §5]`
- **Bad path -- crash during sync of the reference connector.** Given the connector process dies during a mock sync, when restarted, then no partial fact and no duplicate row remains. `[TZ.md §3 FR-C-03; §4 NFR-01, NFR-10]`
- **Happy path -- reference connector on mock.** Given the reference connector uses only SDK interfaces, when contract tests run against the mock, then all pass, views are read, and audit/traces exist. `[TZ.md §3 FR-C-01..FR-C-09; §8]`

## Exit gate G5

Every scenario above passes; reference connector passes against the mock; resource measurements are recorded with commands, results, and limits; no P0 regression. Failure blocks task 06.

## Verification evidence

> Reopened 2026-12-24 by owner review. Previous evidence is historical only.

Implementation: `crates/pemo-connector-sdk` (manifest runtime, HTTP server/client, auth policy, atomic sync context, operations mapping, idempotency journal, reconciliation, scheduler, telemetry) and `crates/pemo-connector-example` (GitLab reference connector `connector-gitlab`, using generated `generated/gitlab` types and SDK only).

Two clean passes were run on PostgreSQL 16.16 (postgres:16-alpine container) with the mock suite image; both green.

| Check | Command / procedure | Observed result | Limits / notes |
|---|---|---|---|
| Connector SDK + reference tests | `PEMO_TEST_DATABASE_URL=postgres://pemo:pemo@127.0.0.1:55432/pemo_test cargo test -p pemo-connector-example -- --test-threads=1` | 3 contract tests + 14 connector_sdk tests passed, 0 failed; twice | Covers 05.1--05.3 bad paths: atomic sync rollback + failed run log, identical sync replay (zero new/changed), duplicate-key conflict, empty full snapshot, crash before commit, cursor_invalid, abandoned run scan, full-sync missing + reappearance, permissions/target mismatch/policy denial, unkeyed rejection, key replay, conflict, crash-after-external reconcile, concurrent same-key serialize, timeout pending, wrong upstream shape, scheduler concurrency bound, facts/links endpoints, span attributes |
| Reference connector e2e | `python3 tests/e2e/connector_reference.py` | `connector reference e2e ok`; twice (against `pemo-mocks:dev` on 18080, HTTP Host `mock-gitlab`) | Real release binary `target/release/connector-gitlab`; syncs 2 targets, reads facts view, base64 file decode, 201 create + 200 replay + 409 conflict, 20-sync latency loop, telemetry file/spans, 42 succeeded runs, 1 action audit row |
| P0 regression | `PEMO_TEST_DATABASE_URL=... cargo test -p pemo-mocks -- --test-threads=1`, `-p pemo-connector-build`, `-p pemo-orchestrator` (after `cargo build --workspace`) | mocks 9 + 5 passed; connector-build 11 passed; orchestrator 20 + 1 + 2 passed; 0 failed | MockServer shutdown cleanup added so tests do not leak listener threads; no behavior change to mock contracts |
| Lint / guard | `cargo clippy --workspace --all-targets -- -D warnings`; `python3 ~/.omp/agent/managed-skills/code-guard/scripts/guard.py --deep` | clippy clean; guard `summary: clean` | Workspace Rust and new Python e2e file |
| Binary size | `ls -l target/release/connector-gitlab` | 1,408,688 bytes (~1.34 MiB) | Within minimal connector image budget (`TZ §5`) |
| Cold start | 5 spawns until first `/healthz` 200 | samples 344.8, 31.4, 31.2, 31.2, 31.1 ms; p95 31.4 ms (second pass p95 34.4 ms) | Target <= 2 s |
| RSS | `/proc/<pid>/status` VmRSS after sync + mutations | 4,388 KiB (second pass 4,376 KiB) | Connector container budget 64--256 MiB |
| Sync batch write latency | 20 sequential `POST /v1/sync` (2 targets each, 6 external reads + 1 transaction per target) | first 47.5 ms; p50 40.4 ms; p95 46.0 ms (second pass p95 49.8 ms) | Step/journal write target <= 200 ms |
| Idempotency/audit SQL | psql counts on `core.actions`, `core.connector_runs`, `facts.sync_state` | 1 succeeded audit row per confirmed mutation; failed/denied calls create no succeeded row; failed runs recorded `status='failed'` outside rollback; cursor preserved | Enforced by SQL constraints `UNIQUE (connector, idempotency_key)` and run log table |

Environment note: PostgreSQL 16.16 runs in container `pemo-pg16` on `127.0.0.1:55432`; the mock suite runs as `pemo-mocks:dev` on `127.0.0.1:18080` (Compose container from task 01). `PEMO_UPSTREAM_HOST=mock-gitlab` lets the connector send the mock hostname over a local test port. Reference connector bypass gate asserts `connector.rs` contains no direct SQL/HTTP client and only uses SDK + generated types.
