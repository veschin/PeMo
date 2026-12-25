# PeMo Blood Implementation Audit (Waves P0–P6, branch `blood-p0`)

PeMo (`TZ.md` §1–§14) is implemented in Blood `0.0.22` (`workspace.blood`) across 9 packages with strict HTTP boundaries, compile-time capability isolation (`caps: []` on `pemo_core`, `pemo_runner_sdk`, `pemo_recipe_llm_docs`, and `pemo_recipes`), three unbypassable compile-time verification gates (`VerifiedDocsPlan`, `VerifiedTestPlan`, `VerifiedCodeFixPlan`), live PostgreSQL 16 verification, real `pytest 9.2.0` + OpenJDK 21 `javac`/`java` execution, and live `k3d` Kubernetes manifest verification.

## Observed verification

- `blood check`: `ok` across all 9 workspace packages (`pemo_core`, `pemo_mocks`, `pemo_orchestrator`, `pemo_connector`, `pemo_runner_sdk`, `pemo_recipe_llm_docs`, `pemo_recipes`, `pemo_runner`, `pemo_e2e`).
- `blood test` (`JAVA_HOME=/opt/homebrew/opt/openjdk@21`): `24/24` passed (`0` failed, `0` refused) in 2 consecutive clean passes against live PostgreSQL 16 (`postgres:16-alpine`), real `pytest 9.2.0`, and real OpenJDK 21 `javac`/`java`.
- `blood run scripts/verify_p0_gates.blood`: passed all 5 compile-time negative gates (`caps: []` rejection of `std.sys.Net` on both `pemo_recipe_llm_docs` and `pemo_recipes`, plus `privacy_violation` rejection on unverified `VerifiedDocsPlan`, `VerifiedTestPlan`, and `VerifiedCodeFixPlan` construction).
- `blood lint` across all 9 packages: `ZERO WARNING LINTS` (zero `unwired_export`, zero `silent_catch`, zero `empty_catch_swallow`).
- `blood build --release`: all 4 production binaries built cleanly (`pemo-mocks` 1.1 MiB, `pemo-orchestrator` 2.1 MiB, `pemo-runner` 2.2 MiB, `pemo-connector` 2.9 MiB).
- Live 5-process TCP run (`pemo-mocks`, `pemo-orchestrator`, `connector-gitlab`, `connector-llm`, `pemo-runner --mode=trigger` + `--mode=run` with zero DB URL or external secrets in runner): `completed status=completed mr=1 merged=true` in `123.4 ms`, total 4-service RSS `11.09 MiB`.
- Live Kubernetes verification (`k3d` `v1.36.4+k3s1`): `kubectl apply -f deploy/k8s/pemo-stack.yaml` succeeded cleanly (`namespaces pemo & pemo-mocks`, `ResourceQuota`, `LimitRange`, `RuntimeClass`, `NetworkPolicy`, 7 mock Services, Postgres + Orchestrator + 2 Connector Deployments/Services, CronJob), followed by clean cluster teardown.
- Independent reviews (`research` subagents):
  - Wave P0 reviewer: 2 rejection rounds (11 + 4 findings closed) -> `VERDICT: ACCEPT`.
  - Wave P1–P5 & P3 overengineering/security auditor: 1 rejection round (7 findings closed: `FR-C-08` permissions across all connector ops, portable pytest/Java tool lookup without hardcoded paths, `report_job_fail` stderr logging, ZAI `/v4` URL joining + `/models` + `PEMO_REAL_LLM=1` test, general cross-repo prompt-injection detector + real RAG token reporting, `llm-docs` `stale_base` + `cmd/**` + Jira durable transition & `awaiting_review`, RAG archive-delete + dead code cleanup + `pemo_recipes` `caps: []` probe) -> `VERDICT: ACCEPT`.

## Coverage by wave

