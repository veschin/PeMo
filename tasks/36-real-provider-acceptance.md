---
id: "36"
title: "Real-provider acceptance, audit and evidence"
priority: P0
status: done
depends_on: ["G34", "G35"]
gate_out: G36
tz: ["§13 NFR-ZAI-01; §8; §11"]
scenarios: ["scenarios/uc4-llm-docs.feature", "scenarios/uc5-unit-tests.feature"]
contracts: ["docs/contracts/llm-docs.md", "docs/contracts/runner-sdk.md", "docs/contracts/shared.md"]
---

# 36 -- Real-provider acceptance, audit and evidence

## Outcome

Independent acceptance confirms the real ZAI `glm-5.3-flash` flows for
`java-fixture` docs and unit-tests: actual provider requests through
the coding endpoint, no fixture markers, no secret leakage, request budgets,
docs-only and tests-only diffs, three batch mutations per job, bad-path
coverage, and reproducible evidence. The secret is outside git in
`$PEMO_SECRET_ENV_FILE` (mode 600); `local-secret-file` is absent.

## Design (mandatory before implementation)

Acceptance checks run the workspace checks and the gated real-provider test
from a clean database, scan the working tree for the key, inspect jobs/steps/
actions in PostgreSQL, confirm the provider endpoint, and obtain an
independent review verdict. No product code changes are accepted without a
fresh check after the last edit.

## Subtasks

- [x] Run real-provider jobs and record exact command, observed jobs, steps,
      action counts, tokens, costs, diffs, and limits.
- [x] Bad-path audit: missing key (exit 2), blank key fallback, standard
      endpoint 429, timeout, verification failure, ineffectiveness, scope
      policy, and stale/duplicate paths covered by tests and observed.
- [x] Verify env file mode 600, `local-secret-file` absence, secret scan clean, and
      no key in repository/artifacts/logs.
- [x] Independent review: initial numbered `reject` (4 findings) was fixed;
      re-review returned `accept`.
- [x] Final checks after the last code edit: workspace tests, clippy,
      guard deep, and task/audit evidence.

## Scope and assumptions

Acceptance uses the real ZAI coding endpoint and the local java-fixture
snapshot in mock GitLab project `102` (no external GitLab mutation). The
selected snapshot is the DTO/test-relevant Java slice; full-repository and
full Gradle suite were not run because of sandbox memory and external Nexus
dependencies; limits are recorded explicitly. Green default workspace tests
include the real test skipped unless `PEMO_REAL_ZAI=1`.

## Exit gate G36

Independent acceptance of real-provider docs and unit-tests flows on
java-fixture with all checks, bad paths, budgets, and secret hygiene
observed.

## Verification evidence

| Command / procedure | Observed result | Limits |
|---|---|---|
| `PEMO_REAL_ZAI=1 cargo test -p pemo-runner --test signature_real_zai -- --test-threads=1 --nocapture` | `real_zai_llm_docs_and_unit_tests_on_java_fixture ... ok` (119.71s) | Real ZAI coding endpoint, local mock GitLab |
| Real docs job `e8aaad00-6237-45b1-82b3-c4e64e597084` | succeeded; 1 turn; 6438 tokens; `$0.06438`; 6 steps; `docs_check_java` exit 0; 3 actions succeeded | Selected DTO source slice |
| Real unit-tests job `b07c5a9c-8603-47e8-b6b0-821c74a5bbf4` | succeeded; 1 turn; 4122 tokens; `$0.04122`; `unit_tests_check_java` exit 0; effectiveness `effective=true`, `broken_exit_code=1`; 3 actions succeeded | `javac`+`java`, not full Gradle |
| `cargo test --workspace -- --test-threads=1` | all workspace tests pass (real test skipped by default) | PostgreSQL `pemo-pg16` |
| `cargo clippy --workspace --all-targets -- -D warnings` | clean (`clippy_rc=0`) | Workspace |
| `python3 guard.py --deep` | `summary: clean` (35 files) | Python/Rust/shell |
| Secret hygiene | `pass_txt_present=no`; `env_mode=600`; `secret_scan=clean` | Working tree |
| Spec-test check after review fix | `failing_or_ineffective_generated_tests_are_rejected_without_mutation` passes; full workspace test run passes | Restoration of reachable skipped-effectiveness marker |
| Independent reviewer `P5Reviewer` | initial `reject` findings 1-4 fixed; re-review `accept` | Read-only reviewer |
