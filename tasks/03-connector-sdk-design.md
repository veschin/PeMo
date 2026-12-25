---
id: "03"
title: "Connector SDK: design"
priority: P0
status: pending
depends_on: ["G1"]
gate_out: G3
tz: ["§2 Connector", "§3 FR-C-01..FR-C-09, FR-S-02, FR-S-03", "§4 NFR-01, NFR-03, NFR-04, NFR-05, NFR-08, NFR-10, NFR-12", "§8", "§9 G3"]
scenarios: ["scenarios/e0-mock-suite.feature", "scenarios/sdk-core.feature"]
contracts_out: ["docs/contracts/connector-sdk.md"]
contracts: ["docs/contracts/shared.md", "docs/contracts/mock-wire.md"]

---

# 03 -- Connector SDK: design

## Outcome

A complete connector SDK contract covering manifest, versioned facts, atomic sync, typed read/mutate API, idempotency and reconciliation, typed errors, permissions, audit, multi-runner limits, and trace points. Every mock operation and P0 connector scenario maps to a rule.

## Verification evidence

> Reopened 2026-12-24 by owner review. Previous evidence is historical only.

Contract: `docs/contracts/connector-sdk.md` (sections 1--16).

| Requirement | Where covered | Observed result |
|---|---|---|
| Manifest schema, validation, unknown fields, stable keys, field types, unkeyed mutation forbidden | §1.1, §1.2, §15.1 | All invalid-manifest bad paths return `manifest_invalid`/`unkeyed_mutation_forbidden` and write no artifacts |
| Deterministic generated artifacts, drift, compile, DDL, view fields | §2, §3, §15.2--15.3 | Sorted paths, LF, no timestamps; mutation clients require `IdempotencyKey`; view fields include version/hash/change/missing columns |
| Versioned facts, change markers, read-only views | §3 | `core` rows keyed by deterministic `entity_key`; views expose `change_kind`, `is_missing`, `missing_since` |
| Atomic sync, cursor, missing, empty snapshot, run log, duplicate key | §4, §15.4 | Single commit transaction; rollback keeps facts/cursor/missing; failed run logged separately |
| HTTP operation shape, validation, error envelope | §5, §8 | `POST /v1/operations/{operation}`, typed target/input/output, shared error envelope |
| Idempotency, conflict, concurrent duplicate, reconciliation, audit | §6, §15.5 | Journal in `core.actions`; same key+input replays one ID; different input 409; reconciliation before create; no false mutation audit |
| JWT auth, permissions, target scope, untrusted content | §7, §15.6 | HS256 claims, recipe policy map, exact target scope, no scope widening from external text |
| Multi-runner queue, backoff, overload | §9, §15.7 | Global ceiling 8 external calls, priority queue, `retry_after_ms`, per-connector isolation, serialized sync/key |
| Trace/metrics attributes | §10, §15.8 | Connector/operation/target/trace attributes for sync, read, mutation and errors |
| Cross-connector links | §11 | Configuration-owned `core.entity_links`, read-only lookup, no guessed mappings |
| Worked GitLab and Trivy manifests | §12, §13 | Complete manifests for sync/read/mutation; Trivy full snapshot rules |
| Every mock-wire primary operation mapped | §14 | All GitLab, Jira, Confluence, llm, Trivy, SVACE and RAG operations listed with kind/scope/idempotency |
| All 03.1--03.3 scenarios covered | §16 | Coverage map maps every scenario to normative sections |

Independent review: `accept` after eight review rounds; all findings closed.

## Contract outputs

- `docs/contracts/connector-sdk.md`: manifest schema (name, contract_version, schedule, entities with stable keys and fields, read/mutation operations), generated artifact paths and deterministic rules, sync context API (`upsert`, `remove`, `cursor`, `log`), atomic success/failure semantics, HTTP operation endpoint shape, `IdempotencyKey` rules, typed error catalog, JWT permission checks, audit record, multi-runner queue/backoff/limits, trace attributes, and worked manifests for GitLab and Trivy.

## Subtasks

