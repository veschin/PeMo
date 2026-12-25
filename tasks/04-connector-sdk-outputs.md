---
id: "04"
title: "Connector SDK: output artifacts"
priority: P0
status: pending
depends_on: ["G27"]
gate_out: G4
tz: ["§2 Connector", "§3 FR-C-02, FR-C-06, FR-S-02", "§4 NFR-12", "§5", "§8", "§9 G4"]
scenarios: ["scenarios/sdk-core.feature"]
contracts: ["docs/contracts/shared.md", "docs/contracts/connector-sdk.md"]

---

# 04 -- Connector SDK: output artifacts

## Outcome

A deterministic generator turns a connector manifest into compiling Rust types, key newtypes, JSON Schema, a typed runner client where mutation requires an idempotency key, SQL tables/views/DDL, fixtures, and contract tests. A worked manifest compiles and its DDL applies. Batch operations from the manifest (source version, snapshot, delta, batched commit `actions[]`) generate typed clients with no per-item wrapper loops.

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
- **Happy path -- worked manifest.** Given the worked GitLab manifest with source version, snapshot, delta, and batched mutation operations, when generation and compile run, then the client compiles, DDL applies cleanly, and the contract view exposes documented fields, version/change columns, and `missing_since`. `[TZ.md §3 FR-C-02, FR-S-02; §4 NFR-12]`

## Exit gate G4

Every scenario above passes; generated output is deterministic; the worked example compiles and applies; commands, results, and limits are recorded. Failure blocks task 05.
