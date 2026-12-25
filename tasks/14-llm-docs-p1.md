---
id: "14"
title: "llm-docs P1"
priority: P1
status: pending
depends_on: ["G9"]
gate_out: G14
tz: ["§3 FR-C-06, FR-L-04, FR-O-07, FR-R-03, FR-R-06, FR-R-12, FR-R-14", "§4 NFR-01, NFR-06, NFR-07, NFR-08", "§6 UC-1", "§9 P1"]
scenarios: ["scenarios/uc4-llm-docs.feature"]
contracts: ["docs/contracts/shared.md", "docs/contracts/llm-docs.md", "docs/contracts/runner-sdk.md"]

---

# 14 -- llm-docs P1

## Outcome

llm-docs adds operator dashboards, fail-safe provider fault injection, and stale-commit handling: a docs change based on an outdated target commit is never auto-merged.

## Subtasks

### 14.1 Dashboards and provider fault injection
- **Bad path -- provider outage causes mutation or overspend.** Given the LLM connector fails during a run, when the step ends, then no branch or MR is created, the job is retryable with a typed error, and budget is not overspent. `[TZ.md §3 FR-R-06, FR-L-04; §4 NFR-06, NFR-07]`
- **Bad path -- dashboard missing job identity.** Given a completed or failed job, when traces/dashboards lack job, mutation, check, or cost identity, then the gate fails; invariant: every job traceable. `[TZ.md §3 FR-R-14; §4 NFR-08]`
- **Bad path -- trace chain broken across components.** Given a job spans orchestrator, connectors, and runner, when trace context is missing (`Every job exposes a trace of steps, mutations and model cost`), then the gate fails; invariant: one continuous trace. `[TZ.md §3 FR-O-07, FR-R-14; §4 NFR-08]`
- **Bad path -- fault injection active by default or mutates state.** Given default configuration, when the P0 suite runs, then no injected failure occurs; invariant: default state and P0 behavior unchanged. `[TZ.md §4 NFR-07, NFR-10; §9 P1]`
- **Happy path -- visible safe run.** Given a provider failure and a successful run, when dashboards and traces are read, then both are visible with job/MR/cost identity; the successful run passes all P0 llm-docs scenarios. `[TZ.md §3 FR-R-14, FR-L-04; §4 NFR-07, NFR-08]`

### 14.2 Stale-commit auto-merge guard
- **Bad path -- stale docs auto-merged.** Given the docs job started at commit A and the target branch moved to commit B, when merge is attempted (`A docs change based on an outdated commit is not auto-merged`), then auto-merge is refused, the MR remains unmerged, and the job is marked stale. `[TZ.md §3 FR-R-12; §4 NFR-07]`
- **Bad path -- stale MR becomes a code change.** Given a stale job, when the MR is updated, then it must not gain code changes; invariant: docs-only scope and no merge. `[TZ.md §3 FR-R-05, FR-R-12; §4 NFR-07]`
- **Bad path -- fresh run duplicates stale MR or action.** Given a stale job, when a fresh run completes, then exactly one fresh docs-only MR exists and the old MR is not duplicated; invariant: one fresh MR, old MR unmerged. `[TZ.md §3 FR-C-06, FR-R-03; §4 NFR-01, NFR-07]`
- **Bad path -- crash after stale detection.** Given the runner detects stale and dies before recording it, when resumed, then no auto-merge occurs and the stale state is recorded before any merge; invariant: no merge of stale content. `[TZ.md §3 FR-R-03, FR-R-12; §4 NFR-01, NFR-07]`
- **Happy path -- stale proposal scenario.** Given the `@proposal` stale-commit scenario in `scenarios/uc4-llm-docs.feature`, when it runs on mocks, then it passes; a fresh run produces one docs-only MR and P0 llm-docs scenarios stay green. `[TZ.md §3 FR-R-12; §6 UC-1; §9 P1]`

## Exit gate G14

All scenarios above pass; P0 llm-docs scenarios remain green; trace, dashboard, and stale-commit evidence is recorded. Failure blocks task 15.