### 03.1 Manifest, entities, facts, change contract
- **Bad path -- invalid manifest.** Given a manifest misses a stable key, contract version, entity, or operation schema, when validated, then a typed validation error is returned; invariant: no generated contract or view is accepted. `[TZ.md §3 FR-C-02; §4 NFR-12]`
- **Bad path -- ambiguous fact version/change.** Given a fact has no version/hash or `new/changed/missing` marker, when validation runs, then the contract rejects it; invariant: no runner can see an untyped change. `[TZ.md §3 FR-C-02; §4 NFR-04, NFR-12]`
- **Bad path -- unmapped mock operation.** Given a primary operation in the mock matrix, when it is missing from the manifest contract, then design coverage fails; invariant: no primary operation remains untyped. `[TZ.md §3 FR-C-05; §4 NFR-12]`
- **Bad path -- missing cross-connector link definition.** Given a mapping such as service-to-repository or finding-to-repository has no owner or read-only contract, when reviewed, then the design fails; invariant: configuration owns links and runners only read them. `[TZ.md §3 FR-S-03; §4 NFR-12]`
- **Happy path -- versioned contract.** Given a valid manifest, when compiled, then entities, keys, fields, operations, versioned views, change markers, and mapping references are generated and read-only for runners. `[TZ.md §3 FR-C-02, FR-S-02, FR-S-03; §4 NFR-04, NFR-12]`

### 03.2 Atomic sync, cursor, missing, run log
- **Bad path -- sync fails mid-run / partial write.** Given a sync has written some batches, when it fails before completion, then facts, cursor, and `missing` stay unchanged; invariant: no partial fact or missing mark is visible. `[TZ.md §3 FR-C-03, FR-C-04; §4 NFR-10]`
- **Bad path -- duplicate key or replay race.** Given the same fact key appears twice or two syncs race on one entity, when commit happens, then exactly one row exists; invariant: cursor and new/changed/missing markers remain deterministic. `[TZ.md §3 FR-C-03; §4 NFR-01, NFR-04]`
- **Bad path -- stale cursor or crash mid-cursor update.** Given a crash occurs before cursor/status commit, when the sync retries, then it starts from the previous cursor and no missing marker is applied from the failed run. `[TZ.md §3 FR-C-03; §4 NFR-10]`
- **Bad path -- unexpected empty snapshot.** Given a snapshot returns zero facts unexpectedly, when validation fails, then the sync reports a typed error; invariant: existing facts are not all marked missing. `[TZ.md §3 FR-C-03; §4 NFR-04, NFR-10]`
- **Happy path -- atomic success.** Given a valid sync, when it succeeds, then facts, `mark_missing`, cursor, and run status commit together and the run log records counts and status. `[TZ.md §3 FR-C-03, FR-C-04, FR-S-02; §4 NFR-04, NFR-10]`

### 03.3 Read/mutate, idempotency, errors, permissions, audit, limits
- **Bad path -- unkeyed mutation or conflicting reuse.** Given a mutation has no idempotency key, when generated/called, then it is rejected; given the same key with different input, then `conflict`; invariant: no new external object and no changed original object. `[TZ.md §3 FR-C-06; §4 NFR-01, NFR-12]`
- **Bad path -- crash after external call before journal.** Given the external object exists but was not recorded, when the mutation retries, then deterministic lookup or reconciliation finds it; invariant: one object and same external ID. `[TZ.md §3 FR-C-07; §4 NFR-01]`
- **Bad path -- permissions, missing target, external timeout.** Given denied permission, missing target, or external error/timeout, when the operation returns, then a typed error carries `retryable` and retry delay; invariant: no mutation and no false audit entry. `[TZ.md §3 FR-C-05, FR-C-08, FR-C-09; §4 NFR-05, NFR-10]`
- **Bad path -- overload/rate limit across runners.** Given multiple runners exceed external limits, when calls arrive, then queue/backoff/priority rules hold; invariant: no external limit breach and no lost mutation. `[TZ.md §3 FR-C-09; §4 NFR-03]`
- **Bad path -- duplicate concurrent mutation key race.** Given two identical keyed mutations run concurrently, when they complete, then one external object exists and both callers get the same ID; invariant: no duplicate audit or object. `[TZ.md §3 FR-C-06; §4 NFR-01]`
- **Happy path -- typed read/mutate and audit/trace.** Given a valid permitted operation, when it succeeds, then it returns the external ID, one audit entry, and a trace span with connector, operation, target, duration, and outcome. `[TZ.md §3 FR-C-05..FR-C-09; §4 NFR-05, NFR-08]`

## Exit gate G3

Every scenario above is covered by the written contract; all TZ connector requirements and P0 connector scenarios are mapped; worked manifests for GitLab and Trivy validate; no P0 design gap remains. Failure blocks task 04.
