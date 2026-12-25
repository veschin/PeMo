# PeMo Blood Implementation Audit (Waves P0–P6 + Full TZ Closure, branch `main`)

PeMo (`TZ.md` §1–§14) is implemented in Blood `0.0.22` (`workspace.blood`) across 9 packages with strict HTTP boundaries, compile-time capability isolation (`caps: []` on `pemo_core`, `pemo_runner_sdk`, `pemo_recipe_llm_docs`, and `pemo_recipes`), three unbypassable compile-time verification gates (`VerifiedDocsPlan`, `VerifiedTestPlan`, `VerifiedCodeFixPlan`), real Kubernetes `batch/v1` Job execution over in-cluster HTTPS (`FR-O-02/06/08`), 10 native Linux Docker images (4 services + 6 language runners), OTLP/HTTP JSON trace/metric export + read-only control-JWT dashboard (`FR-O-07/FR-R-14/NFR-08`), background scheduler + PostgreSQL TTL retention (`FR-O-01/FR-C-01/NFR-09`), `connector-llm` streaming/tool-calling/image input (`FR-L-02`), and optional Pi JSON-RPC subprocess (`FR-R-11`).

## Observed verification

- `blood check`: `ok` across all 9 workspace packages (`pemo_core`, `pemo_mocks`, `pemo_orchestrator`, `pemo_connector`, `pemo_runner_sdk`, `pemo_recipe_llm_docs`, `pemo_recipes`, `pemo_runner`, `pemo_e2e`).
- `blood test` (`JAVA_HOME=/opt/homebrew/opt/openjdk@21`): `28/28` passed (`0` failed, `0` skipped, `0` refused) in **2 consecutive clean passes** against live PostgreSQL 16 (`postgres:16-alpine`), real `pytest 9.2.0`, real OpenJDK 21 `javac`/`java`, and real Pi JSON-RPC subprocess probes (plus standalone K8s per-recipe quota proof `q_dispatched == 4`).
- `blood run scripts/verify_p0_gates.blood`: passed all 5 compile-time negative gates (`caps: []` rejection of `std.sys.Net` on `pemo_recipe_llm_docs` and `pemo_recipes`, plus `privacy_violation` rejection on unverified `VerifiedDocsPlan`, `VerifiedTestPlan`, and `VerifiedCodeFixPlan` construction) in both clean passes.
- `blood lint` across all 9 packages: `0 WARNINGS` (`0` errors, zero `unwired_export`, zero `silent_catch`, zero `empty_catch_swallow`) in both clean passes.
- **Linux Docker images (`deploy/images/Dockerfile.blood`, Ubuntu 24.04 / Clang 18 / arm64, UID 10001):** all 10 images built cleanly:
  - 4 services: `pemo/mocks:dev` (146 MB), `pemo/orchestrator:dev` (148 MB), `pemo/connector:dev` (149 MB), `pemo/runner-llm-docs:dev` (206 MB).
  - 6 language runners: `pemo/runner-llm-docs-python:dev` (211 MB), `pemo/runner-llm-docs-ruby:dev` (256 MB), `pemo/runner-llm-docs-js-ts:dev` (477 MB, Node 22.21.1 isolated here only), `pemo/runner-llm-docs-go:dev` (534 MB), `pemo/runner-llm-docs-java:dev` (670 MB, OpenJDK 21), `pemo/runner-llm-docs-rust:dev` (1.05 GB).
- **Live `docker-compose` E2E (`deploy/compose/docker-compose.yml`):** all 4 services + PostgreSQL 16 + batch trigger + all 6 dedicated language runner containers (`--read-only`, `--tmpfs /workspace:rw,size=64m,uid=10001,gid=10001`, `--network pemo-live_pemo-internal` internal network, zero DB URL or external secrets):
  - All 6 repos (`101..106`) completed (`status=completed mr=1 merged=true`, `178–259 ms` per container).
  - Exact `NFR-RW-01` counts: `gitlab_source_version=6`, `gitlab_get_file=0`, `gitlab_delta=6`, `llm_completions=6`, `gitlab_commits=6`, `gitlab_mrs=6`, `gitlab_merges=6`.
  - Live `docker stats --no-stream`: `mocks` `500 KiB`, `orchestrator` `784 KiB`, `connector-gitlab` `1.28 MiB`, `connector-llm` `2.82 MiB`, `postgres` `23.36 MiB` — total stack `28.7 MiB / 512 MiB` Compose cap.
