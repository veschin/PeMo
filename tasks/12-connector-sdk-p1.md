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

The connector SDK adds safe pagination and backoff helpers, schema-diff and migration guidance, richer telemetry, and performance tuning without weakening atomic sync or idempotency.

## Subtasks

### 12.1 Pagination and backoff helpers
- **Bad path -- page order or cursor lost.** Given a paginated read, when pages are combined, then order and cursor differ from the contract; invariant: no missing/duplicate fact and no mutation attempt. `[TZ.md §3 FR-C-02; §4 NFR-03]`
- **Bad path -- helper changes idempotency.** Given a mutation uses a helper, when it retries, then idempotency/conflict differs; invariant: one external object and same external ID. `[TZ.md §3 FR-C-06; §4 NFR-01]`
- **Bad path -- retry ignores `retry_after` or caps.** Given a retryable error with delay, when the helper retries, then it ignores delay or exceeds cap; invariant: no early retry, no infinite loop, no lost job. `[TZ.md §3 FR-C-08, FR-C-09; §4 NFR-03]`
- **Bad path -- concurrent page fetch duplicates facts.** Given two page fetches overlap, when results merge, then duplicate keys appear; invariant: exactly one row per key and deterministic order. `[TZ.md §3 FR-C-02; §4 NFR-01, NFR-04]`
- **Bad path -- invalid page cursor.** Given a malformed or expired cursor, when the helper requests the next page, then it returns a typed error; invariant: no partial fact and no mutation. `[TZ.md §3 FR-C-02, FR-C-08; §4 NFR-10]`
- **Happy path -- helpers on mock data.** Given paginated mock data and retryable errors, when helpers are used, then page order is preserved, backoff respects limits, and P0 SDK tests stay green. `[TZ.md §3 FR-C-01..FR-C-09; §4 NFR-03]`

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

## Verification evidence

> Reopened 2026-12-24 by owner review. Previous evidence is historical only.

Implementation: `crates/pemo-connector-sdk/src/helpers.rs` (validated page cursors, ordered page iteration/merge dedupe, bounded exponential backoff honoring `retry_after_ms` and cap, action-key/request-hash helpers); `crates/pemo-connector-sdk/src/{telemetry,server,ops,journal}.rs` (error spans incl. validation paths, external span error attributes, telemetry disable switch, bounded 1000-span retention); `crates/pemo-connector-build/src/{diff.rs,ddl.rs,main.rs,lib.rs}` (`diff`/`migrate` CLI, deterministic migration with major-bump gate); `crates/pemo-connector-build/tests/migration.rs`, `crates/pemo-connector-example/tests/connector_p1.rs` and telemetry test in `connector_sdk.rs`.

