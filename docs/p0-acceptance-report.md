# P0 end-to-end acceptance report (task 09, gate G9)

Status: accepted on 2026-12-24 for the P0 scope of `TZ.md` §6 UC-1 (`llm-docs`) using mocks only. Revision: `main` at task 09 branch `task/09-e2e-p0-verification` (merged by the task 09 merge commit). No real external system, credential, or network egress was used.

## Gate ledger

| Gate | Task | Evidence location | Result |
|---|---|---|---|
| G1 | 01 Mock suite and topology | `tasks/01-mock-suite.md` | Passed: 14 Rust mock tests, 20 topology tests, Compose/Kubernetes mock acceptance, caps recorded |
| G2 | 02 Orchestrator | `tasks/02-orchestrator.md` | Passed: 20+1+2 orchestrator tests, PG 16.16 schema, k3d Job spec/stub crash-resume/cleanup, dispatch and step-write latency |
| G3 | 03 Connector SDK design | `tasks/03-connector-sdk-design.md` | Passed: `docs/contracts/connector-sdk.md` frozen, review accepted |
| G4 | 04 Connector SDK outputs | `tasks/04-connector-sdk-outputs.md` | Passed: generator validation/drift tests, generated client compiles, GitLab DDL applied twice on PG 16.16 |
| G5 | 05 Connector SDK implementation | `tasks/05-connector-sdk-implementation.md` | Passed: 3+14 connector tests, reference connector e2e (`connector reference e2e ok`), budgets recorded |
| G6 | 06 Runner SDK design | `tasks/06-runner-sdk-design.md` | Passed: `docs/contracts/runner-sdk.md` frozen |
| G7 | 07 Runner SDK implementation | `tasks/07-runner-sdk-implementation.md` | Passed: 11 runner_sdk + 3 container_policy tests, Pi RPC, gates, budgets, image and measurements |
| G8 | 08 llm-docs implementation | `tasks/08-llm-docs-implementation.md` | Passed: 4 LLM connector tests, Compose and Kubernetes llm-docs acceptance twice |
| G9 | 09 End-to-end P0 verification | this report + `tasks/09-e2e-p0-verification.md` | Passed: P0 Compose and Kubernetes acceptance, mock P0 suite, parity, measurements, trace chain |

## P0 scenario coverage

| Scenario file / scenario | Evidence | Observed |
|---|---|---|
| `e0-mock-suite.feature` P0: reset, missing token, stale Confluence version, llm medium effort, GitLab idempotency | `cargo test -p pemo-mocks`; `python3 tests/e2e/mock_suite_http.py --base-url http://127.0.0.1:18081` inside P0 Compose run | 9+5 mock tests passed; `mock suite e2e ok` |
| `sdk-core.feature`: failed sync keeps facts | `cargo test -p pemo-connector-example` (`failed_sync_rolls_back_facts_and_records_failure`) | 14 connector SDK tests passed; rollback + failed run log observed |
| `sdk-core.feature`: runner resumes interrupted pipeline | `runner_sdk` save failure/outage/artifact tests; P0 Compose `crash_resume`; orchestrator lifecycle tests | Attempt 2 resumes from saved steps; no duplicate MR |
| `sdk-core.feature`: repeated external mutation idempotent | connector SDK replay/reconcile/concurrent tests; Compose crash resume | One MR per job; action keys `llm-docs:101:<hash>:commit|mr|merge` |
| `sdk-core.feature`: only one runner owns a work item | orchestrator target-lock tests; `runner_sdk` `target_lock_lease_and_unexpected_target_guard`; Kubernetes one active task pod | Second job returns `409 target_locked`; one task pod per job |
| `sdk-core.feature`: failed check stops before mutation | `runner_sdk` `verification_scope_and_failed_check_block_mutation` | `verification_failed`; verify step `passed=false`; 0 MR |
| `sdk-core.feature`: runner cannot reach external systems/LLM directly | K8s NetworkPolicy egress test; `runner_sdk` unconfigured connector policy; container policy tests | `1.1.1.1:443` blocked (`ConnectionRefusedError`); no `0.0.0.0/0` egress; policy violation before HTTP |
| `sdk-core.feature`: LLM proxy failure recorded/retryable | `runner_sdk` `provider_outage_is_retryable_and_resume_continues_from_failed_step`; `pemo-connectors` upstream 503/504 tests | Job queued retryable; resume executes remaining steps; no MR before resume |
| `sdk-core.feature`: every job exposes trace | P0 Compose trace + telemetry files; P0 Kubernetes trace endpoint + DB trace_id | Trace has 6 steps, 3 actions, keys, usage/cost; runner/connector spans share job trace_id |
| `uc4-llm-docs.feature`: changed sources produce merged docs MR | P0 Compose `happy`; P0 Kubernetes `happy` | 1 MR, branch `pemo/llm-docs-f976f362`, merged; only `docs/llm/overview.md` changed; `src/app.py` intact |
| `uc4-llm-docs.feature`: unchanged sources produce no MR | Second scheduled trigger in P0 Compose/K8s | `deduped:true`, same job id, jobs=1, MR count unchanged |
| `uc4-llm-docs.feature`: code change rejected | `runner_sdk` scope violation test (`CANDIDATE_OUTSIDE_SCOPE`) | `docs_only_violated`, steps stop at generate, 0 MR/branch |
| `uc4-llm-docs.feature`: failed checks block merge | `runner_sdk` failed check test (`CANDIDATE_FAILS_CHECK`) | `verification_failed`, verify step saved `passed=false`, 0 MR |
| `uc4-llm-docs.feature`: auto-merge does not trigger new run | P0 Compose/K8s second trigger after merge | `input_version` excludes `docs/llm/**`; `deduped:true`; 1 MR |
| `uc4-llm-docs.feature`: resumed job does not duplicate MR | P0 Compose crash/resume (orchestrator+runner killed mid-LLM step); runner tests | Attempt 2; 1 MR on `pemo/llm-docs-crash-ru`; 3 succeeded actions |
| `uc4-llm-docs.feature`: two runners same repository | orchestrator target lock tests; one active job/pod in Kubernetes e2e | One owner, no second branch/MR |
| `uc4-llm-docs.feature`: LLM proxy outage leaves repo unchanged | runner outage test; P0 Compose mock-death run | Retryable failure before mutation; after restart attempt 2 creates exactly 1 MR |
| `uc4-llm-docs.feature`: `@proposal` stale commit | deferred to P1 task 14 per task 08.3; engine already records `stale_base` and blocks merge | Not required for G9 |