- **Live `k3d` Kubernetes E2E (`k3d` `v1.36.4+k3s1`, `deploy/k8s/pemo-stack.yaml`):**
  - Orchestrator's real K8s Job Executor (`PEMO_EXECUTOR=k8s`, least-privilege `pemo-orchestrator` ServiceAccount + CA PEM `K8sCaRoots` over `https://kubernetes.default.svc:443`) automatically spawned real `batch/v1` Jobs (`pemo-job-a9c380f6-a1`, `pemo-job-e6ddcf5a-a1`) and runner Pods (`pemo/runner-llm-docs-python:dev`, `pemo/runner-llm-docs-java:dev`).
  - Observed latency: `dispatch_ms=409 ms` (budget `<= 5000 ms`), total 2-pod E2E `3285 ms`.
  - Verified live K8s Job & Pod specs: `runtimeClassName=pemo-sandbox`, `automountServiceAccountToken=false`, `containers=1`, `runAsNonRoot=true`, `readOnlyRootFilesystem=true`, `allowPrivilegeEscalation=false`, `capabilities.drop=["ALL"]`, `ttlSecondsAfterFinished=600`, writable `emptyDir /workspace` (`fsGroup=10001`), zero `PEMO_DATABASE_URL`/`PEMO_LLM_API_KEY`/`PEMO_GITLAB_TOKEN`.
  - Verified live traces (`status=completed`, `4` steps, `3` actions per job), exact mock metrics (`gitlab_get_file=0`, `gitlab_delta=2`, `gitlab_mrs=2`, `gitlab_merges=2`), hardened read-only dashboard (`401` unauth, `200` control JWT, `405` POST), and `POST /v1/jobs/{id}/cancel` deleting the K8s Job via `DELETE ?propagationPolicy=Background`, followed by clean cluster teardown.
- **Secret-leak verification:** full `git log --all -S` across entire history (exact 35-char key + 12-char prefix/suffix) = `0` hits; full working copy (`8530` files) = `0` hits; live PostgreSQL scan across all `10` tables (`327` rows in `core.*`, `facts.*`, `public.*`) = `0` leaked keys.
- **Independent reviews (`research` subagents):**
  - Wave P0 reviewer (2 rejection rounds -> `VERDICT: ACCEPT`).
  - Wave P1–P5 & P3 overengineering/security auditor (1 rejection round -> `VERDICT: ACCEPT`).
  - Full TZ closure auditor (2 rejection rounds: 8 initial security/correctness findings + 1 per-recipe double-count regression fixed and verified: default control-JWT dashboard auth, `validate_llm_tools` JSON-injection & OOM index guard, attempt-suffixed K8s Job names + `pod_name` reconcile/delete + exact global/per-recipe/same-target quotas, strict SSE `[DONE]` & `"error": null` handling, canonical `trace_id` & `pemo.cost_usd` across orchestrator and all 5 runner modes, `scheduler`/`batch` `target.key` parity, Pi RPC `TMPDIR=/workspace` sandbox env) -> `VERDICT: ACCEPT`.

## Coverage by wave

