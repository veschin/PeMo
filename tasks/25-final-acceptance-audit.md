---
id: "25"
title: "Final TZ acceptance audit"
priority: P2
status: pending
depends_on: ["G16", "G17", "G18", "G19", "G20", "G23", "G24", "G29", "G30", "G32", "G33", "G34", "G35", "G36"]
gate_out: G25
tz: ["§6 UC-1..UC-5", "§7", "§8 Acceptance", "§9", "§10"]
scenarios: ["scenarios/e0-mock-suite.feature", "scenarios/sdk-core.feature", "scenarios/uc1-vulnerability-fixes.feature", "scenarios/uc2-confluence-rag.feature", "scenarios/uc3-jira-backlog.feature", "scenarios/uc4-llm-docs.feature", "scenarios/uc5-unit-tests.feature"]
contracts: ["docs/contracts/shared.md", "docs/contracts/mock-wire.md", "docs/contracts/llm-docs.md", "docs/contracts/unit-tests.md", "docs/contracts/orchestrator-api.md", "docs/contracts/connector-sdk.md", "docs/contracts/runner-sdk.md", "docs/contracts/storage.sql"]
---

# 25 -- Final TZ acceptance audit

## Outcome

The complete repository is audited against `TZ.md`: every task 01--36 is done with observed evidence, every gate is proven, every scenario file passes, contracts match the code, budgets are recorded, and `main` is clean and merged.

## Subtasks

### 25.1 Tasks, gates, contracts, and evidence
- **Bad path -- an unfinished task or open gate.** Given any task 01--36 is not checked done or any gate G1--G36 lacks evidence, then the audit fails; invariant: no final acceptance is claimed while any required task or gate is open. `[TZ.md §3 FR-R-13; §4 NFR-10; §8; §9]`
- **Bad path -- missing or invented evidence.** Given any task has no command/procedure, observed result, and limits, then the audit fails; invariant: every completed task has real evidence from a clean state. `[TZ.md §4 NFR-11; §8]`
- **Bad path -- contract drift.** Given code or tests differ from `docs/contracts/*` or a frozen value is changed without contract update, then the audit fails; invariant: all frozen contracts match the implementation. `[TZ.md §4 NFR-12; §10]`
- **Bad path -- dirty or unmerged repository.** Given `main` is missing any accepted task commit, the working tree is dirty with uncommitted required changes, or a task branch was never merged, then the audit fails; invariant: only merged reviewed work exists on `main`. `[TZ.md §9; §4 NFR-10]`
- **Happy path -- complete task ledger.** Given all tasks 01--36 done, every gate proven, evidence present, contracts consistent, and `main` clean, then the task ledger is accepted. `[TZ.md §4 NFR-11; §8; §9; §10]`

### 25.2 Product, scenarios, budgets, and safety
- **Bad path -- a use case or scenario fails.** Given any P0/P1/P2 scenario from `scenarios/*.feature` fails or a TZ use case has no passing acceptance run, then the audit fails; invariant: all use cases and scenarios pass on the accepted revision. `[TZ.md §3 FR-R-05; §4 NFR-07; §6 UC-1..UC-5; §8]`
- **Bad path -- missing measurement or budget breach.** Given a required performance/retention/resource measurement is missing or exceeds `TZ.md` §5 or `docs/contracts/shared.md`, then the audit fails; invariant: all budgets are measured and met. `[TZ.md §4 NFR-11; §5]`
- **Bad path -- secret, external dependency, or isolation violation.** Given the repository contains a real secret, tests require a real external system, or a task container violates isolation/secret rules, then the audit fails; invariant: fixture-only external access, no secrets, isolated task containers. `[TZ.md §4 NFR-05; §5]`
- **Bad path -- open question or blocker remains.** Given a task is marked blocked or an open decision contradicts TZ, then the audit fails; invariant: no undisclosed blocker remains in a completed product. `[TZ.md §8; §3 FR-R-05]`
- **Happy path -- accepted product.** Given all checks above pass, when the audit report is written with commands, results, limits, and the merged revision, then G25 and the TZ acceptance are recorded. `[TZ.md §6 UC-1..UC-5; §4 NFR-01, NFR-11; §8]`

## Exit gate G25

Every scenario above passes; the audit report names the merged revision, commands, observed results, limits, and any accepted constraint. No downstream task remains.
