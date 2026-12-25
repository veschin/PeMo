# PeMo Blood Implementation Audit (Waves P0–P6 + Full TZ Closure, branch `main`)

PeMo (`TZ.md` §1–§14) is implemented in Blood `0.0.22` (`workspace.blood`) across 9 packages with strict HTTP boundaries, compile-time capability isolation (`caps: []` on `pemo_core`, `pemo_runner_sdk`, `pemo_recipe_llm_docs`, and `pemo_recipes`), three unbypassable compile-time verification gates (`VerifiedDocsPlan`, `VerifiedTestPlan`, `VerifiedCodeFixPlan`), real Kubernetes `batch/v1` Job execution over in-cluster HTTPS (`FR-O-02/06/08`), 10 native Linux Docker images (4 services + 6 language runners), OTLP/HTTP JSON trace/metric export + read-only control-JWT dashboard (`FR-O-07/FR-R-14/NFR-08`), background scheduler + PostgreSQL TTL retention (`FR-O-01/FR-C-01/NFR-09`), `connector-llm` streaming/tool-calling/image input (`FR-L-02`), and optional Pi JSON-RPC subprocess (`FR-R-11`).

## Observed verification

- `blood check`: `ok` across all 9 workspace packages (`pemo_core`, `pemo_mocks`, `pemo_orchestrator`, `pemo_connector`, `pemo_runner_sdk`, `pemo_recipe_llm_docs`, `pemo_recipes`, `pemo_runner`, `pemo_e2e`).
- `blood test` (`JAVA_HOME=/opt/homebrew/opt/openjdk@21`): `28/28` passed (`0` failed, `0` skipped, `0` refused) in **2 consecutive clean passes** against live PostgreSQL 16 (`postgres:16-alpine`), real `pytest 9.2.0`, real OpenJDK 21 `javac`/`java`, and real Pi JSON-RPC subprocess probes (plus standalone K8s per-recipe quota proof `q_dispatched == 4`).
- `blood run scripts/verify_p0_gates.blood`: passed all 5 compile-time negative gates (`caps: []` rejection of `std.sys.Net` on `pemo_recipe_llm_docs` and `pemo_recipes`, plus `privacy_violation` rejection on unverified `VerifiedDocsPlan`, `VerifiedTestPlan`, and `VerifiedCodeFixPlan` construction) in both clean passes.
- `blood lint` across all 9 packages: `0 WARNINGS` (`0` errors, zero `unwired_export`, zero `silent_catch`, zero `empty_catch_swallow`) in both clean passes.
- **Linux Docker images (`deploy/images/Dockerfile.blood`, `--opt z --lto thin` + `strip --strip-all`, arm64, UID 10001):** all 10 images built cleanly:
  - 3 core services (`FROM scratch` + minimal glibc/DNS/CA rootfs, zero shell/apt): `pemo/mocks:dev` (**4.83 MB**), `pemo/orchestrator:dev` (**6.70 MB**), `pemo/connector:dev` (**7.25 MB**) — **18.8 MB total** (vs `~315 MiB` in Rust archive).
  - 3 builtin-verified language runners (`FROM scratch`): `pemo/runner-llm-docs-rust:dev` (**6.49 MB**), `pemo/runner-llm-docs-go:dev` (**6.49 MB**), `pemo/runner-llm-docs-ruby:dev` (**6.49 MB**).
  - 4 toolchain runners (`ubuntu:24.04`): `pemo/runner-llm-docs:dev` (173 MB, `python3-minimal`), `pemo/runner-llm-docs-python:dev` (211 MB, `pytest`), `pemo/runner-llm-docs-js-ts:dev` (418 MB, Node 22.21.1 isolated here only), `pemo/runner-llm-docs-java:dev` (614 MB, OpenJDK 21).
- **Live `docker-compose` E2E (`deploy/compose/docker-compose.yml`):** all 4 services + PostgreSQL 16 + batch trigger + all 6 dedicated language runner containers (`--read-only`, `--tmpfs /workspace:rw,size=64m,uid=10001,gid=10001`, `--network pemo-slim_pemo-internal` internal network, zero DB URL or external secrets):
  - All 6 repos (`101..106`) completed (`status=completed mr=1 merged=true`), including all 3 `6.49 MB` `FROM scratch` runners (`rust`, `go`, `ruby`).
  - Exact `NFR-RW-01` counts: `gitlab_source_version=6`, `gitlab_get_file=0`, `gitlab_delta=6`, `llm_completions=6`, `gitlab_commits=6`, `gitlab_mrs=6`, `gitlab_merges=6`.
  - Live `docker stats --no-stream`: `mocks` `488 KiB`, `orchestrator` `764 KiB`, `connector-gitlab` `672 KiB`, `connector-llm` `632 KiB` (**2.55 MiB total for all 4 Blood services**), `postgres` `23.31 MiB` — total stack **25.9 MiB / 512 MiB** Compose cap.
