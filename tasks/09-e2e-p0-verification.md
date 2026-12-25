---
id: "09"
title: "End-to-end P0 verification"
priority: P0
status: pending
depends_on: ["G8"]
gate_out: G9
tz: ["§3 FR-O-01..FR-O-08, FR-R-01..FR-R-14", "§4 NFR-01..NFR-13", "§5", "§8", "§9 G9"]
scenarios: ["scenarios/e0-mock-suite.feature", "scenarios/sdk-core.feature", "scenarios/uc4-llm-docs.feature"]
contracts: ["docs/contracts/shared.md", "docs/contracts/mock-wire.md", "docs/contracts/llm-docs.md", "docs/contracts/orchestrator-api.md", "docs/contracts/connector-sdk.md", "docs/contracts/runner-sdk.md"]

---

# 09 -- End-to-end P0 verification

## Outcome

The complete P0 product works in Compose and Kubernetes: mocks, orchestrator, connector SDK, runner SDK, and llm-docs. Every P0 scenario passes, isolation and resource limits are proven, and measured performance budgets from TZ §5 are met.

## Subtasks

### 09.1 Compose end-to-end
- **Bad path -- P0 scenario red or chain break.** Given the Compose stack, when sync -> job -> runner -> check -> MR -> merge fails at any step, then acceptance stops; invariant: no partial success reported as green. `[TZ.md §3 FR-R-01..FR-R-12; §4 NFR-10; §8]`
- **Bad path -- Compose cap exceeded.** Given stack usage exceeds `0.5 vCPU / 512 MiB`, then acceptance fails; invariant: no over-budget stack is accepted. `[TZ.md §4 NFR-11, NFR-13; §5]`
- **Bad path -- real external system or credential required.** Given a step reaches a real external system or needs a real credential, then acceptance fails; invariant: external calls target mocks only. `[TZ.md §2; §4 NFR-05; §5]`
- **Bad path -- crash during end-to-end run.** Given a runner or mock dies mid-chain, then the retry resumes without duplicate MR and state stays consistent; invariant: no orphan job or duplicate action. `[TZ.md §3 FR-O-03, FR-R-03, FR-R-04; §4 NFR-01, NFR-10]`
- **Happy path -- full chain.** Given the Compose stack on the fixture repository, when llm-docs runs, then one docs-only MR is produced, checks pass, merge happens under policy, and all P0 scenarios pass. `[TZ.md §8; §3 FR-R-01..FR-R-12]`

### 09.2 Kubernetes topology, isolation, cleanup
- **Bad path -- forbidden pod topology.** Given a Job has an extra container, SA token, missing runtimeClass, or missing limits, then acceptance fails; invariant: one pod/one container/no SA token/limits required. `[TZ.md §3 FR-O-02, FR-R-10; §4 NFR-05, NFR-11, NFR-13]`
- **Bad path -- NetworkPolicy or secret leak.** Given the task pod reaches an external network or reads an external secret, then acceptance fails; invariant: no external egress, no external secret. `[TZ.md §3 FR-R-10; §4 NFR-05]`
- **Bad path -- orphan resource after TTL.** Given a finished Job or pod remains after TTL, then acceptance fails; invariant: no orphan resource. `[TZ.md §3 FR-O-08; §4 NFR-10]`
- **Bad path -- Kubernetes/Compose topology mismatch.** Given hostnames, limits, or executor behavior differ between environments, then acceptance fails; invariant: identical topology contract. `[TZ.md §3 FR-O-06; §4 NFR-12, NFR-13]`
- **Happy path -- Kubernetes end-to-end.** Given the Kubernetes stack, when the scheduled job runs, then one pod with one container and virtualized runtime class completes llm-docs, P0 scenarios pass, and cleanup works. `[TZ.md §3 FR-O-02, FR-O-08, FR-R-10; §4 NFR-05, NFR-10]`

### 09.3 Performance budgets and G9 report
- **Bad path -- missing measurement.** Given job dispatch latency, cold start, RSS, image size, or step-write latency is missing, then G9 fails; invariant: all measurements required. `[TZ.md §4 NFR-11; §5]`
- **Bad path -- budget exceeded.** Given a measurement exceeds TZ §5, then G9 fails; invariant: no acceptance over budget. `[TZ.md §4 NFR-11; §5]`
- **Bad path — open P0 gate or scenario.** Given any P0 gate G1..G8 or P0 scenario is open, then G9 fails; invariant: no open P0 failure. `[TZ.md §4 NFR-11; §8; §9 G9]`
- **Bad path -- trace chain incomplete.** Given a job trace omits steps, mutations, keys, or model cost, then G9 fails; invariant: every job/step/mutation/cost traceable. `[TZ.md §3 FR-R-14; §4 NFR-08]`
- **Happy path — accepted report.** Given both runs, when measurements are within limits and all P0 scenarios/gates pass, then the G9 evidence report is complete and recorded. `[TZ.md §4 NFR-11; §8; §9 G9]`

