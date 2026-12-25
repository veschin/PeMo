---
id: "12"
title: "Connector SDK P1"
priority: P1
status: pending
depends_on: ["G9"]
gate_out: G12
tz: ["§3 FR-C-01, FR-C-02, FR-C-05, FR-C-06, FR-C-08, FR-C-09", "§4 NFR-01, NFR-03, NFR-04, NFR-08, NFR-09, NFR-10, NFR-11, NFR-12", "§9 P1"]
scenarios: ["scenarios/sdk-core.feature"]
contracts: ["docs/contracts/shared.md", "docs/contracts/connector-sdk.md"]

---

# 12 -- Connector SDK P1

## Outcome

The connector SDK adds runtime pagination and backoff inside sync and read operations, schema-diff and migration guidance, richer telemetry, and performance tuning without weakening atomic sync or idempotency. Pagination, backoff, and key logic is wired into real connector runtime paths, not exposed as a test-only helper API.

## Subtasks

### 12.1 Runtime pagination and backoff
- **Bad path -- page order or cursor lost.** Given a paginated read, when pages are combined by the runtime, then order and cursor differ from the contract; invariant: no missing/duplicate fact and no mutation attempt. `[TZ.md §3 FR-C-02; §4 NFR-03]`
- **Bad path -- retry changes idempotency.** Given a mutation retries through the runtime, when it retries, then idempotency/conflict differs; invariant: one external object and same external ID. `[TZ.md §3 FR-C-06; §4 NFR-01]`
- **Bad path -- retry ignores `retry_after` or caps.** Given a retryable error with delay, when the runtime retries, then it ignores delay or exceeds cap; invariant: no early retry, no infinite loop, no lost job. `[TZ.md §3 FR-C-08, FR-C-09; §4 NFR-03]`
- **Bad path -- concurrent page fetch duplicates facts.** Given two page fetches overlap, when results merge, then duplicate keys appear; invariant: exactly one row per key and deterministic order. `[TZ.md §3 FR-C-02; §4 NFR-01, NFR-04]`
- **Bad path -- invalid page cursor.** Given a malformed or expired cursor, when the runtime requests the next page, then it returns a typed error; invariant: no partial fact and no mutation. `[TZ.md §3 FR-C-02, FR-C-08; §4 NFR-10]`
- **Bad path -- test-only helper API.** Given pagination, backoff, or key logic exists only as a helper module called by tests and not by sync/read/mutation runtime, when reviewed, then the gate fails; invariant: runtime paths use it. `[TZ.md §11 NFR-RW-02]`
- **Happy path -- paginated runtime on mock data.** Given paginated mock data and retryable errors, when sync and read operations run, then page order is preserved, backoff respects limits, and P0 SDK tests stay green. `[TZ.md §3 FR-C-01..FR-C-09; §4 NFR-03]`

### 12.2 Schema diff and migration output
- **Bad path -- incompatible change not detected.** Given a manifest changes an operation or field incompatibly, when schema diff runs, then it passes silently; invariant: incompatible change must be reported and no contract drift accepted. `[TZ.md §3 FR-C-02; §4 NFR-09, NFR-12]`
- **Bad path -- migration non-applicable or drops unrelated schema.** Given generated migration on PostgreSQL, when it fails or alters unrelated objects, then the gate fails; invariant: migration applies cleanly and unrelated schema is untouched. `[TZ.md §4 NFR-09, NFR-12]`
- **Bad path -- nondeterministic artifacts.** Given generated migration/generation runs twice, when outputs differ, then the gate fails; invariant: deterministic byte-identical output. `[TZ.md §4 NFR-12]`
- **Bad path -- partial migration on failure.** Given a migration fails midway, then no partial schema change remains; invariant: previous schema intact. `[TZ.md §4 NFR-09, NFR-10]`
- **Happy path -- detected change and clean migration.** Given a valid incompatible change, when diff and migration run, then the report lists the change, migration applies cleanly, and generated artifacts remain deterministic. `[TZ.md §3 FR-C-02; §4 NFR-09, NFR-12]`

### 12.3 Telemetry and overhead
- **Bad path -- spans missing required attributes.** Given sync and mutation operations, when traces are inspected, then missing connector, operation, target, duration, or outcome fails the gate; invariant: spans complete for all operations. `[TZ.md §3 FR-C-05, FR-C-08; §4 NFR-08]`
- **Bad path -- error path untraced.** Given a typed external error, when trace is inspected, then missing error span fails the gate; invariant: failed operations are traceable and state unchanged. `[TZ.md §3 FR-C-08; §4 NFR-08, NFR-10]`
- **Bad path -- overhead exceeds budget.** Given trace and metrics are enabled, when overhead exceeds TZ §5, then the gate fails; invariant: budget respected. `[TZ.md §4 NFR-11; §5]`
- **Bad path -- telemetry mutates sync/mutation behavior.** Given telemetry on, when P0 sync or mutation results differ, then the gate fails; invariant: P0 behavior unchanged. `[TZ.md §3 FR-C-06; §4 NFR-10, NFR-12]`
- **Happy path -- observable connector.** Given normal traffic, when trace spans are inspected, then each sync and mutation carries required attributes and measured overhead stays within budget. `[TZ.md §3 FR-C-05; §4 NFR-08, NFR-11]`

## Exit gate G12

All scenarios above pass; P0 connector SDK tests are green; trace and overhead measurements are recorded with commands and limits. Failure blocks task 13.
