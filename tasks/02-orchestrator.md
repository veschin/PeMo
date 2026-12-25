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

## Verification evidence

> Reopened 2026-12-24 by owner review. Previous evidence is historical only.

Contract outputs: `docs/contracts/orchestrator-api.md`, `docs/contracts/storage.sql` (applied cleanly on PostgreSQL 16.16).

| Check | Command / procedure | Observed result | Limits / notes |
|---|---|---|---|
| Core + lifecycle + parity tests | `PEMO_TEST_DATABASE_URL=postgres://pemo:pemo@127.0.0.1:5432/pemo_test cargo test -p pemo-orchestrator -- --test-threads=1` | 23 passed (20 core, 1 executor parity, 2 lifecycle), 0 failed; repeated cleanly | Covers 02.1--02.3 bad paths: duplicate/concurrent trigger on two DB connections, malformed/unauthorized/stale/unexpected target, crash after insert, target lock, lease expiry/crash resume, cancel/deadline race, budget breach, step conflict/partial save, retry cap/backoff/deadline termination, auth/lease ownership, forbidden pod specs (including non-virtualized runtime class), K8s API timeout/AlreadyExists recovery, trace steps + actions, TTL cleanup, artifact size/job/deadline/lease/JWT/expiry bad paths with step `artifact_refs` validation, local stub crash-resume, and Local/Kubernetes executor parity |
| PostgreSQL schema | Orchestrator startup and test reset apply `docs/contracts/storage.sql` on PostgreSQL 16.16 | schema `core` with six required tables, constraints, indexes and triggers created; `job_steps.artifact_refs` journal column added | Artifact limits enforced by trigger (1 MiB each, 16 MiB per job); dedupe/lock indexes active; `POST/GET /v1/jobs/{id}/artifacts` store/read PostgreSQL artifacts with size/hash/retention/lease/deadline checks and step `artifact_refs` validation return refs in step/context/trace (contract §3.4, §3.8, §3.11) |
| k3d stub runner e2e | `PEMO_TEST_DATABASE_URL=... python3 tests/e2e/orchestrator_k3s.py` | `orchestrator k3s e2e ok` | Runs real orchestrator binary with `PEMO_EXECUTOR=kubernetes`, k3d cluster `pemo`, imported `pemo-runner-stub:dev`, namespace `pemo`, `runtimeClassName: pemo-sandbox` (k3d test RuntimeClass handler `runc`; production cluster supplies the virtualized handler) |
| Pod spec in k3d | Inspect created Job in the script | containers=1 (`runner`), `runtimeClassName=pemo-sandbox`, `automountServiceAccountToken=false`, `ttlSecondsAfterFinished=600`, `backoffLimit=0`, limits cpu `1` / memory `2Gi`, no secret refs | Forbidden specs rejected before Kubernetes call by `validate_k8s_job_manifest` |
| Crash/resume in k3d | Stub crashes after saving step-1 on attempt 1; lease expired; admin reconcile | attempt 2, steps 2, usage `{turns:2, tokens:20, cost_usd:0.0}`; job succeeded; trace complete | Completed step-1 not replayed; old pod descheduled before attempt 2; no orphan Job/pod after TTL cleanup (`job_deleted=true`, `orphan_pods=0`) |
| Dispatch latency | 20 trigger POSTs in k3d (POST response includes Kubernetes Job creation), plus one first-job sample | 20-sample p50 144.9 ms, p95 167.7 ms, max 179.3 ms; first job 124.2 ms | <= 5 s target |
| Step-write latency | 20 HTTP step saves against PostgreSQL 16 | p50 7.7 ms, p95 9.9 ms, max 11.0 ms | <= 200 ms target |
| Local executor + parity | Lifecycle tests + `executor_parity` run real stub / fake kubectl through the same lock, lease, resume, cancel, terminal contract | 3 passed; local and Kubernetes results are byte-equal JSON | Same state machine/lease/resume/cancel behavior for both executors |
| Lint | `cargo clippy --workspace --all-targets -- -D warnings`; `guard.py --deep` | both clean (exit 0) | Covers Rust and Python changed files |

Environment limits: the k3d test uses PostgreSQL 16.16 at `127.0.0.1:5432` in a dedicated container; the k3d cluster `pemo` has the test `pemo-sandbox` RuntimeClass mapped to `runc` because gVisor/Kata is not installed on the workstation. The Job spec still enforces the required `runtimeClassName` and all isolation fields; the production cluster must provide the virtualized handler. Local Compose mode would use `PEMO_EXECUTOR=local` with the same stub binary.
