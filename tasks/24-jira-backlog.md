---
id: "24"
title: "Jira backlog to MR"
priority: P2
status: pending
depends_on: ["G15"]
gate_out: G24
tz: ["§3 FR-C-01..FR-C-09, FR-L-01..FR-L-04, FR-R-01..FR-R-14, FR-S-03", "§4 NFR-01, NFR-02, NFR-04, NFR-05, NFR-06, NFR-07, NFR-08, NFR-10", "§6 UC-5", "§8"]
scenarios: ["scenarios/uc3-jira-backlog.feature"]
contracts: ["docs/contracts/shared.md", "docs/contracts/mock-wire.md"]

---

# 24 -- Jira backlog to MR

## Outcome

A working scheduled backlog use case: the Jira connector supplies ready tasks, the GitLab connector supplies repositories and MR mutations, service-to-repository mapping is enforced, one runner owns a task, verification gates publication, and provider or Jira failures stop without repository mutation.

## Subtasks

### 24.1 Task selection, mapping, and claim
- **Bad path -- unmapped service (`A task without a mapped repository is not started`).** Given Jira task PAY-103 names an unknown service, then the task is skipped with a recorded reason; invariant: no GitLab mutation, Jira status unchanged. `[TZ.md §3 FR-S-03, FR-R-07; §4 NFR-05, NFR-10]`
- **Bad path -- Jira outage (`Jira outage prevents claiming work`).** Given the Jira connector is unavailable, then no task is claimed and the run is retryable; invariant: no GitLab mutation. `[TZ.md §3 FR-C-08, FR-R-06; §4 NFR-10]`
- **Bad path -- malformed or unauthorized Jira fact.** Given bad input or missing token, then a typed error is returned; invariant: no task state change, no job, no GitLab mutation. `[TZ.md §3 FR-C-05, FR-C-08; §4 NFR-05, NFR-12]`
- **Bad path -- concurrent claim (`Two runners cannot take the same Jira task`).** Given two runners claim PAY-102, then one processes and the other creates no branch or MR; invariant: one owner and one mutation. `[TZ.md §3 FR-R-02; §4 NFR-02]`
- **Bad path -- task cancelled before execution (`A task cancelled before execution is not delivered`).** Given PAY-104 moves to Cancelled before start, then the runner stops without MR; invariant: observed task state is recorded and Jira status unchanged. `[TZ.md §3 FR-R-05; §4 NFR-07]`
- **Happy path -- ready task (`A ready Jira task produces one merge request`).** Given PAY-101 is ready for mapped service, when the runner runs, then one MR linked to PAY-101 exists and the task is not selected again while its MR is open. `[TZ.md §6 UC-5; §3 FR-C-01..FR-R-14; §4 NFR-04]`

### 24.2 Verifying, publishing, safety
- **Bad path -- failed verification (`A change that fails verification is not published`).** Given the code change fails a repository check, then no MR is created and Jira status is unchanged; invariant: no production mutation. `[TZ.md §3 FR-R-05, FR-R-12; §4 NFR-07]`
- **Bad path -- crash/resume duplicate (`A resumed job does not duplicate the merge request`).** Given the job created an MR and died before recording completion, when resumed, then the existing MR is reused; invariant: one MR and no duplicate Jira update. `[TZ.md §3 FR-R-03, FR-C-06; §4 NFR-01]`
- **Bad path -- prompt injection widens target (`Task text cannot widen the runner's target`).** Given PAY-107 asks to change another repository, then the runner mutates only the mapped repository and records policy rejection; invariant: target and permissions unchanged. `[TZ.md §3 FR-R-07; §4 NFR-05]`
- **Bad path -- provider outage or budget breach.** Given LLM failure or budget breach, then no MR or Jira update occurs and the job is retryable; invariant: no overspend and no partial mutation. `[TZ.md §3 FR-R-06, FR-L-04; §4 NFR-06, NFR-07]`
- **Bad path -- Jira mutation replay conflict.** Given the same mutation key carries different input or Jira returns an error, then the connector returns a typed `conflict`/error; invariant: existing Jira state and MR unchanged. `[TZ.md §3 FR-C-06, FR-C-08; §4 NFR-01, NFR-10]`
- **Bad path -- two ready tasks for one repository.** Given two tasks target one service, then target lock serializes processing or one waits; invariant: no simultaneous branches that overwrite each other. `[TZ.md §3 FR-R-02; §4 NFR-02]`
- **Happy path -- task to MR.** Given a mapped ready task, when checks pass and policy allows, then one MR is created, verification and trace/cost recorded, and the task outcome is recorded without duplicate updates. `[TZ.md §6 UC-5; §3 FR-R-02..FR-R-14; §4 NFR-07, NFR-08]`

## Exit gate G24

Every scenario above passes on mocks; P0/P1/P2 core tests stay green; evidence with commands, results, and limits is recorded. Project remains accepted against TZ.
