---
id: "30"
title: "Process rework against bypassed design gates"
priority: P0
status: done
depends_on: ["G26"]
gate_out: G30
tz: ["§4 NFR-11, NFR-12", "§8", "§11 FR-RW-06, NFR-RW-01, NFR-RW-02"]
scenarios: ["scenarios/sdk-core.feature"]
contracts: ["docs/contracts/shared.md", "docs/contracts/orchestrator-api.md", "docs/contracts/connector-sdk.md", "docs/contracts/runner-sdk.md"]
---

# 30 -- Process rework against bypassed design gates

## Outcome

Task templates, review gates and repository rules prevent the observed
failure mode: implementing from a checklist without RDD/MA card, data-flow and
call-budget design, bad-path tests first, overengineering audit, independent
review, and owner-visible evidence.

## Subtasks

### 30.1 Mandatory gates before code
- **Bad path -- implementation starts without card/design.** A task branch has
  code edits without a result card, MA record or design section naming data
  flow, request counts, ownership and failure states; review rejects.
  Invariant: no code before design gate. `[TZ.md §8; §11 NFR-RW-01]`
- **Bad path -- weak contract followed literally.** Existing task/contract
  encodes inefficient design (content hashing, per-item reads, mock marker as
  product behavior) and agent implements without raising blocker; review
  rejects. Invariant: blockers recorded and owner decides. `[TZ.md §11 FR-RW-06]`
- **Bad path -- bad-path test written after implementation.** Test passes
  before fix or pins current bug; gate rejects. Invariant: bad path fails
  against wrong implementation first. `[TZ.md §8]`
- **Bad path -- test-green claimed as done.** No independent review, no
  overengineering audit, no call-count measurement, no owner-visible evidence;
  gate rejects. Invariant: done requires all gates. `[TZ.md §8; §11 NFR-RW-02]`
- **Happy path -- gate enforced in task files and review.** Task template,
  AGENTS rules and review checklist require RDD/MA, data-flow/call budget,
  bad-path-first test, keep/fix/remove audit, independent review and evidence.
  `[TZ.md §8; §11 FR-RW-06]`

### 30.2 Owner remarks and rework ledger
- **Bad path -- owner remark lost in chat.** Remark not written to
  `docs/remarks.md` with status/fix; fails gate. Invariant: every remark has a
  tracked disposition. `[TZ.md §8]`
- **Bad path -- reopened task stays marked done.** Rejected task not reopened
  or its gate not blocked; fails gate. Invariant: failed review reopens task.
  `[TZ.md §8]`
- **Happy path -- process evidence.** Show updated template, rules, review
  record and a test task rejected by the new gate before passing. `[TZ.md §11 FR-RW-06]`

## Exit gate G30

Process rules and review checklist enforce all gates above; task files 26--29
conform; owner remarks file is active; an example bad task is rejected by the
gate and corrected version passes.

## Verification evidence

| Check | Command / procedure | Observed result | Limits |
|---|---|---|---|
| Rules and checklist | `AGENTS.md` sections `Mandatory gates after owner review` and `Review checklist` | MA/RDD, data-flow, request budget, bad-path-first, keep/fix/remove, independent review and evidence are mandatory; review checklist present | Applies to every future task |
| Owner remarks ledger | `docs/remarks.md`; `00_index.md` | remarks 1--4 with status/fix; file indexed in entry point | Open remarks block task closure |
| Bad example rejected | `docs/rework-audit.md`; `tasks/01..14`, `21` | old tasks 01--14/21 reopened; findings F1--F7 recorded (content hashing, per-item reads, duplicate snapshot, missing LLM content, dead `loop_guard`, test-only helpers, bypassed process) | No product code changed during process rework |
| Corrected task shape | `tasks/27-git-native-snapshot.md`, `tasks/28-runner-batch-content.md` | both contain mandatory design sections with data-flow and request budget plus keep/fix/remove disposition; depend on G30 before implementation | Tasks 27--29 remain pending |