## Measurements

| Parameter | Procedure | Observed result | Limit / target |
|---|---|---|---|
| Job dispatch latency | P0 Compose: 5 manual `POST /v1/jobs` samples; Kubernetes: 3 in-cluster samples | Compose p95 20.3 ms (samples 19.8--103.1); K8s p95 86.2--101.3 ms (samples 66.8--106.2) | P95 <= 5 s |
| Step journal write latency | P0 Compose 20 `POST /steps` samples; P0 K8s 20 in-cluster samples | Compose p50 6.7 ms, p95 51.2 ms; K8s p50 8.1 ms, p95 9.2 ms | Step write P95 <= 200 ms |
| Runner cold start | `python3 tests/e2e/runner_measure.py` (release binary, fake orchestrator first request); K8s task pod creationTimestamp vs container startedAt | Process 0.7 ms; connector cold start p95 31.4--34.4 ms; K8s pod start 0.0 s delta at 1 s timestamp granularity (same second, image pre-pulled) | <= 2 s excluding image pull |
| Compose stack usage | 0.2 s sampler during P0 Compose happy job (`docker stats`) | peak 30.3--31.0 MiB RSS, 8.3--8.7% CPU (0.083--0.087 vCPU); static compose limits sum 0.5 vCPU / 512 MiB | <= 0.5 vCPU / 512 MiB local cap |
| Compose per-service static limits | `deploy/compose/product.yaml` | postgres 0.15 CPU/128 MiB; mock-suite 0.08/96 MiB; connector-gitlab 0.05/64 MiB; connector-llm 0.05/64 MiB; orchestrator 0.15/128 MiB; scheduler 0.02/32 MiB | Sum exactly 0.5 vCPU / 512 MiB |
| Kubernetes pod usage | `kubectl top pod -n pemo` | orchestrator 1 m CPU / 1 MiB; postgres 13--38 m CPU / 25 MiB; task pod limits cpu `1`, memory `2Gi` | TZ §5 limits; cluster quota 4 CPU / 8 Gi requests |
| Connector/runner RSS | task 05 reference e2e; task 07 measurement | connector-gitlab 4.3 MiB; pemo-runner release peak 3.2 MiB | connector 64--256 MiB; runner task budget |
| Image sizes | `docker image inspect <img> --format '{{.Size}}'` | orchestrator 177,353,521 B (~169 MiB, includes python3+kubectl); connectors 77,610,317 B (~74 MiB); runner-llm-docs 122,794,700 B (~117 MiB); mocks 75,405,157 B (~72 MiB) | Recorded; no larger than required components |
| TTL cleanup | P0 K8s `POST /v1/admin/reconcile` with future now (+1200 s) | `cleaned: 5`; task Jobs remaining 0; `app=pemo-runner` pods remaining 0 | No orphan Job/pod after TTL |
| Trace chain | P0 Compose telemetry files + trace endpoint; P0 K8s trace endpoint + DB | One `trace_id` on job, 6 steps, 3 actions, usage/cost; runner spans 7, gitlab spans 38, llm spans 2 in Compose | Every job/step/mutation/cost traceable |

