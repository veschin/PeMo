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