| Check | Command / procedure | Observed result | Limits / notes |
|---|---|---|---|
| Connector build tests | `PEMO_TEST_DATABASE_URL=postgres://pemo:pemo@127.0.0.1:55432/pemo_test cargo test -p pemo-connector-build -- --test-threads=1` | 11 generator + 3 migration tests passed | Generated `gitlab`/`llm` artifacts drift-free after DDL helper refactor (`pemo-connector-build check ...` -> `drift:false`) |
| Connector SDK/example P1 + P0 tests | `cargo test -p pemo-connector-example -- --test-threads=1` | 3 lib + 3 helper + 15 connector SDK = 21 passed | P0 sync/idempotency/reconcile/crash tests green |
| LLM connector tests | `cargo test -p pemo-connectors -- --test-threads=1` | 4 passed | Shared SDK behavior preserved |
| Pagination bad paths | `cargo test -p pemo-connector-example --test connector_p1 pagination_helpers_preserve_order_validate_cursors_and_dedupe_with_mock_data` | passed | Mock projects `101,102` page order preserved; invalid initial cursor rejected `cursor_invalid` with 0 fetches; malformed next cursor rejected without partial output; non-advancing cursor rejected; page limit 3 stops with `sync_failed`; overlapping identical duplicates dedupe to one row in deterministic order; conflicting duplicate returns `duplicate_key_conflict`; concurrent page fetches assembled in page order |
| Backoff / retry bad paths | `cargo test -p pemo-connector-example --test connector_p1 retry_backoff_respects_limits_retry_after_and_mock_failures` | passed | Default 250 ms exponential, cap 30 s; sequence 1,2,4,8,10,10,10,10; max_attempts=3 bounds retryable loop; non-retryable stops after 1; `retry_after_ms=5000` capped to 10 ms with elapsed >=8 ms and <500 ms; injected mock 503 x2 then success on attempt 3; 5 failures return `upstream_unavailable` after 3 attempts |
| Helper idempotency stability | `cargo test -p pemo-connector-example --test connector_p1 action_key_and_request_hash_helpers_are_stable_across_retries` | passed | Key `llm-docs:repository:101:sha256:abc:mr` identical across 3 attempts; canonical request hash equal for reordered JSON input, differs across operations; invalid keys rejected |
| Schema diff gate | `cargo test -p pemo-connector-build --test migration diff_detects_compatible_and_incompatible_manifest_changes`; CLI `diff` | passed | Compatible additions (optional field, enum value, operation, entity) reported compatible; breaking changes reported: `field_type_changed`, required field without default, `enum_values_removed`, `stable_key_changed`, `operation_path_changed`, `operation_idempotency_changed`, `operation_output_changed`, `operation_removed`, `entity_removed`; CLI exits 1 when incompatible without major bump; 2.0.0 major bump allows breaking changes with `major_version_bump` |
| Migration PostgreSQL apply + rollback | `cargo test -p pemo-connector-build --test migration migration_applies_cleanly_preserves_unrelated_schema_and_rolls_back_partial` | passed on PostgreSQL 16.16 | Old DDL applied; compatible field addition migration drops/recreates view and adds nullable `stars` (NULL on existing row); reapply idempotent; breaking change without major refuses `incompatible_change_requires_major_bump`; 2.0.0 creates `_v2` view over same single base table/row (`id` v1 `bigint`, v2 `text` = `101`), keeps `_v1` and removed entity historical view; `public.pemo_unrelated_keep` row 42 untouched; migration with two new entities fails at blocker after creating `aaa`, transaction rollback removes `facts.gitlab_aaa` table and view, previous project view row intact, unrelated row intact |
| Deterministic/partial output | `cargo test -p pemo-connector-build --test migration cli_diff_gate_and_migration_output_are_deterministic_and_never_partial` | passed | Two CLI `migrate` runs byte-identical; stdout mode matches file bytes; failed migrate writes no file and leaves existing file content unchanged |
| Telemetry error spans + on/off equivalence + overhead | `cargo test -p pemo-connector-example --test connector_sdk telemetry_error_spans_and_disabled_equivalence_and_overhead -- --nocapture --test-threads=1` | passed; `telemetry_overhead enabled_avg_ms=10.064 disabled_avg_ms=10.059 overhead_pct=0.0` | Sync error span carries connector/operation/kind/target/run/outcome/error code+retryable+duration; read 503 error span + external span (`upstream.status 503`, outcome error); mutation 503 error span + journal mutation span required attrs; 0 succeeded actions on failed mutation; validation error span `invalid_input`; telemetry disabled emits empty spans/metrics while sync runs/hashes/counts and mutation data/replay/mock MR counts/actions are identical to enabled; 30 reads avg 10.06 ms vs 10.06 ms (0.0% overhead) with span retention bounded to 1000 |
| Lint / guard | `cargo clippy --workspace --all-targets -- -D warnings`; `guard.py --deep` | clean | All crates and test targets compile warning-free |

Overhead limits: read-operation latency measured 10.06 ms average with telemetry enabled vs 10.06 ms disabled (0.0% overhead); connector resources remain within TZ §5 connector allocation (500m CPU / 256 MiB; P0 measured connector RSS 4.3 MiB, Compose stack 8.3--8.7% of 0.5 vCPU). Pagination/backoff/telemetry behavior aligns with `docs/contracts/connector-sdk.md` §8--§10 defaults (250 ms base, 30 s cap); additive helper/module changes preserve frozen P0 protocol shapes and generated artifacts.
