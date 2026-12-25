---
id: "07"
title: "Runner SDK: implementation"
priority: P0
status: pending
depends_on: ["G2", "G5", "G6"]
gate_out: G7
tz: ["§2 Runner", "§3 FR-R-01..FR-R-14, FR-L-01..FR-L-04, FR-S-04", "§4 NFR-01, NFR-02, NFR-05, NFR-06, NFR-07, NFR-08, NFR-09, NFR-10, NFR-11, NFR-12", "§5", "§8", "§9 G7"]
scenarios: ["scenarios/sdk-core.feature", "scenarios/uc4-llm-docs.feature"]
contracts: ["docs/contracts/shared.md", "docs/contracts/orchestrator-api.md", "docs/contracts/connector-sdk.md", "docs/contracts/runner-sdk.md"]

---

# 07 -- Runner SDK: implementation

## Outcome

The runner SDK executes typed recipes through the orchestrator API, resumes after a kill, enforces gates and idempotency, honors budgets and locks, runs Pi only as an optional RPC subprocess, emits traces, and packages a single-container task image for a virtualized runtime.

## Subtasks

### 07.1 Step execution, resume, idempotency, gate
- **Bad path -- kill after step result before atomic save.** Given a step result exists but the save did not commit (`A runner resumes an interrupted pipeline from the last completed step`), then the step is not marked done and no partial state is visible; invariant: no duplicate external action. `[TZ.md §3 FR-R-03, FR-R-04; §4 NFR-01, NFR-10]`
- **Bad path -- resume replays a completed step or repeats mutation.** Given a completed step has the same input, then it is not executed again (`A repeated external mutation is idempotent`); invariant: one external object and one step state. `[TZ.md §3 FR-R-03, FR-R-04, FR-C-06; §4 NFR-01]`
- **Bad path -- verification failure.** Given verification fails (`A failed check stops the pipeline before mutation`), then the pipeline stops with the reason; invariant: no mutation, branch, or merge request. `[TZ.md §3 FR-R-05; §4 NFR-07]`
- **Bad path -- connector timeout or error.** Given a connector read/mutate times out or errors, then the step stops with a typed retryable error; invariant: no later mutation and no partial step result. `[TZ.md §3 FR-R-05, FR-C-08; §4 NFR-07, NFR-10]`
- **Bad path -- missing step output or unexpected input version.** Given a step's saved output is missing or input hash mismatches, then the runner refuses the incomplete replay; invariant: no stale step is treated as completed and no duplicate action occurs. `[TZ.md §3 FR-R-03; §4 NFR-01, NFR-10]`
- **Happy path -- full recipe execution and trace.** Given a valid recipe and mock connectors, when it runs, then steps execute in order, results save atomically, and trace includes job, steps, mutations, keys, and cost (`Every job exposes a trace of steps, mutations and model cost`). `[TZ.md §3 FR-R-02..FR-R-05, FR-R-14; §4 NFR-08]`

### 07.2 Safety, lock, budgets, Pi RPC, content boundaries
- **Bad path -- concurrent runner on same target.** Given one runner locks a target, when a second runner starts (`Only one runner owns a work item at a time`), then it cannot execute steps; invariant: one owner and one mutation. `[TZ.md §3 FR-R-02; §4 NFR-02]`
- **Bad path -- LLM budget breach or proxy refusal.** Given budget is exceeded or LLM connector refuses (`An LLM proxy failure is recorded and the job stays retryable`), then the step stops with typed error; invariant: no later mutation and no overspend. `[TZ.md §3 FR-R-06, FR-L-04; §4 NFR-06]`
- **Bad path -- Pi subprocess timeout or crash.** Given Pi crashes or times out, then the step returns a typed error; invariant: no direct model call and no mutation. `[TZ.md §3 FR-R-11, FR-L-01; §4 NFR-05, NFR-06]`
- **Bad path -- untrusted content widens target.** Given untrusted text asks for another target, permission, or scope, then the runner rejects it; invariant: target, permissions, and scope unchanged. `[TZ.md §3 FR-R-07; §4 NFR-05]`
- **Bad path -- direct external or LLM access.** Given a step attempts direct external network or direct model call (`A runner cannot reach external systems or the LLM provider directly`), then it is blocked with a typed policy error; invariant: only connectors are used. `[TZ.md §3 FR-R-10, FR-R-11, FR-L-01; §4 NFR-05, NFR-12]`
- **Happy path -- safe Pi and model path.** Given a recipe with Pi, when it runs, then Pi is a subprocess and model calls still go through the LLM connector; without Pi, the recipe runs without Node/Pi. `[TZ.md §3 FR-R-11, FR-L-01..FR-L-04; §4 NFR-06]`

