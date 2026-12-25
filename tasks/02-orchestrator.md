---
id: "02"
title: "Orchestrator"
priority: P0
status: pending
depends_on: ["G1"]
gate_out: G2
tz: ["§2 Orchestrator", "§3 FR-O-01..FR-O-08", "§4 NFR-01, NFR-02, NFR-05, NFR-08, NFR-10, NFR-11, NFR-12, NFR-13", "§5", "§8", "§9 G2"]
scenarios: ["scenarios/sdk-core.feature"]
contracts_out: ["docs/contracts/orchestrator-api.md", "docs/contracts/storage.sql"]
contracts: ["docs/contracts/shared.md", "docs/contracts/mock-wire.md"]

---

# 02 -- Orchestrator

## Outcome

A separate control module turns schedules, fact events, or manual triggers into exactly one Kubernetes Job with one pod and one runner container. It owns job/step state, target lock, lease/heartbeat/resume, retry, deadline, cancel, budget, trace context, and TTL cleanup, and behaves the same with a local executor.

## Contract outputs

- `docs/contracts/orchestrator-api.md`: exact base path and endpoints for job creation, job context, heartbeat, step save, complete, fail, cancel, trace, artifacts, health; JSON request/response schemas; job and step states; error envelope per `docs/contracts/shared.md`; JWT claims and auth; idempotency and replay rules; lease, heartbeat, retry, TTL values; executor selection and Kubernetes Job spec fields.
- `docs/contracts/storage.sql`: schema `core`; tables `jobs`, `job_steps`, `actions`, `artifacts`, `connector_runs`, `entity_links`; keys and constraints for dedupe and idempotency; artifact size and retention columns; indexes for claim/lease/state; PostgreSQL 16 compatible.

## Subtasks

### 02.1 Trigger validation, dedupe, and job creation
- **Bad path -- duplicate trigger.** Given a job exists for `(recipe, target, input_version)`, when the same trigger or a concurrent duplicate arrives, then the existing job is returned; invariant: one job, one pod, no second step or mutation. `[TZ.md §3 FR-O-01, FR-O-04; §4 NFR-02, NFR-10]`
- **Bad path -- malformed or unauthorized trigger.** When input is malformed, the recipe or target is unknown, or the caller is unauthorized, then a typed error is returned; invariant: no job, pod, or step is persisted. `[TZ.md §3 FR-O-01, FR-O-05; §4 NFR-05, NFR-12]`
- **Bad path -- stale input version or unexpected target.** When a trigger carries an outdated input version or unexpected target, then a typed conflict/validation error is returned; invariant: existing jobs and targets are unchanged. `[TZ.md §3 FR-O-01; §4 NFR-10, NFR-12]`
- **Bad path -- crash after job insert before pod creation.** Given the controller dies between persisting a job and creating its Job, when recovery runs, then the same job is reused and no duplicate pod is created; invariant: one job and idempotent side effect. `[TZ.md §3 FR-O-01, FR-O-02; §4 NFR-01, NFR-10]`
- **Happy path -- one job per trigger.** Given a valid schedule, fact event, or manual trigger, when it fires, then one job persists with key, image, limits, budget, and trace context. `[TZ.md §3 FR-O-01, FR-O-07; §4 NFR-12]`

### 02.2 One-container Kubernetes Job, local executor, cleanup
- **Bad path -- forbidden pod spec.** Given a spec has more than one container, a ServiceAccount token, no virtualized runtime class, or missing limits, when submitted, then the executor rejects it; invariant: no pod is created and no job is marked running. `[TZ.md §3 FR-O-02; §4 NFR-05, NFR-11, NFR-13]`
- **Bad path -- Kubernetes API timeout or failure.** When Job creation or watch fails, then a typed retryable error is returned; invariant: no duplicate Job, no orphan reference, and status is recoverable. `[TZ.md §3 FR-O-02, FR-O-08; §4 NFR-10, NFR-11]`
- **Bad path -- local and Kubernetes diverge.** Given the same job contract, when the local executor produces a different lock, lease, resume, or terminal state, then the contract test fails; invariant: identical behavior across executors. `[TZ.md §3 FR-O-06; §4 NFR-12]`
- **Bad path -- pod crashes before or during start.** Given a pod exits unexpectedly, when the job is inspected, then it is not left marked done; invariant: no orphan pod and a retry can reclaim the job. `[TZ.md §3 FR-O-03, FR-O-08; §4 NFR-10]`
- **Happy path -- one pod and clean TTL.** Given a valid job, when Kubernetes creates it, then the pod has one runner container, runtimeClass, limits, TTL, and no SA token; after finish the Job and pod are removed. `[TZ.md §3 FR-O-02, FR-O-08; §4 NFR-05, NFR-11]`

### 02.3 Target lock, lease, resume, retry, cancel, budgets, trace
- **Bad path -- runner dies mid-step.** Given a running job stops heartbeating, when the lease expires, then a new attempt resumes from the saved step (`A runner resumes an interrupted pipeline from the last completed step`); invariant: completed steps with the same input are not replayed and no duplicate mutation occurs. `[TZ.md §3 FR-O-03, FR-O-04; §4 NFR-01, NFR-02, NFR-10]`
- **Bad path -- target lock race.** Given two jobs target the same resource (`Only one runner owns a work item at a time`), when both try to lock it, then one is rejected or queued with a typed reason; invariant: one owner, no second step write. `[TZ.md §3 FR-O-04; §4 NFR-02]`
- **Bad path -- cancel or deadline race.** Given cancel or deadline arrives while a step is about to save, then no later step or new attempt is admitted and final status is cancelled or failed; invariant: no post-cancel write. `[TZ.md §3 FR-O-03; §4 NFR-10]`
- **Bad path -- budget breach or partial step save.** Given a budget breach or a step save fails atomically, then the job receives a typed failure and no partial step is visible; invariant: no budget overrun and no downstream mutation. `[TZ.md §3 FR-O-03, FR-O-05, FR-O-07; §4 NFR-10, NFR-12]`
- **Bad path -- retry beyond deadline.** Given repeated transient failures, when the retry policy reaches its deadline or attempt limit, then the job terminates with a typed failure; invariant: no infinite retry and no state loss. `[TZ.md §3 FR-O-03; §4 NFR-10]`
- **Happy path -- resume and trace.** Given saved step state, when a new attempt runs, then it resumes from that step; a trace links job and step events and includes budget data (`Every job exposes a trace of steps, mutations and model cost`). `[TZ.md §3 FR-O-03, FR-O-07; §4 NFR-08]`

## Exit gate G2

Every scenario above passes in tests and in kind/k3d with a stub runner; pod spec, cleanup, dispatch latency, and step-write latency are measured and recorded. Failure blocks task 03.
