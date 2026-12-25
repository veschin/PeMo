---
id: "26"
title: "Audit of implemented P0/P1 for overengineering"
priority: P0
status: done
depends_on: []
gate_out: G26
tz: ["§3 FR-C-01..FR-C-09, FR-O-01..FR-O-07, FR-R-01..FR-R-14, FR-S-01..FR-S-05", "§4 NFR-01..NFR-13", "§7 E0..E4", "§8", "§11 FR-RW-01..FR-RW-06, NFR-RW-01..NFR-RW-02"]
scenarios: ["scenarios/e0-mock-suite.feature", "scenarios/sdk-core.feature", "scenarios/uc4-llm-docs.feature", "scenarios/uc5-unit-tests.feature"]
contracts: ["docs/contracts/shared.md", "docs/contracts/mock-wire.md", "docs/contracts/orchestrator-api.md", "docs/contracts/storage.sql", "docs/contracts/connector-sdk.md", "docs/contracts/runner-sdk.md", "docs/contracts/llm-docs.md", "docs/contracts/unit-tests.md"]
---

# 26 -- Audit of implemented P0/P1 for overengineering

## Outcome

An evidence-based audit of every implemented element from tasks 01--14 and
21: requirements, scenarios, contracts, code, tests, deploy manifests, and
recorded evidence. The audit classifies each element as keep, fix, or remove
and produces one actionable overengineering removal list. No product behavior
is changed during the audit.

Owner remarks 1--3 in `docs/remarks.md` are mandatory inputs.

## Subtasks

### 26.1 Inventory and traceability
- **Bad path -- claimed done without evidence.** A task marked done has a missing, stale, or invented verification record; the audit flags it and reopens the task. Invariant: no unobserved claim is accepted as evidence. `[TZ.md §8; §4 NFR-11]`
- **Bad path -- code without requirement or scenario.** An implemented endpoint, flag, field, generator, helper, or test path cannot be traced to a TZ requirement, scenario, or contract; the audit marks it for removal or explicit disposition. Invariant: no orphan behavior survives. `[TZ.md §3 FR-C-02, FR-R-05; §4 NFR-12]`
- **Bad path -- scenario without bad path or invariant.** A referenced scenario lacks a failure outcome or an invariant; the audit flags the gap and reopens the owning task. Invariant: every referenced failure class is covered. `[TZ.md §8]`
- **Happy path -- complete map.** Every task 01--14 and 21 has a row per requirement/scenario/code/test/evidence element with keep/fix/remove disposition. `[TZ.md §8; §11 FR-RW-06]`

### 26.2 Overengineering and process defects
- **Bad path -- per-item network loops.** Trigger, connector, runner, or sync code reads or writes items one by one where Git or a batch operation exists; the audit names the call path and counts requests. Invariant: request count and data flow are recorded before rework. `[TZ.md §11 FR-RW-03, NFR-RW-01]`
- **Bad path -- duplicate snapshot reads.** Trigger and runner fetch the same repository files independently; the audit records both paths and the duplicated cost. Invariant: one task snapshot has one owner. `[TZ.md §11 FR-RW-03, FR-RW-04]`
- **Bad path -- file-content versioning instead of Git identity.** `input_version` is computed by downloading files and hashing contents, or hardcodes a file list; the audit records the false negative for new/deleted/renamed files. Invariant: Git commit/tree identity is the target model. `[TZ.md §11 FR-RW-01, FR-RW-02]`
- **Bad path -- mock shortcut treated as product behavior.** Fixture markers or mock-only payloads hide missing real content flow; the audit flags every such dependency. Invariant: mock responses are distinguishable from real data paths. `[TZ.md §11 FR-RW-04; §4 NFR-10]`
- **Bad path -- dead or speculative abstractions.** Unused flags, fields, helpers, compatibility shims, duplicate generators, or tests that pin incidental defaults remain; the audit names deletion targets and affected tests. Invariant: deletion does not weaken P0/P1 invariants. `[TZ.md §11 FR-RW-06, NFR-RW-02]`
- **Happy path -- ranked removal list.** Audit produces a ranked overengineering list with file/line references, observed cost, keep/fix/remove decision, and owner remark mapping. `[TZ.md §11 FR-RW-06, NFR-RW-02]`

### 26.3 Process failure analysis
- **Bad path -- task never required call/data-flow budgets.** A task cannot state how many external calls it permits or why a batch/Git-native path was rejected; the audit records this as a process defect. Invariant: future tasks carry explicit call and data-flow limits. `[TZ.md §11 NFR-RW-01, NFR-RW-02]`
- **Bad path -- review approved own work.** Evidence, merge, or audit was accepted without an independent review; the audit flags it and requires re-review. Invariant: author never approves the branch. `[TZ.md §8]`
- **Happy path -- final audit report.** Report `docs/rework-audit.md` lists findings, decisions, regression boundaries, and task rework scope. `[TZ.md §8; §11 FR-RW-06]`

## Exit gate G26

Every element of tasks 01--14 and 21 is classified; every finding has
reproducible evidence and disposition; owner remarks 1--4 are mapped; no
product code changes were made in this audit task.

## Verification evidence

| Check | Command / procedure | Observed result | Limits |
|---|---|---|---|
| Task inventory | `for f in tasks/[0-9]*.md; do grep -m1 '^status:' "$f"; done` | tasks 01--25 pending after reopening; 26 active; 27--30 pending | Historical evidence in 01--14 marked reopened |
| Call-path scan | `grep -n 'files: vec\\|fetch_input_version\\|fixture_marker\\|loop_guard\\|materialize_snapshot\\|exec_llm' crates/pemo-trigger/src/main.rs crates/pemo-runner/src/engine.rs crates/pemo-runner/src/recipe.rs` | trigger hardcodes 4 files at `main.rs:26`; per-file `get_file` loop at `main.rs:154-209`; `loop_guard` only parsed at `recipe.rs:102,423-530`; LLM prompt built at `engine.rs:1113-1150`; snapshot materialized only at `engine.rs:800,864` | No product behavior changed by audit |
| Helper usage scan | `grep -rn 'helpers::\\|ActionKey\\|RetryPolicy\\|merge_pages\\|paginate' crates --include='*.rs'` | product crates do not call `pemo_connector_sdk::helpers`; references are in `crates/pemo-connector-example/tests/connector_p1.rs` and helper declarations | Disposition REMOVE or wire in task 29 |
| Audit report | `docs/rework-audit.md` | per-task keep/fix/remove table plus findings F1--F7 | No product code edits during audit |