### 07.3 Single-container task image and resource budgets
- **Bad path -- forbidden container properties.** Given a task container is root, has writable rootfs, an extra container, mounted secret, external network, missing runtimeClass, or limits, then validation fails; invariant: no task admitted. `[TZ.md §3 FR-R-10; §4 NFR-05, NFR-11, NFR-13]`
- **Bad path -- resource budget breach.** Given cold start, RSS, or step-write latency exceeds TZ §5, then the gate fails; invariant: no acceptance above budget. `[TZ.md §4 NFR-11; §5]`
- **Bad path -- crash loop in task container.** Given the task container exits before saving a step, when attempted again, then no completed step is lost and no duplicate action occurs; invariant: job state consistent and retry allowed. `[TZ.md §3 FR-R-03; §4 NFR-01, NFR-10]`
- **Bad path -- missing artifact write space.** Given the workspace is read-only or emptyDir is absent, then the task fails with a typed error; invariant: no mutation and no state outside declared storage. `[TZ.md §3 FR-R-10, FR-S-04; §4 NFR-09, NFR-10]`
- **Happy path -- accepted task image.** Given a valid image, when started by the orchestrator, then it runs as one non-root container with read-only rootfs, writable emptyDir, limits, virtualized runtime class, and trace output. `[TZ.md §3 FR-R-10, FR-R-14; §4 NFR-05, NFR-11; §5]`

## Exit gate G7

Every scenario above passes; P0 runner SDK tests are green; Pi RPC and container checks are verified; measurements are recorded with commands, results, and limits. Failure blocks task 08.

## Verification evidence

> Reopened 2026-12-24 by owner review. Previous evidence is historical only.

Implementation: `crates/pemo-runner` (recipe parser/validator, orchestrator and connector clients, workspace sandbox, durable step engine, verification gate, action keys, budgets, artifacts, Pi JSON-lines RPC, telemetry), `recipes/llm-docs.yaml`, `deploy/images/runner.Dockerfile`, `tests/fixtures/pi/mock-pi.py`.

Two clean passes ran on PostgreSQL 16.16 with the real orchestrator HTTP server, GitLab connector and mock suite; both green.

| Check | Command / procedure | Observed result | Limits / notes |
|---|---|---|---|
| Runner SDK tests | `PEMO_TEST_DATABASE_URL=postgres://pemo:pemo@127.0.0.1:55432/pemo_test cargo test -p pemo-runner -- --test-threads=1` | 11 runner_sdk + 3 container_policy passed, 0 failed; twice | Covers 07.1--07.3 bad paths: full 6-step recipe + trace/actions/keys/cost, save failure after external commit + resume reconciles one MR, provider outage retryable + resume from failed step, scope rejection `docs_only_violated`, failed check recorded passed=false + `verification_failed`, wrong input hash `step_input_mismatch`, corrupt output hash `missing_step_output`, target lock/expired lease `lease_lost`, `unexpected_target`, token/cost budget breach and `invalid_budget`, malformed LLM output + unconfigured connector `policy_violation`, unknown kind/gate/type-mismatch validation, Pi happy + crash/timeout/protocol errors, artifact corruption on resume `artifact_mismatch` |
| Container policy | `cargo test -p pemo-runner --test container_policy` | 3 passed | One `runner` container, non-root 65534, read-only rootfs, dropped caps, no SA token/secret, runtimeClass `pemo-sandbox`, cpu/memory limits, writable `emptyDir`; extra container, root, secretKeyRef, hostNetwork, missing limits/runtimeClass rejected; runner Dockerfile has no secrets/Node/Pi and runs as 65534 |
| Runner measurement | `cargo build --release -p pemo-runner && python3 tests/e2e/runner_measure.py` | `runner measure ok`: binary 842,296 bytes, cold start 0.7 ms, run 1061.7 ms, peak RSS 3,264 KiB, 1 step + 1 artifact saved; twice | Cold start target <= 2 s; RSS well within 64--256 MiB connector/task budgets |
| Step journal write latency | orchestrator task 02 measurement (HTTP POST /steps, 20 samples on PG 16.16) | p50 7.7 ms, p95 9.9 ms | Target P95 <= 200 ms; runner uses same 5 s step-save API with atomic replay semantics |
| Lint / guard | `cargo clippy --workspace --all-targets -- -D warnings`; `python3 ~/.omp/agent/managed-skills/code-guard/scripts/guard.py --deep` | clippy clean; guard `summary: clean` | Covers new Rust, Python Pi fixture and measurement script |

Environment note: `tests/fixtures/pi/mock-pi.py` is the deterministic Pi RPC subprocess used only by tests; the llm-docs runner image contains no Node/Pi. Pi protocol checks: hello/hello_ok `pemo-pi-v1`, monotonic `llm_request` ids, model/tool policy, budget charge per request, typed `pi_crashed`/`pi_timeout`/`pi_protocol_error`, typed `read_file`/`write_file` tools confined to the workspace. Runner engine blocks mutation without a persisted passed verify step, revalidates base SHA (`stale_base`) and re-runs the declared check before merge (`checks_failed`), and rejects `auto_merge` when policy is off (`awaiting_review`).
