---
id: "35"
title: "Real unit-tests run on java-fixture with ZAI"
priority: P0
status: done
depends_on: ["G33", "G32"]
gate_out: G35
tz: ["§13 FR-ZAI-05, FR-ZAI-06; §13 NFR-ZAI-01"]
scenarios: ["scenarios/uc5-unit-tests.feature"]
contracts: ["docs/contracts/runner-sdk.md", "docs/contracts/llm-docs.md", "docs/contracts/shared.md"]
---

# 35 -- Real unit-tests run on java-fixture

## Outcome

`recipes/unit-tests-java.yaml` reads the changed `java-fixture` Java
delta, sends actual `RdnType.java` and `FileException.java` content to real
`glm-5.3-flash`, generates executable Java test code under
`src/test/java/**`, compiles and runs it in `/workspace`, and publishes one
tests-only commit/MR/merge. The existing Python `unit-tests` recipe remains
unchanged.

## Design (mandatory before implementation)

Data flow: mock GitLab project `102` with actual source files -> one
`gitlab.get_delta` request (`RdnType.java` and `exception/**`) -> one ZAI
chat completion with source content -> generated `RdnTypeTest.java` under
`src/test/java/**` -> `javac` + `java` test execution in `/workspace` ->
one `create_commit(actions[])`, one `create_merge_request`, one
`merge_merge_request`. Budget: 1 delta, 1 LLM, 3 mutations; zero source
mutations.

The verification command compiles `RdnType.java`, `FileException.java`, and
the generated test files with `javac` and runs
`com.example.service.signature.domain.jcp.RdnTypeTest` with `java`. JUnit and
full Gradle were not used because the sandbox memory limit (384 MiB) caused
the Gradle daemon to fail to start and the project's Nexus dependencies are
external; the generated tests are still real executable assertions.

## Subtasks

- [x] Added `unit-tests-java` recipe and connector policy for dynamic
      repository targets; existing Python `unit-tests` suite stays green.
- [x] Bad path: test path scope validation and existing recipe bad-path
      suites block commits outside `src/test/java/**`.
- [x] Bad path: failing/compile-error tests map to `verification_failed`;
      malformed model output maps to `invalid_llm_output`; no mutation.
- [x] Happy path: real ZAI generated `RdnTypeTest.java`; `javac`/`java`
      verification exit 0; one tests-only commit/MR/merge; source unchanged.
- [x] Record job usage, verify output, and mutation action evidence.

## Exit gate G35

Real ZAI unit-tests generation on java-fixture passes executable Java
tests and merges tests-only changes with bad paths blocked.

## Verification evidence

| Command / procedure | Observed result | Limits |
|---|---|---|
| `PEMO_REAL_ZAI=1 cargo test -p pemo-runner --test signature_real_zai -- --test-threads=1 --nocapture` | `real_zai_llm_docs_and_unit_tests_on_java_fixture ... ok` (119.71s) | Local mock GitLab + real ZAI coding endpoint |
| PostgreSQL `core.jobs` for tests job | `unit-tests-java / succeeded / tokens=4122 / cost=0.04122` | Job `b07c5a9c-8603-47e8-b6b0-821c74a5bbf4` |
| PostgreSQL `core.job_steps` | `verify` = `unit_tests_check_java`, exit `0`, passed `true`; effectiveness `effective=true`, `broken_exit_code=1`, `broken_source=RdnType.java`; output describes `RdnTypeTest` assertions | `javac` + `java` in `/workspace` |
| PostgreSQL `core.actions` | 3 actions: `create_commit`, `create_merge_request`, `merge_merge_request`; all succeeded | One batch mutation each |
| Test assertions | generated `src/test/java/.../RdnTypeTest.java` contains `public static void main`; one merged MR; `RdnType.java` unchanged | Selected Java delta |
| Limit | Gradle daemon failed to start under 384 MiB sandbox limit; verification uses `javac`/`java` | Not a full Gradle suite |
