---
id: "22"
title: "SVACE and Trivy for Java"
priority: P1
status: pending
depends_on: ["G9", "G21"]
gate_out: G22
tz: ["§3 FR-C-01..FR-C-09, FR-L-01..FR-L-04, FR-R-01..FR-R-14, FR-S-03", "§4 NFR-01, NFR-02, NFR-04, NFR-05, NFR-06, NFR-07, NFR-08, NFR-10", "§6 UC-3", "§8"]
scenarios: ["scenarios/uc1-vulnerability-fixes.feature"]
contracts: ["docs/contracts/shared.md", "docs/contracts/mock-wire.md"]

---

# 22 -- SVACE and Trivy for Java

## Outcome

A working Java vulnerability-fix use case: Trivy and SVACE connectors sync daily findings into PostgreSQL; a Java runner fixes one vulnerability per merge request, verifies the fix, reuses existing results, reports uncovered repositories, and stops on provider or verification failure.

## Subtasks

### 22.1 Findings connectors and sync
- **Bad path -- failed Trivy sync (`A failed Trivy sync keeps the previous findings`).** Given the previous findings exist, when sync fails, then facts, cursor, and `missing` stay unchanged and the run log records failure; invariant: no runner sees partial facts and no job is created. `[TZ.md §3 FR-C-03, FR-C-04; §4 NFR-10]`
- **Bad path -- unauthorized or malformed findings call.** Given missing token or malformed payload from Trivy/SVACE, then sync fails with a typed error; invariant: stored facts unchanged and no job is created. `[TZ.md §3 FR-C-05, FR-C-08; §4 NFR-05, NFR-10]`
- **Bad path -- duplicate finding or replay.** Given the same finding key appears twice or sync repeats, when committed, then exactly one row exists; invariant: cursor and missing markers remain deterministic. `[TZ.md §3 FR-C-03; §4 NFR-01, NFR-04]`
- **Bad path -- resolved vulnerability (`A resolved vulnerability is not fixed again`).** Given CVE-2026-0003 was present and is absent from the current successful sync, then it is marked missing and no fix job is scheduled; invariant: previous facts remain readable. `[TZ.md §3 FR-C-02, FR-C-03; §4 NFR-04]`
- **Happy path -- daily findings sync.** Given valid mock findings, when Trivy and SVACE sync, then facts and contract views expose findings with version and project keys and connector run log records success. `[TZ.md §3 FR-C-01..FR-C-04; §6 UC-3]`

### 22.2 Java fix runner, verification, idempotency
- **Bad path -- concurrent runners (`Two runners cannot work on the same repository at the same time`).** Given two Java runners target one repository, then one owns the target and the other exits without branch or MR; invariant: one owner and no duplicate mutation. `[TZ.md §3 FR-R-02; §4 NFR-02]`
- **Bad path -- repeated run (`A repeated run does not create a duplicate merge request`).** Given an MR exists for the same repository and vulnerability, when the job repeats, then the existing MR is reused; invariant: one MR and no duplicate commit. `[TZ.md §3 FR-R-04, FR-C-06; §4 NFR-01]`
- **Bad path -- failed verification (`A fix that fails verification is not published`).** Given a candidate fix fails the Java verification check, then the job fails; invariant: no branch or MR. `[TZ.md §3 FR-R-05; §4 NFR-07]`
- **Bad path -- provider outage (`An LLM proxy outage stops the job without repository changes`).** Given the LLM connector is unavailable, then no mutation occurs and the job stays retryable; invariant: no branch, MR, or budget overrun. `[TZ.md §3 FR-R-06, FR-L-04; §4 NFR-06, NFR-10]`
- **Bad path -- uncovered ecosystem (`A repository with no matching ecosystem runner is reported`).** Given a repository has no Java runner/ecosystem match, then no fix is attempted and it is reported in the cycle summary; invariant: no mutation and no silent omission. `[TZ.md §3 FR-R-01, FR-R-08; §4 NFR-04, NFR-10]`
- **Bad path -- one repository has two vulnerabilities.** Given two findings need fixes, when both jobs run, then each produces its own MR keyed by vulnerability; invariant: no combined MR and no lost finding. `[TZ.md §3 FR-R-04, FR-C-06; §4 NFR-01]`
- **Happy path -- one MR per vulnerability (`Daily sync produces one merge request per vulnerability`).** Given daily findings for `payments-api` and a Java recipe, when checks pass and auto-merge policy allows, then one MR per vulnerability is created, verified, traced, and merged; invariant: each MR contains only its vulnerability fix. `[TZ.md §6 UC-3; §3 FR-C-01..FR-R-14; §4 NFR-01, NFR-07]`

## Exit gate G22

Every scenario above passes on mocks; Java toolchain image (JDK 21, Gradle 8.4) runs checks; P0/P1 core tests stay green; evidence with commands, results, and limits is recorded. Failure blocks later use-case completion.
