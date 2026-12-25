---
id: "18"
title: "Connector SDK P2"
priority: P2
status: pending
depends_on: ["G15"]
gate_out: G18
tz: ["§3 FR-C-02, FR-C-03, FR-C-05, FR-C-06, FR-S-02", "§4 NFR-01, NFR-08, NFR-10, NFR-12", "§9 P2"]
scenarios: ["scenarios/sdk-core.feature"]
contracts: ["docs/contracts/shared.md", "docs/contracts/connector-sdk.md"]

---

# 18 -- Connector SDK P2

## Outcome

Optional connector SDK ergonomics: DSL helpers and additional generators while keeping generated contracts deterministic and compatible with P0/P1 behavior.

## Subtasks

### 18.1 DSL helpers
- **Bad path -- helper generates unkeyed mutation.** Given a DSL helper declares a mutation without an idempotency key, when validated, then it fails; invariant: no unkeyed mutation can be generated or called. `[TZ.md §3 FR-C-06; §4 NFR-12]`
- **Bad path -- helper bypasses atomic sync/idempotency.** Given a helper writes facts, when a simulated failure occurs, then partial facts become visible or replay duplicates; invariant: atomic sync and idempotency unchanged. `[TZ.md §3 FR-C-03, FR-C-06; §4 NFR-10]`
- **Bad path -- malformed DSL input.** Given unknown fields or malformed expressions, when parsed, then a typed validation error returns; invariant: no output written and no previous artifact changed. `[TZ.md §3 FR-C-02; §4 NFR-12]`
- **Bad path -- P0/P1 contract regression.** Given helpers are used, when existing connector tests run, then any failure fails the gate; invariant: old manifest/API compatibility. `[TZ.md §3 FR-C-05; §4 NFR-12]`
- **Happy path -- helpers tested.** Given valid helpers, when used, then they produce deterministic output, preserve P0/P1 behavior, and existing tests stay green. `[TZ.md §3 FR-C-02; §4 NFR-12]`

### 18.2 Additional generators
- **Bad path -- nondeterministic output.** Given a generator runs twice, when outputs differ, then the gate fails; invariant: byte-identical deterministic generation. `[TZ.md §4 NFR-12]`
- **Bad path -- incompatible generated contract/DDL.** Given a generated contract or DDL changes incompatibly or does not apply, then the gate fails; invariant: migration applies cleanly and views stay compatible. `[TZ.md §3 FR-C-02, FR-S-02; §4 NFR-12]`
- **Bad path -- partial output on failure.** Given a generator fails mid-run, when output directory is inspected, then no partial artifact remains; invariant: previous artifacts intact. `[TZ.md §4 NFR-12, NFR-10]`
- **Bad path -- missing documented field or type.** Given a manifest field is omitted from generated output, when contract check runs, then it fails; invariant: no silent drift between manifest and artifacts. `[TZ.md §3 FR-S-02; §4 NFR-12]`
- **Happy path -- extra generator.** Given a valid manifest, when the additional generator runs, then output is deterministic, complete, compatible, and P0/P1 tests remain green. `[TZ.md §3 FR-C-02; §4 NFR-12]`

## Exit gate G18

All scenarios above pass; generation is deterministic and compatible; P0/P1 tests remain green; evidence recorded. Failure blocks task 19.