## Bad-path verification matrix (task 09)

| Scenario | Evidence | Result |
|---|---|---|
| P0 scenario red or chain break | Both acceptance scripts assert every link and exit non-zero on failure | All green, exit 0 |
| Compose cap exceeded | Sampler asserts peak <= 512 MiB / 50% CPU; parity validator asserts static sums <= 0.5 vCPU / 512 MiB | 30.3 MiB / 8.7% peak; 0.5 / 512 static |
| Real external system or credential | Parity validator points every base URL to `mock-*`; P0 scripts use fixture tokens only; no real secrets in repo/compose/k8s | Mock-only |
| Crash during end-to-end run | P0 Compose crash/resume (orchestrator+runner killed while LLM call paused) and mock-death (mock-suite killed) | Attempt 2 succeeded; 1 MR per job; all actions succeeded |
| Forbidden pod topology | P0 K8s task Job inspection; `cargo test -p pemo-runner --test container_policy` | 1 container `runner`, `pemo-sandbox`, no SA token, limits 1/2Gi, read-only rootfs, nonroot 65534, drop ALL, emptyDir |
| NetworkPolicy or secret leak | P0 K8s external egress probe, policy dump, Secret list | Egress blocked; no `0.0.0.0/0`; no pemo Secret objects |
| Orphan resource after TTL | P0 K8s reconcile(+1200 s) and post-cleanup Job/Pod listing | 0 orphan task Jobs, 0 orphan pods |
| Kubernetes/Compose topology mismatch | `python3 scripts/validate_p0_parity.py` | `p0 parity ok`: same 7 mock hosts/port 8080, connector/orchestrator/postgres service names and ports, DB/base URLs, recipe `llm-docs`, schedule `0 2 * * *`, tokens, task limits 1/2Gi, policies |
| Missing measurement or budget exceeded | Measurements table above; assertions in acceptance scripts | All required measurements present and within limits |
| Open P0 gate or scenario | Gate ledger + scenario table above | G1--G9 closed; all P0 scenarios mapped and passing |
| Trace chain incomplete | P0 Compose telemetry cross-check (runner + gitlab + llm spans share `trace_id`); K8s trace endpoint and `core.actions.trace_id` | Complete |

## Environment notes and accepted constraints

- PostgreSQL 16.16 runs in container `pemo-pg16` (`127.0.0.1:55432`, `pemo_test`); all Rust acceptance tests run with `--test-threads=1` against it.
- k3d cluster `pemo` (k3s v1.30.4) has `RuntimeClass pemo-sandbox` mapped to local handler `runc` because gVisor/Kata is not installed on the workstation; the orchestrator and NetworkPolicy still enforce the virtualized class name and isolation fields. Production clusters supply the gVisor/Kata handler.
- k3s Kubernetes API endpoint from `pemo` pods is reached through the cluster service IP and node endpoint `192.168.224.0/24:6443`; `pemo-allow-kubernetes-api` permits egress to the cluster service CIDR and that node endpoint only. External egress remains denied.
- Kubernetes pod start delta uses second-granularity timestamps (same second -> 0.0 s); image pull is excluded because images are pre-imported into the k3d node.
- Compose runs the orchestrator with the local executor: the runner binary is a child process inside the orchestrator container (dev-only) bounded by the stack cap; Kubernetes dispatches one Job per task with the `1 CPU / 2Gi` task limits. Both executors share the same state machine and are covered by `executor_parity` tests.
- Mock hosts are published on `18081:8080` in the product Compose stack (host port 18080 belongs to the task 01 mock-only stack); in-cluster hostnames and port `8080` are identical across environments.
- `@proposal` stale-commit scenario is P1 task 14 scope; the runner engine already blocks stale-base merges with `stale_base`.

## Reproduce

```sh
export PEMO_TEST_DATABASE_URL=postgres://pemo:pemo@127.0.0.1:55432/pemo_test
cargo build --workspace
cargo test -p pemo-connector-build -p pemo-mocks -p pemo-orchestrator -p pemo-connector-example -p pemo-connectors -p pemo-runner -- --test-threads=1
cargo clippy --workspace --all-targets -- -D warnings
python3 scripts/validate_topology.py
python3 scripts/validate_p0_parity.py
python3 tests/e2e/p0_compose_acceptance.py
python3 tests/e2e/p0_k8s_acceptance.py --skip-import
```