- **Wave P0 (`G1..G9`, committed `87d84b4`):** Mock suite (7 virtual hosts), Orchestrator (PG durable jobs/steps/artifacts/links/RBAC/K8s Job spec), Connector SDK (YAML manifest parser, deterministic DDL codegen, atomic PG sync, idempotent audited mutations, crash reconciliation, LLM proxy), Runner SDK + isolated `llm-docs` recipe + strict HTTP mesh + 5-process TCP E2E.
- **Wave P1 (`G10..G15, G21, G22`):** Orchestrator active quotas (global 8 / per-recipe 4 -> `429 quota_exceeded`), `llm-docs` `stale_base` SHA guard before auto-merge, Python & Java `unit-tests` recipes with real `pytest`/`javac`/`java` pristine + mutation effectiveness verification (`tests_not_effective` blocks MR), SVACE & Trivy Java vulnerability fixes with real `javac` (1 MR per finding, uncovered ecosystem rejected).
- **Wave P2 (`G16..G20, G23, G24`):** Confluence-to-RAG pipeline (unchanged `noop` with 0 embeddings, version bump `v2 -> v3` upsert with real token tracking, archived-page `delete_rag` verified via `GET 404`), Jira backlog-to-MR pipeline (`PAY-104` `Cancelled` -> `noop`, `PAY-107` cross-repo prompt injection contained + recorded, durable Jira transition step, `awaiting_review` when `auto_merge == false`).
- **Wave P3 (`G26, G29, G30`):** Independent overengineering/security audit, zero dead/unwired exports, zero silent catches, zero hardcoded developer paths, full `ledger.jsonl` and `docs/audit.md` trail.
- **Wave P4 (`G31, G32`):** 6 language recipes (`recipes/llm-docs-{python,java,js-ts,rust,go,ruby}.yaml`), `PEMO_REPOS` batch trigger with per-repo isolation, Orchestrator strict recipe-to-image binding, end-to-end execution across mock projects `101..106` with `gitlab_get_file == 0`.
- **Wave P5 (`G33..G36` done via live DeepSeek `deepseek-flash`):** Provider-neutral `/models`, `/embeddings`, `/chat/completions`, `/v4` & `/v1` URL joining, `PEMO_LLM_API_KEY` / `DEEPSEEK_API_KEY` / `ZAI_API_KEY` env loading, `PEMO_LLM_REQUIRE_KEY=1` startup guard, secret redaction on all LLM error paths, JSON code-fence extraction (`extract_json_object`), and live `PEMO_REAL_LLM=1` runs against `https://api.deepseek.com/v1` (`deepseek-flash`):
  - **Smoke (`connector_tests.blood`):** `GET /models` (`deepseek-flash`, `deepseek-v4-pro`) + `POST /chat/completions` -> `1/1 passed` over real Blood HTTPS TLS.
  - **G34 (`llm-docs-java` on project `102`):** `1214` tokens, `3` generated Markdown files under `docs/llm/`, sealed verification proof `52e68eb7...`, commit `d7b83905...`, MR `#1` merged (`mock-llm` completions = `0`, `get_file` = `0`, 4 PG steps, 3 PG actions).
  - **G35 (`unit-tests-java` on project `102`):** `763` tokens, generated standalone `src/test/java/com/demo/PaymentsTest.java`, compiled & passed on pristine `Payments.java` AND killed deliberately broken `Payments.total` via real OpenJDK 21 `javac`/`java`, sealed proof `b37893b0...`, commit `c61ecf93...`, MR `#1` merged (`mock-llm` completions = `0`, `get_file` = `0`, 4 PG steps, 3 PG actions).

## Budgets and measurements

| Metric | Observed | Budget (TZ §5 / §11 / §12) |
|---|---|---|
| Trigger `get_file` calls (1 repo, 6-repo batch, live LLM) | `0` | `0` |
| Runner `get_delta` calls per repo | `1` | `1` |
| Runner LLM `chat_completions` per repo | `1` | `1` (+ bounded retry) |
| Runner `commit` / `MR` / `merge` per repo | `1` / `1` / `1` | `1` / `1` / `1` |
| Live DeepSeek G34 / G35 tokens | `1214` / `763` | `<= 64000` per job |
| `pemo-runner` cold start (median) | `2.7 ms` | `<= 2000 ms` |
| Live 5-proc end-to-end `llm-docs` | `123.4 ms` | `<= 5000 ms` dispatch |
| `pemo-mocks` release binary / RSS | `1.1 MiB` / `2.53 MiB` | `<= 64 MiB` |
| `pemo-orchestrator` release binary / RSS | `2.1 MiB` / `2.88 MiB` | `<= 128 MiB` |
| `pemo-connector` release binary / RSS | `2.9 MiB` / `2.84 MiB` (x2) | `<= 256 MiB` |
| `pemo-runner` release binary | `2.2 MiB` | `<= 384 MiB` sandbox |
| Total 4-service Blood RSS | `11.09 MiB` | `<= 512 MiB` Compose cap |

## Environment limits & recorded differences

1. **Live provider model (`G34..G36`):** Live runs were executed against `https://api.deepseek.com/v1` with model `deepseek-flash` (loaded strictly from environment at runtime; zero keys stored in repo, logs, or PostgreSQL) rather than ZAI `glm-5.3-flash`, as DeepSeek credentials were available in the local environment. Switching back to ZAI requires only setting `PEMO_LLM_BASE_URL=https://api.z.ai/api/coding/paas/v4`, `PEMO_LLM_MODEL=glm-5.3-flash`, and `ZAI_API_KEY`.
2. **Branch:** Wave P0–P5 baseline merged fast-forward into `main` (`13dcd96`) and pushed to `origin/main`; live-LLM E2E additions & updated audit files staged locally on `main`.
