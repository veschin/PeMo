---
id: "30"
title: "Process and evidence audit"
priority: P0
status: pending
depends_on: ["G29"]
gate_out: G30
tz: ["§4 NFR-11, NFR-12", "§8", "§11 FR-RW-06, NFR-RW-01, NFR-RW-02"]
scenarios: ["scenarios/sdk-core.feature"]
contracts: ["docs/contracts/shared.md", "docs/contracts/orchestrator-api.md", "docs/contracts/connector-sdk.md", "docs/contracts/runner-sdk.md"]
---

# 30 -- Process and evidence audit

## Outcome

The repository rules, task files, and review records prevent the known
failure mode: implementing from a checklist without a design card, data-flow
and call-budget design, bad-path tests first, overengineering audit,
independent review, and observed evidence.

## Subtasks

### 30.1 Mandatory gates before code
- **Bad path -- implementation starts without card/design.** A task branch has
  code edits without a result card or design section naming data flow, request
  counts, ownership, and failure states; review rejects. Invariant: no code
  before the design gate. `[TZ.md §8; §11 NFR-RW-01]`
- **Bad path -- weak contract followed literally.** A task or contract encodes
  an inefficient design (content hashing, per-item reads, mock marker as
  product behavior) and the implementer does not raise a blocker; review
  rejects. Invariant: blockers are recorded before implementation continues.
  `[TZ.md §11 FR-RW-06]`
- **Bad path -- bad-path test written after implementation.** The test passes
  before the fix or pins the current bug; the gate rejects. Invariant: bad path
  fails against a wrong implementation first. `[TZ.md §8]`
- **Bad path -- test-green claimed as done.** No independent review, no
  overengineering audit, no call-count measurement, no observed evidence; gate
  rejects. Invariant: done requires all gates. `[TZ.md §8; §11 NFR-RW-02]`
- **Happy path -- gate enforced in task files and review.** Task template,
  AGENTS rules, and review checklist require data-flow and call budget,
  bad-path-first tests, keep/fix/remove audit, independent review, and
  evidence. `[TZ.md §8; §11 FR-RW-06]`

### 30.2 Review remarks and task ledger
- **Bad path -- review remark lost.** A review finding is not recorded in the
  task file with status and fix; the audit fails. Invariant: every remark has
  a tracked disposition. `[TZ.md §8]`
- **Bad path -- rejected task stays marked done.** A task with an open review
  finding or failed gate remains checked in TODO; the audit fails. Invariant:
  a failed review reopens the task. `[TZ.md §8]`
- **Happy path -- process evidence.** Audit records the rules, review records,
  and one example task rejected by the gate before passing. `[TZ.md §11 FR-RW-06]`

## Exit gate G30

Process rules and review checklist enforce all gates above; completed task
files follow the template; no task is marked done with an open finding; an
example bad task is rejected by the gate and the corrected version passes.
