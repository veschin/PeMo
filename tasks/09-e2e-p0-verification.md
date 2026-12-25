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
