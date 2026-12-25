---
id: "28"
title: "Runner batch snapshot and real model input"
priority: P0
status: pending
depends_on: ["G6", "G27"]
gate_out: G28
contracts_out: ["docs/contracts/runner-sdk.md"]
tz: ["§3 FR-L-01..FR-L-04, FR-R-01..FR-R-14", "§4 NFR-05, NFR-06, NFR-08, NFR-10", "§11 FR-RW-03, FR-RW-04, FR-RW-05, NFR-RW-01, NFR-RW-02"]
scenarios: ["scenarios/sdk-core.feature", "scenarios/uc4-llm-docs.feature", "scenarios/uc5-unit-tests.feature"]
contracts: ["docs/contracts/runner-sdk.md", "docs/contracts/connector-sdk.md", "docs/contracts/llm-docs.md", "docs/contracts/unit-tests.md", "docs/contracts/storage.sql"]
---

# 28 -- Runner batch snapshot and real model input

## Outcome

The runner reads changed source through one batch connector delta/snapshot,
materializes it once, passes actual file contents to the model or Pi, verifies
locally, and publishes batch `actions[]` through one commit, one MR, and one
merge request. Production recipes carry no fixture markers; the recipe schema
has no dead flags such as `loop_guard`, and no test-only helper APIs.

## Design (mandatory before implementation)

Data flow: runner calls `get_delta` (or `get_snapshot` when full content is
needed) once; materializes files in `/workspace`; builds the LLM prompt from
actual files (or lets Pi read the same workspace); verifies locally; sends one
`create_commit(actions[])`, one `create_merge_request`, one
`merge_merge_request`.

Request budget per job: 1 delta/snapshot, 1 LLM request (plus bounded
retries), 0 per-file reads, 0 per-file mutations. Keep/fix/remove: keep step
journal, gates, idempotency, budgets, artifacts, stale checks, and Pi
containment; loop protection is structural via `output_paths` exclusion and
job dedupe (no `loop_guard` recipe flag); fixtures live only in mocks and
tests, never as production markers or test-only helper APIs. No implementation
starts before the contract extension and task 27 are accepted.

## Subtasks

### 28.1 Snapshot, workspace and generation
- **Bad path -- duplicated file reads.** Runner calls `get_file` per path or re-fetches the snapshot after trigger; call-budget test fails. Invariant: one snapshot read per job. `[TZ.md §11 FR-RW-03, NFR-RW-01]`
- **Bad path -- model lacks source content.** Generated prompt omits snapshot files (only marker/version) and must fail the real-content test. Invariant: source content is part of model input or Pi workspace. `[TZ.md §11 FR-RW-04; §3 FR-L-04]`
- **Bad path -- malformed model output or refusal.** Invalid schema/refusal stops typed retryable/non-retryable; no files, commit, MR, or budget overrun. Invariant: workspace and GitLab unchanged. `[TZ.md §3 FR-L-04, FR-R-06; §4 NFR-06, NFR-10]`
- **Bad path -- path escape or production edit.** Candidate path outside `output_paths` or containing traversal is rejected before write. Invariant: production files and workspace untouched. `[TZ.md §3 FR-R-05, FR-R-12; §4 NFR-07]`
- **Happy path -- one snapshot to verified candidate.** Analyze saves snapshot once; generate receives real files; verify runs and saves typed result/artifact. `[TZ.md §11 FR-RW-04; §3 FR-R-01..FR-R-05]`

### 28.2 Persistence, publish and overengineering removal
- **Bad path -- crash after commit or MR.** Resume replays saved steps and reuses actions/keys; no duplicate commit or MR. Invariant: one MR per input version. `[TZ.md §3 FR-R-03, FR-C-06; §4 NFR-01]`
- **Bad path -- stale base or failed merge check.** Base moved or recheck fails; merge blocked, MR remains open if already created. Invariant: no merge of stale/failed change. `[TZ.md §3 FR-R-05, FR-R-12]`
- **Bad path -- per-item mutation requests.** Commit/MR/merge must stay one batch request each; per-file commit calls fail the call budget. Invariant: `actions[]` in one commit. `[TZ.md §11 FR-RW-05, NFR-RW-01]`
- **Bad path -- speculative or dead abstraction exists.** Unused flags, fields, helper modules used only by tests, duplicate generators, fixture markers in production recipes, or loop-suppression flags without runtime effect exist or change behavior. Invariant: every SDK feature is reachable from product paths. `[TZ.md §11 FR-RW-06, NFR-RW-02]`
- **Happy path -- end-to-end batch flow.** Trigger -> one job -> one batch snapshot -> model with content -> verify -> one commit/MR/merge; requests and budget measured; trace and PostgreSQL evidence recorded. `[TZ.md §11 FR-RW-04, FR-RW-05]`

## Exit gate G28

Single delta/snapshot and real content flow pass bad paths and happy paths on
mocks; batch publish stays one commit/MR/merge; call counts and budgets
measured; no dead flags, fields, or test-only helpers; P0/P1 core tests stay
green.
