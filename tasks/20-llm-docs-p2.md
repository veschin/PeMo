---
id: "20"
title: "llm-docs P2"
priority: P2
status: pending
depends_on: ["G15"]
gate_out: G20
tz: ["§3 FR-C-06, FR-R-03, FR-R-05, FR-R-08, FR-R-09, FR-R-12, FR-R-13, FR-R-14", "§4 NFR-01, NFR-04, NFR-07, NFR-08, NFR-11", "§6 UC-1", "§9 P2"]
scenarios: ["scenarios/uc4-llm-docs.feature"]
contracts: ["docs/contracts/shared.md", "docs/contracts/llm-docs.md", "docs/contracts/runner-sdk.md"]

---

# 20 -- llm-docs P2

## Outcome

Optional llm-docs extensions beyond P0/P1 without weakening docs-only scope, verification gates, auto-merge policy, loop protection, or duplicate prevention.

## Subtasks

### 20.1 Extra documentation features
- **Bad path -- change outside `docs/llm`.** Given a feature proposes a code change, when validation runs, then the job stops; invariant: no commit, branch, or MR. `[TZ.md §3 FR-R-05, FR-R-12; §4 NFR-07]`
- **Bad path -- failed check still merges.** Given the docs MR fails a required check, when merge is attempted, then merge is refused; invariant: MR unmerged and failure recorded. `[TZ.md §3 FR-R-12; §4 NFR-07]`
- **Bad path -- unchanged source creates MR.** Given no source change, when the recipe runs, then no commit, branch, or MR is created; invariant: no-op job. `[TZ.md §3 FR-R-08; §4 NFR-04]`
- **Bad path -- merge triggers another docs run.** Given the automated merge creates a commit, when the trigger fires, then no new job starts; invariant: loop guard holds. `[TZ.md §3 FR-R-09; §4 NFR-07]`
- **Happy path -- new feature covered.** Given a new docs feature, when tested, then it behaves as specified and all P0/P1 llm-docs scenarios remain green. `[TZ.md §3 FR-R-12; §6 UC-1; §9 P2]`

### 20.2 Safety and compatibility of the new feature
- **Bad path -- auto-merge without policy/check.** Given auto-merge is attempted without explicit flag or with a failed check, then merge is refused; invariant: policy and checks stay binding. `[TZ.md §3 FR-R-12, FR-R-13; §4 NFR-07]`
- **Bad path -- crash/resume duplicates an MR.** Given the runner died after creating an MR, when resumed, then the existing MR is reused; invariant: one MR and no duplicate action. `[TZ.md §3 FR-R-03, FR-C-06; §4 NFR-01]`
- **Bad path -- trace or budget regresses.** Given the new feature runs, when trace lacks job/step/mutation/cost or budget exceeds TZ §5, then the gate fails; invariant: traceability and budget unchanged. `[TZ.md §3 FR-R-14; §4 NFR-08, NFR-11]`
- **Bad path -- P0/P1 scenario regression.** Given the new feature is enabled, when P0/P1 llm-docs scenarios run, then any failure fails the gate; invariant: all prior scenarios green. `[TZ.md §3 FR-R-12; §8; §6 UC-1]`
- **Happy path -- safe extension.** Given the new feature, when tested on mocks, then all P0/P1 llm-docs scenarios pass, docs-only scope and loop/merge guards stay intact, and trace/budget remain within limits. `[TZ.md §3 FR-R-12, FR-R-14; §6 UC-1; §9 P2]`

## Exit gate G20

All scenarios above pass; P0/P1 llm-docs scenarios remain green; safety rules and budgets are intact; evidence is recorded. Project remains accepted against TZ.