## Exit gate G9

Every scenario above passes; all P0 gates G1..G8 are proven; measurements with commands, results, and limits are recorded. Failure blocks P1 task 10.

## Verification evidence

> Reopened 2026-12-24 by owner review. Previous evidence is historical only.

Full report: `docs/p0-acceptance-report.md` (gates G1--G9, P0 scenario map, measurements, bad-path matrix, environment notes). Acceptance scripts: `tests/e2e/p0_compose_acceptance.py`, `tests/e2e/p0_k8s_acceptance.py`, `scripts/validate_p0_parity.py`.

Two clean passes ran for each environment on the final code; both green.

| Check | Command / procedure | Observed result | Limits / notes |
|---|---|---|---|
| P0 Compose acceptance | `python3 tests/e2e/p0_compose_acceptance.py` | `p0 compose acceptance ok`; mock P0 suite `mock suite e2e ok`; scheduled job succeeded attempt 1, 6 steps, 3 action keys, usage `{turns:1,tokens:19,cost_usd:0.00019}`, branch `pemo/llm-docs-f976f362` merged, `src/app.py` unchanged, 1 artifact; second trigger `deduped:true`; crash/resume job attempt 2, 1 MR on `pemo/llm-docs-crash-ru`; mock-death job attempt 2, 1 MR on `pemo/llm-docs-mock-die`; compose peak 30.3 MiB / 8.7% CPU; static limits sum 0.5 vCPU / 512 MiB; trace chain runner 7 spans, gitlab 38 spans, llm 2 spans sharing job `trace_id` | Job/step gates, cap, isolation, no external calls |
| P0 Kubernetes acceptance | `python3 tests/e2e/p0_k8s_acceptance.py` | `p0 k8s acceptance ok`; job succeeded attempt 1, 6 steps, 3 actions with same `trace_id`, 1 artifact, trace endpoint steps=6/actions=3; task Job 1 container `runner`, image `pemo/runner-llm-docs:dev`, `pemo-sandbox`, no SA token, limits 1 CPU / 2Gi, read-only rootfs, nonroot 65534, drop ALL, emptyDir, pod Succeeded exit 0; pod start 0.0 s delta at 1 s granularity; external egress blocked (`ConnectionRefusedError`); no `0.0.0.0/0`; empty Secret list; TTL reconcile `cleaned: 5`, 0 orphan task Jobs, 0 orphan pods | No orphan resources, isolation, trace |
| Latency measurements | P0 Compose/K8s scripts | Dispatch p95: Compose 20.3 ms (19.8--103.1), K8s 86.2--101.3 ms (66.8--106.2); step journal write p95: Compose 51.2 ms (p50 6.7), K8s 9.2 ms (p50 8.1); runner cold start 0.7 ms; connector cold start p95 31.4--34.4 ms | Dispatch P95 <= 5 s; step write P95 <= 200 ms; cold start <= 2 s |
| Topology parity | `python3 scripts/validate_p0_parity.py`; `python3 scripts/validate_topology.py` | `p0 parity ok`: 7 mock hosts/port 8080, connectors/orchestrator/postgres names+ports, DB/base URLs, recipe `llm-docs`, schedule `0 2 * * *`, tokens, task limits 1/2Gi, policies; `topology ok` | Compose 0.5 vCPU / 512 MiB total cap; K8s quota/limitrange/network policies |
| Measurements / budgets | `docs/p0-acceptance-report.md`; `runner_measure.py`, `connector_reference.py`, image inspect | All required measurements present: dispatch, cold start, RSS, image sizes, step write, Compose peak, K8s top, cleanup | All within TZ §5 / shared.md targets |
| Regression + lint | workspace `cargo test -- --test-threads=1`, `cargo clippy --workspace --all-targets -- -D warnings`, `guard.py --deep` | All crate suites green (mock 9+5, orchestrator 20+1+2, connector-example 3+14, connectors 4, runner 3+11, connector-build 11); clippy clean; guard clean | PG 16.16 |

Environment notes (accepted, recorded in report): k3d `pemo-sandbox` RuntimeClass mapped to local `runc` handler (no gVisor/Kata installed); k3s API endpoint `192.168.224.0/24:6443` allowed for orchestrator control plane only; Compose local executor runs the runner binary inside the orchestrator container under the stack cap, Kubernetes runs one Job per task; pod-start timestamps have 1 s granularity; stale-commit `@proposal` is P1 task 14.
