---
id: "35"
title: "Real unit-tests run on the Java fixture repository with ZAI"
priority: P0
status: pending
depends_on: ["G32", "G33"]
gate_out: G35
tz: ["§13 FR-ZAI-05, FR-ZAI-06; §13 NFR-ZAI-01"]
scenarios: ["scenarios/uc5-unit-tests.feature"]
contracts: ["docs/contracts/runner-sdk.md", "docs/contracts/llm-docs.md", "docs/contracts/shared.md"]
---

# 35 -- Real unit-tests run on the Java fixture repository

## Outcome

`recipes/unit-tests-java.yaml` reads the changed Java fixture delta (mock
GitLab project `102`, `tests/fixtures/java-fix/`), sends actual Java source
content to the configured provider (`glm-5.3-flash` when
`PEMO_REAL_LLM=1`), generates executable Java tests under `src/test/java/**`,
compiles and runs them in `/workspace`, and publishes one tests-only
commit/MR/merge. The Python `unit-tests` recipe remains unchanged.

## Design (mandatory before implementation)

Data flow: mock GitLab project `102` (`tests/fixtures/java-fix/` source) ->
one `gitlab.get_delta(source paths, exclude src/test/java/**, existing
src/test/java/**)` request -> one provider chat completion with actual source
content -> generated test under `src/test/java/**` -> `javac` + `java`
execution in `/workspace` -> one `create_commit(actions[])`, one
`create_merge_request`, one `merge_merge_request`. Budget: 1 delta, 1 LLM,
3 mutations; zero source mutations.

The verification command compiles the fixture Java source and generated test
files with `javac` and runs the generated test entry point with `java`, fitting
the 384 MiB sandbox limit. A Gradle daemon is not used; full Gradle is outside
the fixture verification scope and recorded as a limit.

## Subtasks

- [ ] Add the `unit-tests-java` recipe and connector policy for dynamic
      repository targets; existing Python `unit-tests` suite stays green.
- [ ] Bad path: test path scope validation blocks commits outside
      `src/test/java/**`; no source file changes.
- [ ] Bad path: failing or compile-error tests map to `verification_failed`;
      malformed model output maps to `invalid_llm_output`; provider outage
      stays retryable; no mutation on any failure.
- [ ] Happy path: configured provider generates a test under
      `src/test/java/**`; `javac`/`java` verification exits 0; one tests-only
      commit/MR/merge; source unchanged; no fixture marker; live test gated by
      `PEMO_REAL_LLM=1`.
- [ ] Record job usage, verify output, mutation action evidence, and
      environment limits.

## Exit gate G35

A real-provider `glm-5.3-flash` unit-tests run on the Java fixture repository
passes executable Java tests and merges tests-only changes with bad paths
blocked; offline mock-provider tests pass.
