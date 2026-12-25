---
id: "21"
title: "Unit-test generator"
priority: P1
status: pending
depends_on: ["G9"]
gate_out: G21
tz: ["§3 FR-C-01..FR-C-09, FR-L-01..FR-L-04, FR-R-01..FR-R-14, FR-S-03", "§4 NFR-01, NFR-02, NFR-04, NFR-05, NFR-06, NFR-07, NFR-08, NFR-10", "§6 UC-2", "§8"]
scenarios: ["scenarios/uc5-unit-tests.feature"]
contracts: ["docs/contracts/shared.md", "docs/contracts/mock-wire.md", "docs/contracts/unit-tests.md"]

---

# 21 -- Unit-test generator

## Outcome

A working use case on the SDK: the runner reads Python source through the GitLab connector with a Git-native source version and one batch delta carrying actual changed source content, generates unit tests for `src/app.py` through the LLM connector, verifies them on pristine and deliberately broken code, and publishes one tests-only merge request per source version, merged only under the auto-merge policy.

## Subtasks

### 21.1 Source selection and test generation
- **Bad path -- unchanged source (`Unchanged source produces no merge request`).** Given no source change, when the runner sees the same input version, then no branch, commit, or MR is created; invariant: previous MR and repository stay unchanged and the job is a no-op. `[TZ.md §3 FR-R-08; §4 NFR-04]`
- **Bad path -- code edit proposed (`A proposed test change touching production code is rejected`).** Given the model proposes a path outside `tests/`, when validation runs, then the job stops; invariant: no commit, branch, or MR and production files stay unchanged. `[TZ.md §3 FR-R-05, FR-R-12; §4 NFR-07]`
- **Bad path -- malformed model output.** Given the LLM response lacks `files` or has an invalid schema, then the step fails with a typed error; invariant: no file is written, no branch or MR exists, and step state is not marked done. `[TZ.md §3 FR-L-04, FR-R-05; §4 NFR-10, NFR-12]`
- **Bad path -- provider outage or medium effort (`An LLM proxy outage leaves the repository unchanged`).** Given the LLM connector is unavailable or returns a refusal, then the job stops retryable; invariant: no branch, commit, or MR and no budget overrun. `[TZ.md §3 FR-L-04, FR-R-06; §4 NFR-06, NFR-10]`
- **Bad path -- missing service mapping.** Given the service has no repository mapping or the mapping is stale, then the job is skipped with a recorded reason; invariant: no GitLab mutation and no job remains running. `[TZ.md §3 FR-S-03; §4 NFR-10]`
- **Bad path -- fixture marker or missing source content.** Given the prompt omits actual changed source content or sends a fixture marker, when the real-content test runs, then it fails; invariant: actual source content reaches the model and production recipes carry no markers. `[TZ.md §11 FR-RW-04]`
- **Bad path -- per-file reads or content hashing.** Given the trigger hashes file contents or the runner calls `get_file` per path instead of one batch delta, when the request-budget test runs, then it fails; invariant: Git metadata and one batch delta only. `[TZ.md §11 FR-RW-01..FR-RW-03, NFR-RW-01]`
- **Happy path -- generated candidate tests.** Given changed source, when generation runs with actual changed source content in the prompt, then typed files under `tests/` are produced, its step result is saved, and the source is left untouched. `[TZ.md §3 FR-R-01..FR-R-05, FR-L-01..FR-L-04; §6 UC-2]`

### 21.2 Verification, mutation check, publish, concurrency
- **Bad path -- generated tests fail (`Generated tests that fail on the current code are rejected`).** Given the generated tests fail on pristine `src/app.py`, then the job fails with test output; invariant: no branch, commit, or MR. `[TZ.md §3 FR-R-05; §4 NFR-07]`
- **Bad path -- tests are ineffective (`Generated tests that do not catch a broken implementation are rejected`).** Given the tests pass on pristine code and also pass on the broken copy, then the job fails with `tests_not_effective`; invariant: no branch, commit, or MR. `[TZ.md §3 FR-R-05, FR-R-13; §4 NFR-07]`
- **Bad path -- crash after MR creation (`A resumed job does not duplicate the merge request`).** Given an MR exists and the runner dies before completion, when resumed, then the existing MR is reused; invariant: one MR and no duplicate commit or action. `[TZ.md §3 FR-R-03, FR-C-06; §4 NFR-01]`
- **Bad path -- concurrent runners (`Two runners do not process the same service at once`).** Given two runners target the same service, then one owns the target and the other skips; invariant: one owner, no second branch or MR. `[TZ.md §3 FR-R-02; §4 NFR-02]`
- **Bad path -- auto-merge policy absent or check failed.** Given `auto_merge` is false or a required check fails, then the MR stays open or is not created; invariant: no merge and no code mutation. `[TZ.md §3 FR-R-05, FR-R-12; §4 NFR-07]`
- **Bad path -- duplicate commit/MR key.** Given the same commit key arrives with different content, then API returns `conflict`; invariant: existing commit/MR unchanged, no second MR or branch. `[TZ.md §3 FR-C-06; §4 NFR-01]`
- **Happy path -- tests-only MR (`Changed source produces a unit-test merge request`).** Given changed source with `auto_merge: true`, when tests pass on pristine code, fail on the broken copy, and checks pass, then one MR only under `tests/` is created and merged; invariant: source untouched, trace and cost recorded. `[TZ.md §6 UC-2; §3 FR-R-02..FR-R-14; §4 NFR-07, NFR-08]`

## Exit gate G21

Every scenario above passes on mocks in Compose and Kubernetes; P0/P1 core tests stay green; evidence with commands, results, and limits is recorded. Failure blocks task 22.
