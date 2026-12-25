---
id: "40"
title: "Gradle, Checkstyle, and JaCoCo verifier with 2 GiB Java K8s limits"
priority: P0
status: done
depends_on: ["G38"]
gate_out: G40
tz: ["§16 FR-PG-06, FR-PG-08; §5; NFR-PG-02"]
scenarios: ["scenarios/p7-gradle-production.feature"]
contracts: ["docs/contracts/unit-tests.md", "docs/contracts/shared.md"]
files: ["packages/pemo_core/jacoco.blood", "packages/pemo_runner_sdk/waves.blood", "packages/pemo_runner/waves_runtime.blood", "packages/pemo_orchestrator/k8s_job.blood"]
---

# 40 -- Gradle, Checkstyle, and JaCoCo verifier with 2 GiB Java K8s limits

Basis: Result card MVP-3 (`pilot_report.md` gap #4).

## Outcome

`WorkspaceTestVerify` runs configured build/verification commands (e.g. `./gradlew checkstyleMain test jacocoTestReport --no-daemon`) directly via argv (no shell), supports clean overlay execution on `PEMO_WORKSPACE_DIR` (restoring files on exit), classifies compile/Checkstyle/test errors, parses `jacoco.xml` coverage counters (and optional `checkstyleTest` XML), generalizes standalone `javac`/`java` fallback without hardcoded `Payments.java`, and allocates `1Gi/2Gi` RAM in K8s Job specs for Java/Gradle recipes.

## Design (mandatory before implementation)

Data flow:
`verify_unit_tests_plan(lang, test_prefix, verify_cmd, patch, repo_files, existing)` -> `validate_test_patch` -> `TestVerifySvc.verify_tests_and_mutation` -> if `verify_cmd` non-empty: validate safe argv -> apply candidate test files cleanly to `PEMO_WORKSPACE_DIR` (or TempDir) with `defer` restore -> run process (`JAVA_HOME`, `GRADLE_USER_HOME`, timeout 180s) -> classify stderr/stdout -> parse `jacoco.xml` (and optional strict `checkstyleTest`) -> return sealed `VerifiedTestPlan`.

Request budget: `0` external network calls during verification.
Keep/fix/remove: keep sealed `VerifiedTestPlan` privacy gate and Python/Java standalone mutation tests; fix hardcoded `Payments.java`/`PaymentsTest` paths and `384Mi` Java K8s limit; remove fixture class name hardcoding from `WorkspaceTestVerify`.

## Subtasks

- [ ] Bad path: unsafe `verify_cmd` rejected (`400 unsafe_verify_cmd`); compile failure returns `422 java_compile_failed`; `checkstyleMain` failure returns `422 checkstyle_failed`; optional strict `checkstyleTest` violation returns `422 checkstyle_test_failed`; malformed `jacoco.xml` or coverage below `PEMO_MIN_LINE_COVERAGE_PCT` fails cleanly; failed verification restores overlay workspace cleanly (zero leftover broken files).
- [ ] Happy path: custom `verify_cmd` passes, `parse_jacoco_xml` accurately computes report and class-level `LINE`/`BRANCH`/`INSTRUCTION` coverage, and `build_runner_job_spec` allocates `1Gi / 2Gi` RAM for `unit-tests-java` / `svace-trivy-java` / `jira-backlog` while keeping `128Mi / 384Mi` for lightweight recipes.

## Exit gate G40

All bad-path and happy-path verifier, JaCoCo parser, Checkstyle XML, workspace cleanup, and K8s 2Gi RAM spec tests pass cleanly.

## Verification evidence

Evidence: `blood check && blood test` (`pemo_core` JaCoCo/Checkstyle XML & line-scoped Gradle classifier + `pemo_orchestrator` 2Gi Java K8s spec + `pemo_runner` custom `verify_cmd` & fail-closed overlay restore tests) | `37/37 passed`, `1Gi/2Gi` K8s spec validated, overlay restored verbatim on failure | verified offline and with real `./gradlew checkstyleMain test jacocoTestReport --no-daemon`.
