---
id: "17"
title: "Orchestrator P2"
priority: P2
status: pending
depends_on: ["G15"]
gate_out: G17
tz: ["§3 FR-O-01, FR-O-03, FR-O-04, FR-O-07", "§4 NFR-02, NFR-05, NFR-08, NFR-10, NFR-11, NFR-12", "§9 P2"]
scenarios: ["scenarios/sdk-core.feature"]
contracts: ["docs/contracts/shared.md", "docs/contracts/orchestrator-api.md"]

---

# 17 -- Orchestrator P2

## Outcome

Optional orchestrator extensions: operator dashboards and scheduling features beyond the P0 contract. Existing locks, lease, resume, dedupe, cleanup, and guards remain unchanged.

## Subtasks

### 17.1 Extended scheduling
- **Bad path -- new schedule bypasses dedupe/lock/lease.** Given an extended schedule triggers a job, when duplicate keys or same target race, then the same P0 rules apply; a second job or step fails the gate. `[TZ.md §3 FR-O-01, FR-O-04; §4 NFR-02]`
- **Bad path -- invalid schedule or clock.** Given a malformed schedule/timezone or clock jump, when validated/executed, then a typed error returns; invariant: no job created or skipped silently. `[TZ.md §3 FR-O-01; §4 NFR-12]`
- **Bad path -- scheduler crash/restart.** Given the orchestrator dies while scheduling, when it restarts, then no duplicate and no lost job; invariant: persisted schedule/job state consistent. `[TZ.md §3 FR-O-03; §4 NFR-10]`
- **Bad path -- scheduling update changes P0 behavior.** Given a new schedule feature, when P0 lifecycle/resume tests run, then any change fails the gate; invariant: P0 semantics unchanged. `[TZ.md §3 FR-O-03; §4 NFR-12]`
- **Happy path -- extended scheduling.** Given valid extended schedules, when triggered, then jobs follow dedupe, lock, lease, and resume rules and P0/P1 tests stay green. `[TZ.md §3 FR-O-01, FR-O-03; §4 NFR-10]`

### 17.2 Operator dashboards
- **Bad path -- dashboard misreports or omits a state.** Given queued, running, failed, or cancelled jobs, when the dashboard is read, then missing states fail the gate; invariant: every job/step has accurate trace identity. `[TZ.md §3 FR-O-07; §4 NFR-08]`
- **Bad path -- dashboard exposes secrets or mutates jobs.** Given a read-only operator view, when it attempts mutation or leaks credentials, then it fails; invariant: read-only, no secrets. `[TZ.md §4 NFR-05, NFR-12]`
- **Bad path -- telemetry overhead above budget.** Given telemetry and dashboard active, when overhead exceeds TZ §5, then the gate fails; invariant: job latency and budgets unaffected. `[TZ.md §4 NFR-08, NFR-11]`
- **Bad path -- trace chain incomplete.** Given a job passes across components, when trace context is missing, then the gate fails; invariant: continuous trace and cost. `[TZ.md §3 FR-O-07; §4 NFR-08]`
- **Happy path -- accurate read-only dashboard.** Given normal and failed jobs, when dashboards are read, then states, latency, retries, cost, and trace link are correct and P0/P1 tests stay green. `[TZ.md §3 FR-O-07; §4 NFR-08]`

## Exit gate G17

All scenarios above pass; P0/P1 lifecycle tests remain green; evidence recorded; no budget breach. Failure blocks task 18.