- **Live `k3d` Kubernetes E2E (`k3d` `v1.36.4+k3s1`, `deploy/k8s/pemo-stack.yaml`):**
  - `6.70 MB` `FROM scratch` Orchestrator (`PEMO_EXECUTOR=k8s`, least-privilege `pemo-orchestrator` ServiceAccount + CA PEM `K8sCaRoots` over `https://kubernetes.default.svc:443`) automatically spawned real `batch/v1` Jobs and runner Pods (`python`, `java`, and `6.49 MB` `rust`).
  - Observed latency: `dispatch_ms=396 ms` (budget `<= 5000 ms`), total 2-pod E2E `3373 ms`.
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
| Live `k3d` K8s Job dispatch latency (`FROM scratch` orch) | `396 ms` | `<= 5000 ms` |
| Live `k3d` 2-pod total E2E (`python` + `rust` 6.49 MB) | `3373 ms` | `<= 900000 ms` deadline |
| Core service images (`mocks` / `orch` / `connector`) | `4.83` / `6.70` / `7.25 MB` | minimal (`FROM scratch`) |
| Builtin runner images (`rust` / `go` / `ruby`) | `6.49 MB` each | minimal (`FROM scratch`) |
| Live Compose total stack RAM (4 services + PG 16) | `25.9 MiB` (`2.55 MiB` svcs) | `<= 512 MiB` Compose cap |
| Live Compose `mocks` / `orch` / `connector` RAM | `0.48` / `0.75` / `0.62–0.66 MiB` | `<= 64` / `128` / `256 MiB` |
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

## Wave P7 -- Production Java/Gradle readiness (`TZ.md` §16, Tasks 37–43)

- **Scope:** HTTP timeouts (`180 s` default, `[5000, 600000]` validated, matching connector server `http.Config` + `32 MiB` SSE buffer) and default SSE streaming (`FR-PG-01`); split prompt/completion token billing with NaN/negative validation (`FR-PG-02`); stale `error_code`/`error_message`/`retryable` cleanup on `complete_job` (`FR-PG-03`); configurable `TargetSpec` multi-module `source_paths`, `output_paths`, `test_prefix`, `default_branch`, and shell-safe `verify_cmd` (`FR-PG-04`); standard GitLab API v4 adapter (`PEMO_GITLAB_API_MODE=v4`, `/branches`, paginated `/tree` with 100-page overflow guard, `/compare` real unified `git diff`, `/archive.tar.gz` pure Blood RFC 1952 gzip CRC32/ISIZE + USTAR/PAX/GNU-LongLink tar extraction, nullable-safe live GitLab commit/MR/merge decoding, `gitlab_get_file=0`; `FR-PG-05`); real Gradle/Checkstyle/JaCoCo verifier with line-scoped failure classification, fail-closed `PEMO_WORKSPACE_DIR` overlay backup/restore, `jacoco.xml` & strict `checkstyleTest` XML parsers, and `1Gi/2Gi` RAM K8s Job specs for Java/Gradle recipes (`FR-PG-06`, `FR-PG-08`); bounded in-job repair loop (`max_repairs <= 2`, error-salted `input_hash`, crash-resume without replaying broken round 0 or `409` mismatch, bounded existing-test style context `<= 3 files / 12 KiB`, `retryable=false` & `0` MRs on exhaustion; `FR-PG-07`).
- **Observed verification (2 consecutive clean passes after final edit):**
  - `blood check`: `ok` across all 9 packages.
  - `blood test`: `37/37 passed` (`0` failed, `0` skipped, `0` refused) in both clean passes (9 new Wave P7 bad-path/happy-path test suites on live PG 16 + OpenJDK 21 + pytest).
  - `blood run scripts/verify_p0_gates.blood`: `ok` (5/5 compile-time `caps: []` and sealed verification gates rejected at compile time).
  - `blood lint`: `0` warnings (`LINT_WARNINGS=0`).
  - Private-data & secret leak scan across public PeMo: `PRIVATE_LEAKS=0`.
  - Release binaries built: `pemo-mocks` (`1.3M`), `pemo-orchestrator` (`2.5M`), `pemo-connector` (`3.1M`), `pemo-runner` (`2.4M`).
- **Independent Wave P7 Auditor (`research` subagent):** 2 rejection rounds (catching 5 blocking findings + 5 non-blocking notes: line-scoped Gradle failure classification, live GitLab v4 nullable commit/MR/merge decoding, repair-loop truncated-error resume hash parity, fail-closed overlay backup, `/tree` pagination overflow guard, gzip CRC32/ISIZE, self-closing Checkstyle XML, NaN pricing, `&`/`\t` verify_cmd) -> all fixed, covered by tests -> `VERDICT: ACCEPT`.
- **Isolated external Java/Gradle field pilot (`T43`):** unmodified Wave P7 binaries (`PEMO_GITLAB_API_MODE=v4`, `auto_merge=false`, RAM-only DeepSeek key) passed all 3 scenarios out of the box (git-diff `llm-docs` `9.29s`/`$0.00358`, multi-module `app/src/**` `llm-docs` `18.85s`/`$0.01066`, real Gradle `unit-tests` `109.38s`/`$0.04040` with JaCoCo line coverage gain to `100%`, live compile self-heal on round 1 `33.77s`, exhaustion MR block `3/3` distinct hashes, strict `checkstyleTest` MR block, `gitlab_get_file=0`, `SECRET_LEAKS_FS=0`, `SECRET_LEAKS_PG=0`).
