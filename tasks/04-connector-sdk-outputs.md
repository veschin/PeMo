---
id: "04"
title: "Connector SDK: output artifacts"
priority: P0
status: pending
depends_on: ["G3"]
gate_out: G4
tz: ["§2 Connector", "§3 FR-C-02, FR-C-06, FR-S-02", "§4 NFR-12", "§5", "§8", "§9 G4"]
scenarios: ["scenarios/sdk-core.feature"]
contracts: ["docs/contracts/shared.md", "docs/contracts/connector-sdk.md"]

---

# 04 -- Connector SDK: output artifacts

## Outcome

A deterministic generator turns a connector manifest into compiling Rust types, key newtypes, JSON Schema, a typed runner client where mutation requires an idempotency key, SQL tables/views/DDL, fixtures, and contract tests. A worked manifest compiles and its DDL applies.

## Subtasks

### 04.1 Generator contract, invalid input, and keyed mutations
- **Bad path -- invalid manifest.** Given a manifest has an unknown field, missing entity, invalid operation schema, or unsupported version, when generation runs, then a typed validation error is returned; invariant: no partial artifact is written. `[TZ.md §3 FR-C-02; §4 NFR-12]`
- **Bad path -- unkeyed mutation generated.** Given an operation is a mutation, when the generator would emit a client method without an idempotency key, then generation fails; invariant: no unkeyed mutation can compile. `[TZ.md §3 FR-C-06; §4 NFR-12]`
- **Bad path -- manifest/view drift.** Given the manifest changes without regeneration, when the contract check runs, then it fails; invariant: no stale generated view or client is accepted. `[TZ.md §3 FR-C-02, FR-S-02; §4 NFR-12]`
- **Bad path -- missing field type or unexpected operation collision.** Given an operation name or entity key collides or a field type is unknown, when generation runs, then a typed error is returned; invariant: no ambiguous generated symbol. `[TZ.md §3 FR-C-02; §4 NFR-12]`
- **Happy path -- full artifact set.** Given a valid manifest, when generation runs, then typed entities/keys, JSON Schema, typed read/mutate client, SQL views/DDL, fixtures, and contract tests are emitted. `[TZ.md §3 FR-C-02, FR-C-05, FR-S-02; §4 NFR-12]`

### 04.2 Determinism, compilation, DDL application, missing resources
- **Bad path -- nondeterministic output.** Given two generations of the same manifest, when output order, timestamps, or paths differ, then the determinism test fails; invariant: byte-identical deterministic output required. `[TZ.md §4 NFR-12]`
- **Bad path -- generated client fails to compile.** Given generated Rust, when compilation fails, then the gate fails; invariant: no partial generated example is accepted. `[TZ.md §4 NFR-12; §5]`
- **Bad path -- DDL fails to apply.** Given generated DDL on a clean PostgreSQL database, when it fails or drops an unexpected object, then the gate fails; invariant: existing unrelated schema is untouched. `[TZ.md §4 NFR-12; §5]`
- **Bad path -- generated view exposes missing or wrong fields.** Given the manifest field set, when the generated view is inspected, then missing/extra fields or missing `missing_since`/version columns fail the gate; invariant: contract view matches the design. `[TZ.md §3 FR-S-02; §4 NFR-12]`
- **Happy path -- worked manifest.** Given the worked GitLab manifest, when generation and compile run, then the client compiles, DDL applies cleanly, and the contract view exposes documented fields, version/change columns, and `missing_since`. `[TZ.md §3 FR-C-02, FR-S-02; §4 NFR-12]`

## Exit gate G4

Every scenario above passes; generated output is deterministic; the worked example compiles and applies; commands, results, and limits are recorded. Failure blocks task 05.

## Verification evidence

> Reopened 2026-12-24 by owner review. Previous evidence is historical only.

Worked manifest: `crates/pemo-connector-build/manifests/gitlab.yaml` (5 entities, 9 operations).
Generated artifacts: `generated/gitlab/{manifest.json,types.rs,client.rs,schema.json,ddl.sql,fixtures.json,contract_tests.rs}`.
Example crate: `crates/pemo-connector-example`.

| Check | Command / procedure | Observed result | Limits / notes |
|---|---|---|---|
| Generator validation + artifact tests | `cargo test -p pemo-connector-build -- --test-threads=1` | 11 passed, 0 failed; repeated cleanly | Unknown field, unsupported version, missing entity, invalid output, unkeyed mutation, unknown type, duplicate/symbol collision (incl. enum variants), unknown permission, stable-key duplicates/non-scalar, strict sync/list/LLM/reconcile/limits/record_version types, bad sync inputs (JSON/array overrides), read external_id rejection (including non-string/null), array<T> schema, query helper omission, enum stable keys and envelope_field covered; generated contract tests run in a temp crate for non-snake enum values (`inProgress` -> explicit `serde(rename)`); invalid cases write no artifacts |
| Generated client compilation/tests | `cargo test -p pemo-connector-example` | 3 passed, 0 failed; repeated cleanly | Generated types/keys/enum/client compile with strict clippy `-D warnings` and no crate-level allow attributes; fixtures deserialize; `IdempotencyKey` validation; every mutation signature requires `IdempotencyKey`, reads do not |
| Determinism and drift | `generate_all` byte comparison; `pemo-connector-build check`; drift tests | Two generations and two output dirs are byte-identical; changed manifest or tampered artifact returns `artifact_drift` | Generator orders maps/entities deterministically, no timestamps; Rust outputs are rustfmt-ed with local `rustfmt --edition 2021` |
| DDL apply on PostgreSQL 16.16 | `PEMO_TEST_DATABASE_URL=... python3 tests/e2e/connector_build_e2e.py` | `connector builder e2e ok` | DDL applied twice cleanly; all 5 view column sets equal manifest fields + `entity_key,target_key,record_version,content_hash,first_seen_at,last_seen_at,changed_at,missing_since,is_missing,change_kind`; view returns `new`, `changed`, `missing`; unrelated `public` table untouched |
| Lint / guard | `cargo clippy --workspace --all-targets -- -D warnings`; `guard.py --deep` | both clean (exit 0) | Covers generator, tests and generated Rust |

Environment limit: `pemo-connector-build` formats generated Rust through the local `rustfmt` binary (edition 2021) so checked-in artifacts are rustfmt-clean and deterministic on this toolchain.