- **Wave P0 (`G1..G9`, `87d84b4`):** Mock suite (7 virtual hosts), Orchestrator (PG durable jobs/steps/artifacts/links/RBAC/K8s Job spec), Connector SDK (YAML manifest parser, deterministic DDL codegen, atomic PG sync, idempotent audited mutations, crash reconciliation, LLM proxy), Runner SDK + isolated `llm-docs` recipe + strict HTTP mesh + 5-process TCP E2E.
- **Wave P1 (`G10..G15, G21, G22`):** Orchestrator quotas (global 8 / per-recipe 4 -> `429`), `llm-docs` `stale_base` SHA guard, Python & Java `unit-tests` with real `pytest`/`javac`/`java` pristine + mutation checks, SVACE & Trivy Java vulnerability fixes with real `javac`.
- **Wave P2 (`G16..G20, G23, G24`):** Confluence-to-RAG pipeline (`noop`, `v2 -> v3` upsert with real tokens, archived `delete_rag`), Jira backlog-to-MR (`Cancelled` -> `noop`, cross-repo prompt injection contained, durable transition, `awaiting_review`).
- **Wave P3 (`G26, G29, G30`):** Independent overengineering/security audit, zero dead/unwired exports, zero silent catches, full `ledger.jsonl` and `docs/audit.md` trail.
- **Wave P4 (`G31, G32`):** 6 language recipes (`recipes/llm-docs-{python,java,js-ts,rust,go,ruby}.yaml`), 6 Linux Docker language runner images, `PEMO_REPOS` batch trigger, strict recipe-to-image binding, live Compose E2E across `101..106` with `gitlab_get_file == 0`.
- **Wave P5 (`G33..G36`):** Provider-neutral `/models`, `/embeddings`, `/chat/completions`, `/v4` & `/v1` URL joining, `PEMO_LLM_API_KEY`/`DEEPSEEK_API_KEY`/`ZAI_API_KEY` env loading, `PEMO_LLM_REQUIRE_KEY=1` startup guard, secret redaction, JSON fence extraction, and live `PEMO_REAL_LLM=1` runs recorded at `7dc67ea` against `https://api.deepseek.com/v1` (`deepseek-flash`: smoke 1/1, G34 `1214` tokens / 3 docs files / MR #1 merged, G35 `763` tokens / `PaymentsTest.java` pristine+mutant verified / MR #1 merged, `mock-llm=0`, `get_file=0`).
- **Full TZ Closure (post-`7dc67ea`):** Real K8s API Job executor (`FR-O-02/06/08`), 10 Linux Docker images + live Compose & live `k3d` Pods, OTLP/HTTP JSON traces & metrics + control-JWT read-only dashboard (`FR-O-07/FR-R-14/NFR-08`), background scheduler + connector scheduled sync + PG TTL retention (`FR-O-01/FR-C-01/NFR-09`), `connector-llm` streaming SSE / tool-calling / multimodal image input / structured output (`FR-L-02`), and optional scrubbed-env Pi JSON-RPC subprocess (`FR-R-11`).

## Budgets and measurements

| Metric | Observed | Budget (TZ §5 / §11 / §12) |
|---|---|---|
| Trigger `get_file` calls (Compose 6-repo batch, k3d, live LLM) | `0` | `0` |
| Runner `get_delta` calls per repo | `1` | `1` |
| Runner LLM `chat_completions` per repo | `1` | `1` (+ bounded retry) |
| Runner `commit` / `MR` / `merge` per repo | `1` / `1` / `1` | `1` / `1` / `1` |
| Live `k3d` K8s Job dispatch latency | `409 ms` | `<= 5000 ms` |
| Live `k3d` 2-pod total E2E (`python` + `java`) | `3285 ms` | `<= 900000 ms` deadline |
| Live Compose language runner duration (6 images) | `178–259 ms` | `<= 2000 ms` cold start |
| Live Compose total stack RAM (4 services + PG 16) | `28.7 MiB` | `<= 512 MiB` Compose cap |
| Live Compose `orchestrator` / `mocks` / `connector` RAM | `0.78` / `0.50` / `1.28–2.82 MiB` | `<= 128` / `64` / `256 MiB` |
| Live DeepSeek G34 / G35 tokens (`84e8b04`; prior `7dc67ea`: `1214` / `763`) | `876` / `1292` (`3.06 s` / `4.13 s`) | `<= 40000` job / `<= 64000` TZ |
| Live DeepSeek `FR-L-02` SSE & tool-calling via `connector-llm` (`84e8b04`) | `78–394` tok (`677–966 ms`, `0` leaks) | `<= 4096` req budget / `0` leaks |

## Owner-approved environment decisions (recorded in `TZ.md` §15)

1. **Active live LLM provider (`FR-ZAI-01`):** Owner officially approved DeepSeek (`https://api.deepseek.com/v1`, `deepseek-flash`) as the active real provider alongside ZAI (`glm-5.3-flash`). Verified fresh post-`84e8b04` live `PEMO_REAL_LLM=1` run via `python3 -B scripts/run_real_llm.py` (reads `deepseek` key dynamically into child process memory from `~/.omp/agent/agent.db`, zero keys in git/PG/logs):
   - Smoke (`/models` + `/chat/completions`): `1/1 passed` (`deepseek-flash`, `deepseek-v4-pro`).
   - `G34 llm-docs-java` (`job-27fe74ac709046af`): `completed` (`3.058 s`), `876` tokens (`$0.00876`, `turns=1`), `3` generated files (`docs/llm/overview.md`, `docs/llm/payments.md`, `docs/llm/build.md`), branch `pemo/llm-docs-java-33e919d3`, commit `9d812d1aa149606e52af07a1d40cd2b62ea682a9`, `4` PG steps, `3` PG actions, MR `#1` merged (`NFR-RW-01`: `gitlab_get_file=0`, `gitlab_delta=1`, `gitlab_commits=1`, `gitlab_mrs=1`, `gitlab_merges=1`, `mock-llm=0`).
   - `G35 unit-tests-java` (`job-f27b1a6e599f7dc1`): `completed` (`4.129 s`), `1292` tokens (`$0.01292`, `turns=1`), `1` generated file (`src/test/java/com/demo/PaymentsTest.java`), real OpenJDK 21 `javac`/`java` pristine + mutation check passed, branch `pemo/unit-tests-java-4a7217c1`, commit `e9a5745f8e6444df28d1dd0c0426f121317ea826`, `4` PG steps, `3` PG actions, MR `#1` merged (`NFR-RW-01`: `gitlab_get_file=0`, `gitlab_delta=1`, `gitlab_commits=1`, `gitlab_mrs=1`, `gitlab_merges=1`, `mock-llm=0`).
   - Live `connector-llm` `FR-L-02` (`pemo-connector` `mode=llm`, `PEMO_LLM_REQUIRE_KEY=1`, HS256 JWT):
     - Streaming SSE (`stream: true` -> JSON): `streamed=true`, `141` tokens (`51` prompt + `90` completion, `$0.00141`, `966 ms`, `86 B` content).
     - Streaming SSE relay (`stream: true`, `Accept: text/event-stream`): `text/event-stream`, `343 B`, `data: [DONE]`, `78` tokens (`40` prompt + `38` completion, `828 ms`).
     - Tool-calling JSON (`get_payments_sum`, `tool_choice=auto`): `1` call (`service=payments-api`, `currency=USD`), `394` tokens (`330` prompt + `64` completion, `$0.00394`, `693 ms`).
     - Tool-calling streaming SSE (`stream: true` + `tools`): `streamed=true`, `1` call (`service=payments-api`, `currency=EUR`), `388` tokens (`330` prompt + `58` completion, `$0.00388`, `677 ms`); `Accept: text/event-stream` relay returned `366 B` (`tool_calls` + `data: [DONE]`, `923 ms`).
   - Exact-key secret-leak scan across entire git history (`git log --all -S`), full working copy (`8530` files), and all `10` PostgreSQL tables (`327` rows in `core.*`, `facts.*`, `public.*`): `0` leaks.
2. **Local `k3d` RuntimeClass handler (`FR-O-02`, §5):** Owner officially approved recreating `RuntimeClass/pemo-sandbox` with `handler: runc` during local macOS `k3d` acceptance (no Kata/gVisor hypervisor), while `deploy/k8s/pemo-stack.yaml` keeps `handler: kata` for production and every runner Pod enforces `runtimeClassName: pemo-sandbox` and full security hardening.
