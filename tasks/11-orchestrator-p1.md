---
id: "11"
title: "Orchestrator P1"
priority: P1
status: pending
depends_on: ["G9"]
gate_out: G11
tz: ["§3 FR-O-01, FR-O-03, FR-O-07", "§4 NFR-02, NFR-03, NFR-08, NFR-10, NFR-11", "§9 P1"]
scenarios: ["scenarios/sdk-core.feature"]
contracts: ["docs/contracts/shared.md", "docs/contracts/orchestrator-api.md"]

---

# 11 -- Orchestrator P1

## Outcome

The orchestrator enforces concurrency quotas and retry/backoff limits, exposes richer OpenTelemetry metrics, and supports operator dashboards while preserving every P0 job-lifecycle behavior.

## Subtasks

### 11.1 Concurrency quotas and retry/backoff
- **Bad path -- admission above quota.** Given a connector or recipe quota is full, when another job is triggered, then it is rejected or queued with a typed reason; invariant: no extra concurrent job and no extra step write. `[TZ.md §3 FR-O-01; §4 NFR-03]`
- **Bad path -- retry beyond cap.** Given a job keeps failing, when attempts reach the cap, then terminal failure is recorded; invariant: no further attempt and no lost job. `[TZ.md §3 FR-O-03; §4 NFR-10]`
- **Bad path -- backoff ignored or premature.** Given a retryable failure with delay, when the retry starts, then the delay is respected; invariant: no early retry and no infinite wait. `[TZ.md §3 FR-O-03; §4 NFR-03]`
- **Bad path -- concurrent duplicate trigger under full quota.** Given the same job key arrives twice while quota is full, then one is queued/accepted and the other returns the existing job; invariant: one job and one pod. `[TZ.md §3 FR-O-01; §4 NFR-02, NFR-03]`
- **Bad path -- quota or retry policy malformed.** Given an invalid quota or retry policy, when loaded, then validation fails; invariant: existing job defaults unchanged. `[TZ.md §3 FR-O-03; §4 NFR-12]`
- **Happy path -- work within limits.** Given capacity remains, when jobs are triggered, then they are admitted, retried within cap, and terminal outcomes are recorded. `[TZ.md §3 FR-O-01, FR-O-03; §4 NFR-03]`

### 11.2 Telemetry, trace chain, dashboards
- **Bad path -- trace context lost across components.** Given a job passes from orchestrator to runner, when trace context is missing (`Every job exposes a trace of steps, mutations and model cost`), then the gate fails; invariant: trace identity preserved end to end. `[TZ.md §3 FR-O-07; §4 NFR-08]`
- **Bad path -- attributes missing.** Given metrics/traces omit job, step, retry, or cost attributes, when inspected, then the gate fails; invariant: every job/step has complete attributes. `[TZ.md §3 FR-O-07; §4 NFR-08]`
- **Bad path -- telemetry changes lifecycle or exceeds budget.** Given telemetry is enabled, when lifecycle semantics or budgets differ from P0, then the gate fails; invariant: P0 behavior unchanged and budget respected. `[TZ.md §4 NFR-08, NFR-11]`
- **Bad path -- dashboard omits failed or queued jobs.** Given queued, running, failed, or cancelled jobs, when the dashboard is read, then missing states fail the gate; invariant: all terminal and active states visible. `[TZ.md §3 FR-O-07; §4 NFR-08]`
- **Happy path -- metrics and dashboards.** Given normal and failed jobs, when metrics are read, then queue time, lease activity, retries, failures, TTL cleanup, and dispatch latency are visible and one trace crosses orchestrator and runner. `[TZ.md §3 FR-O-07; §4 NFR-08]`

## Exit gate G11

All scenarios above pass; P0 lifecycle, resume, lock, and cleanup tests remain green; metrics and trace measurements are recorded with commands and limits. Failure blocks task 12.
