---
id: "43"
title: "Isolated field pilot verification and comparative report"
priority: P0
status: done
depends_on: ["G42"]
gate_out: G43
tz: ["§16 NFR-PG-01, NFR-PG-03"]
scenarios: ["scenarios/p7-gradle-production.feature"]
contracts: ["docs/contracts/shared.md", "docs/contracts/unit-tests.md"]
files: ["docs/audit.md", "ledger.jsonl"]
---

# 43 -- Isolated field pilot verification and comparative report

Basis: Result card Pilot gate (`pilot_report.md` before/after verification).

## Outcome

Re-run the isolated field pilot inside a separate local pilot directory on a fresh local copy of a real multi-module Java/Gradle repository (original untouched, no remotes/pushes, `auto_merge=false`, real OpenAI-compatible provider key loaded only in RAM from local secret store) using the unmodified Wave P7 `pemo-orchestrator`, `pemo-connector`, and `pemo-runner` release binaries out of the box, proving all 3 scenarios pass without workarounds and updating the comparative pilot report outside this public repository.

## Subtasks

- [ ] Bad path: negative verification (compile error / `checkstyleMain` violation) exercises the bounded repair-loop and blocks MR creation (`0` commits, `0` MRs, `retryable=false`) when unfixable; original service repo stays untouched; secret scan reports `SECRET_LEAKS_FS=0` and `SECRET_LEAKS_PG=0`.
- [ ] Happy path: Scenario 1 (`llm-docs` on a real commit diff + domain package via GitLab API v4 with real `git diff`, `app/src/**`) passes out of the box with unmodified `pemo-runner` (`awaiting_review`, `get_file=0`, source files unchanged).
- [ ] Happy path: Scenario 2 (`unit-tests` with real `./gradlew checkstyleMain test jacocoTestReport --no-daemon` + JaCoCo coverage gain) passes out of the box with unmodified `pemo-runner` (`awaiting_review`, `get_file=0`, `0` workarounds).
- [ ] Happy path: stop all pilot processes/containers, verify zero leaks and clean original repo, and update the comparative pilot report in the external pilot workspace.

## Exit gate G43

All 3 pilot scenarios verified out of the box with unmodified Wave P7 binaries, zero leaks, and updated comparative `pilot_report.md`.

## Verification evidence

Evidence: Isolated external multi-module Java/Gradle field pilot using unmodified Wave P7 release binaries (`PEMO_GITLAB_API_MODE=v4`, `auto_merge=false`, RAM-only provider key) | Scenarios 1A/1B (`llm-docs` git diff + `app/src/**`), 2 (`unit-tests` real Gradle + JaCoCo 100% line gain), 3A/3B/3C (repair-loop self-heal, exhaustion MR block, strict `checkstyleTest` MR block) all passed out of the box; `gitlab_get_file=0`, `SECRET_LEAKS_FS=0`, `SECRET_LEAKS_PG=0` | comparative report updated in external pilot directory; original repo untouched.
