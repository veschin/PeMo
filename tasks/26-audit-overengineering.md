---
id: "26"
title: "Audit of implemented P0/P1 for overengineering"
priority: P0
status: pending
depends_on: ["G15"]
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

## Subtasks

### 26.1 Inventory and traceability
- **Bad path -- claimed done without evidence.** A task marked done has a missing, stale, or invented verification record; the audit flags it and reopens the task. Invariant: no unobserved claim is accepted as evidence. `[TZ.md §8; §4 NFR-11]`
- **Bad path -- code without requirement or scenario.** An implemented endpoint, flag, field, generator, helper, or test path cannot be traced to a TZ requirement, scenario, or contract; the audit marks it for removal or explicit disposition. Invariant: no orphan behavior survives. `[TZ.md §3 FR-C-02, FR-R-05; §4 NFR-12]`
- **Bad path -- scenario without bad path or invariant.** A referenced scenario lacks a failure outcome or an invariant; the audit flags the gap and reopens the owning task. Invariant: every referenced failure class is covered. `[TZ.md §8]`
- **Happy path -- complete map.** Every task 01--14 and 21 has a row per requirement/scenario/code/test/evidence element with keep/fix/remove disposition. `[TZ.md §8; §11 FR-RW-06]`

### 26.2 Overengineering and implementation defects
- **Bad path -- per-item network loops.** Trigger, connector, runner, or sync code reads or writes items one by one where Git or a batch operation exists; the audit names the call path and counts requests. Invariant: request count and data flow are recorded before rework. `[TZ.md §11 FR-RW-03, NFR-RW-01]`
- **Bad path -- duplicate snapshot reads.** Trigger and runner fetch the same repository files independently; the audit records both paths and the duplicated cost. Invariant: one task snapshot has one owner. `[TZ.md §11 FR-RW-03, FR-RW-04]`
- **Bad path -- file-content versioning instead of Git identity.** `input_version` is computed by downloading files and hashing contents, or hardcodes a file list; the audit records the false negative for new/deleted/renamed files. Invariant: Git commit/tree identity is the target model. `[TZ.md §11 FR-RW-01, FR-RW-02]`
- **Bad path -- mock shortcut treated as product behavior.** Fixture markers or mock-only payloads hide missing real content flow; the audit flags every such dependency. Invariant: mock responses are distinguishable from real data paths. `[TZ.md §11 FR-RW-04; §4 NFR-10]`
- **Bad path -- dead or speculative abstractions.** Unused flags, fields, test-only helper APIs, compatibility shims, duplicate generators, or tests that pin incidental defaults remain; the audit names deletion targets and affected tests. Invariant: deletion does not weaken P0/P1 invariants. `[TZ.md §11 FR-RW-06, NFR-RW-02]`
- **Bad path -- stand or toolchain coupling.** Tests or scripts assume a fixed host port, a hardcoded container IP, a host path, or a verification toolchain that exceeds the declared sandbox limits; the audit records the failing environment and its limit. Invariant: acceptance runs from environment variables and declared limits. `[TZ.md §4 NFR-11; §5]`
- **Bad path -- SDK shape degrades the contract.** The connector or runner SDK exposes per-item loops, unused helper modules, or a recipe schema with fields that have no runtime effect; the audit flags every such shape. Invariant: SDK surface is reachable from product flows. `[TZ.md §11 NFR-RW-02; §4 NFR-12]`
- **Happy path -- ranked removal list.** Audit produces a ranked overengineering list with file/line references, observed cost, keep/fix/remove decision, and requirement mapping. `[TZ.md §11 FR-RW-06, NFR-RW-02]`

### 26.3 Process failure analysis
- **Bad path -- task never required call/data-flow budgets.** A task cannot state how many external calls it permits or why a batch/Git-native path was rejected; the audit records this as a process defect. Invariant: future tasks carry explicit call and data-flow limits. `[TZ.md §11 NFR-RW-01, NFR-RW-02]`
- **Bad path -- review approved own work.** Evidence, merge, or audit was accepted without an independent review; the audit flags it and requires re-review. Invariant: author never approves the branch. `[TZ.md §8]`
- **Happy path -- final audit report.** The audit report lists findings, decisions, regression boundaries, and task rework scope. `[TZ.md §8; §11 FR-RW-06]`

## Exit gate G26

Every element of tasks 01--14 and 21 is classified; every finding has
reproducible evidence and disposition; no product code changes were made in
this audit task.
