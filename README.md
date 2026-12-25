# PeMo (Perpetuum Mobile)

SDK for autonomous agent development built on Blood (`0.0.22`), Kubernetes virtualized sandboxes, and PostgreSQL 16.

## Table of Contents

- [1. Introduction to PeMo](#1-introduction-to-pemo)
- [2. Use Cases](#2-use-cases)
- [3. System Context](#3-system-context)
- [4. Connector SDK](#4-connector-sdk)
  - [4.1 Context Diagram](#41-context-diagram)
  - [4.2 Sequence Diagram](#42-sequence-diagram)
- [5. Runner SDK](#5-runner-sdk)
  - [5.1 Context Diagram](#51-context-diagram)
  - [5.2 Sequence Diagram](#52-sequence-diagram)
- [6. Runner & Connector Runtime Configuration](#6-runner--connector-runtime-configuration)

---

## 1. Introduction to PeMo

PeMo provides a deterministic, isolated runtime for autonomous software engineering agents. Solutions are composed from four primitives:

- **Orchestrator** (`pemo_orchestrator`) — owns schedules, triggers, job deduplication, target locks, leases, retries, deadlines, budgets, and Kubernetes Job lifecycles.
- **Connectors** (`pemo_connector`) — the sole boundary with external systems and credentials; handle scheduled fact synchronization, typed batch reads, and idempotent mutations.
- **Runners** (`pemo_runner`, `pemo_runner_sdk`) — execute typed recipes inside single-container virtualized Kubernetes Jobs (`Kata Containers` or `gVisor`) with durable step checkpoints.
- **Service Storage** (`PostgreSQL 16`) — single store for facts, jobs, steps, idempotency actions, audit logs, cross-connector mappings, and bounded artifacts (`<= 1 MiB` per artifact, `<= 16 MiB` per job). No file or object storage is used.

### Core Architectural Invariants

| Invariant | Enforcement |
|---|---|
| **Zero direct egress from runners** | Task pods run with read-only rootfs, non-root user, no ServiceAccount token, no external secrets, and NetworkPolicy restricting egress to Orchestrator and Connectors only. |
| **Compile-time recipe isolation** | Recipe packages declare `caps: []` in Blood `0.0.22`. Direct PostgreSQL, raw HTTP, environment secrets, or host filesystem access fail compilation (`service_wiring`). |
| **Mandatory verification before mutation** | Publishing requires a sealed verification proof (`priv proof_hash`) constructible only inside `pemo_runner_sdk` verification gates. Unverified mutations cannot compile. |
| **Single LLM proxy** | All model calls route through `connector-llm` (OpenAI-compatible API) enforcing quotas, token/cost budgets, and audit logging. |
| **Idempotency and target locking** | Every mutation carries an `X-Idempotency-Key` reconciled against `core.actions`. Only one active job runs per target key (`uq_core_jobs_active_target`). |
| **Git-native change detection and batching** | Triggers read Git commit/tree metadata (`get_source_version`, `0` per-file content reads) excluding `output_paths` for structural loop protection. Runners perform `1` batch `get_delta` read and `1` batch commit (`actions[]`), `1` MR, and `1` merge per job. |

### Workspace Modules

| Package | Role |
|---|---|
| `packages/pemo_core` | Shared typed IDs, `IdempotencyKey`, HS256 JWT claims, error envelopes, OTLP helpers, `TargetSpec` scope validation, pure-Blood gzip/tar extraction (`archive.blood`), JaCoCo/Checkstyle XML parsing & Gradle failure classifier (`jacoco.blood`) |
| `packages/pemo_orchestrator` | Control & runner HTTP API (`:9000`), PostgreSQL store, scheduler, K8s Job executor (with Java/Gradle `1Gi/2Gi` RAM profiles), read-only dashboard |
| `packages/pemo_connector` | Manifest parser & deterministic codegen, atomic sync engine, HTTP op gateway (`:8080`), GitLab API v4 & mock adapters, streaming OpenAI-compatible LLM proxy with split prompt/completion pricing |
| `packages/pemo_runner_sdk` | Pure Blood `service` contracts (`OrchestratorSvc`, `GitLabSvc`, `LlmSvc`, `VerifySvc`), sealed verification gates, step resume lookup |
| `packages/pemo_runner` | Host HTTP runtime (`ServiceHttp.Live`), ephemeral workspace execution, optional Pi JSONL RPC bridge |
| `packages/pemo_recipe_llm_docs` | Isolated `llm-docs` recipe (`caps: []`) supporting Python, Java, JS/TS, Rust, Go, and Ruby repositories |
| `packages/pemo_recipes` | Isolated recipes (`caps: []`) for unit-test generation, SVACE/Trivy Java fixes, Confluence-to-RAG, and Jira backlog |
| `packages/pemo_mocks` | Multi-host fixture mock suite (`mock-gitlab`, `mock-llm`, `mock-trivy`, `mock-svace`, `mock-jira`, `mock-confluence`, `mock-rag`) |
| `packages/pemo_e2e` | Cross-component contract and scenario verification tests |

---

## 2. Use Cases

| ID | Use Case | Priority | Input Source | Verification Gate | Output / Mutation |
|---|---|---|---|---|---|
| **UC-1** | **llm-docs** | 1 | Git source delta (`get_delta` with unified `git diff`, configurable `default_branch`, `source_paths`, `output_paths`) across Python, Java, JS/TS, Rust, Go, Ruby (including multi-module repos) | Path scope (`output_paths`, default `docs/llm/**`), portable Markdown `docs_check`, optional `scripts/check_docs.py` | Batch commit (`actions[]`), 1 MR, policy-gated `auto_merge` |
| **UC-2** | **Unit-test generator** | 2 | Changed source delta (configurable `source_paths` / `test_prefix`, e.g. `src/app.py`, `src/main/java/**`, or multi-module `app/src/main/java/**`) | Test-path scope, pristine pass (`pytest`, `javac`/`java`, or configurable argv `verify_cmd` such as `./gradlew checkstyleMain test jacocoTestReport`), JaCoCo LINE/BRANCH & Checkstyle XML checks, broken-copy mutation check (`tests_not_effective`), plus bounded repair-loop (up to `2` rounds) | Batch commit under `test_prefix`, 1 MR, policy-gated `auto_merge` |
| **UC-3** | **SVACE & Trivy for Java** | 3 | Daily scanner findings + Java repository delta | Path scope and `javac` compilation / fixture check in isolated workspace | One MR per vulnerability finding |
| **UC-4** | **Confluence to RAG** | Later | Versioned Confluence page snapshots | Version comparison (`noop` if unchanged); chunk & embed via `connector-llm` | Idempotent RAG upsert or archived-page delete (`0` LLM calls on delete/noop) |
| **UC-5** | **Jira backlog to MR** | Later | Eligible Jira issues linked via canonical mappings | Recipe verification gate before any code or issue mutation | Verified GitLab MR and idempotent Jira workflow transition |

---

## 3. System Context

All runtime modules sit behind explicit trust boundaries: the Orchestrator controls job lifecycles and launches isolated single-container Runner Pods via Kubernetes; Connectors mediate every external API call and hold all external credentials; PostgreSQL 16 stores all durable state and versioned facts.

![PeMo System Context](docs/diagrams/01-system-context.svg)

Source: [docs/diagrams/01-system-context.d2](docs/diagrams/01-system-context.d2)

| Module | Responsibility | External Access | Storage Access |
|---|---|---|---|
| **pemo-orchestrator** | Schedules, triggers, dedupe `(recipe, target, input_version)`, target locks, leases (`60s` / `15s` heartbeat), K8s Job lifecycle, read-only dashboard | `connector-gitlab` read metadata only (Control JWT) | Read/Write `core.*` |
| **Runner Pod** (`pemo-runner` + `Recipe` + optional `Pi RPC`) | Durable step execution, local verification in `emptyDir`, optional Node 22 Pi RPC subprocess | None (Connectors and Orchestrator only, Job JWT) | None (via Orchestrator API only) |
| **Connectors** (`connector-gitlab`, `connector-llm`, domain connectors) | Scheduled fact sync, versioned fact views, typed batch reads, idempotent audited mutations, OpenAI-compatible LLM proxy | Sole egress to external APIs (holds external tokens/keys) | Read/Write `facts.*`, `core.actions`, `core.connector_runs`, `core.connector_cursors` |
| **PostgreSQL 16** | Single durable store for `core.*` state, `facts.vN_*` read-only views, canonical entity links, and artifacts | None | Authoritative store |

---

## 4. Connector SDK

The Connector SDK (`packages/pemo_connector`) standardizes integration with every external system so runners never handle raw external protocols, rate limits, retries, or credentials.

### Capabilities

1. **Manifest-Driven Deterministic Codegen (`pemo_connector.gen`)**
   - Parses and validates YAML manifests (`name`, `contract_version`, `schedule`, `entities`, `operations`).
   - Rejects unknown field types, duplicate identifiers, or any `mutate` operation without `idempotent: true` (`unkeyed_mutation_forbidden`).
   - Emits byte-identical artifacts: typed Blood entity structs & runner client, PostgreSQL DDL (`facts.<connector>_<entity>` + versioned view `facts.v<ver>_<connector>_<entity>`), and JSON Schema.
2. **Atomic Fact Synchronization (`run_atomic_sync`)**
   - Executes upsert, `change_kind` classification (`new | changed | unchanged | missing`), `mark_missing`, cursor advance (`core.connector_cursors`), and run log (`core.connector_runs`) inside one PostgreSQL transaction.
   - Enforces an empty-snapshot guard: refuses to wipe active facts on an unexpected empty upstream response (`empty_snapshot_rejected`).
   - On failure before commit, PostgreSQL rolls back facts, `missing_since`, and cursor while recording a separate failed run row.
3. **Authorized Operation Gateway (`POST /v1/op/{operation}`)**
   - Validates HS256 Bearer JWT signature, expiry, `target.project_id` scope, and recipe/operation allowlist before touching upstream (`403 permission_denied` with zero external call).
   - Enforces `X-Idempotency-Key` via `core.actions`:
     - Same key + same `input_hash` (`succeeded`) -> returns stored `external_id` (`200` replay, zero upstream call).
     - Same key + different `input_hash` -> `409 idempotency_conflict`.
     - `pending` row after crash -> reconciles deterministic external resource (e.g., branch/MR lookup) before creating a new one.
   - Bounds upstream concurrency (`max 8` in-flight calls per connector) and handles `429`/`5xx` with bounded backoff and typed error envelopes (`retryable`, `retry_after_ms`).
4. **Git-Native Batch Operations & Real GitLab API v4 Adapter**
   - Exposes `get_source_version`, `get_snapshot` (`<= 4 MiB`), `get_delta`, and batch `create_commit` (`actions[]`), `create_merge_request`, and `merge_merge_request`.
   - Supports live GitLab API v4 (`PEMO_GITLAB_API_MODE=v4`): `/repository/branches/{branch}`, paginated `/repository/tree` (with 100-page overflow guard), `/repository/compare` (propagating unified `git diff` into prompts), and `/repository/archive.tar.gz` decoded in pure Blood with CRC32/ISIZE and zip-bomb checks (`0` per-file `get_file` calls).
5. **Streaming OpenAI-Compatible LLM Proxy (`connector-llm`)**
   - Uses SSE streaming (`stream: true` by default, up to `32 MiB` upstream response cap) and configurable HTTP timeouts (`PEMO_HTTP_TIMEOUT_MS`, default `180000 ms`, bounded `[5000, 600000]`) aligned across connector server and runner client.
   - Tracks split prompt/completion token pricing (`PEMO_LLM_INPUT_COST_PER_1M`, `PEMO_LLM_OUTPUT_COST_PER_1M`) with strict NaN/negative validation and per-job budget enforcement.

### 4.1 Context Diagram

![Connector SDK Context](docs/diagrams/02-connector-sdk-context.svg)

Source: [docs/diagrams/02-connector-sdk-context.d2](docs/diagrams/02-connector-sdk-context.d2)

### 4.2 Sequence Diagram

![Connector SDK Sequence](docs/diagrams/03-connector-sdk-sequence.svg)

Source: [docs/diagrams/03-connector-sdk-sequence.d2](docs/diagrams/03-connector-sdk-sequence.d2)

---

## 5. Runner SDK

The Runner SDK (`packages/pemo_runner_sdk`) and host runtime (`packages/pemo_runner`) execute recipes inside isolated single-container jobs with compile-time safety and durable step resumption.

### Capabilities

1. **Compile-Time Isolation (`caps: []`)**
   - Recipe packages declare zero ambient capabilities (`caps: []`) in Blood `0.0.22`.
   - Recipes interact exclusively through injected Blood `service` effects:
     - `OrchestratorSvc` — `get_context`, `heartbeat`, atomic `save_step`, `complete`, `fail_job`.
     - `GitLabSvc` — batch read (`get_delta`) and verification-gated publishing (`publish_verified`).
     - `LlmSvc` — structured model calls routed through `connector-llm` with budget accounting.
     - `VerifySvc` — isolated workspace materialization (`emptyDir` or fail-closed `PEMO_WORKSPACE_DIR` overlay with backup/restore) and local verification execution (`docs_check`, `pytest`, `javac`/`java`, or configurable argv-only `verify_cmd` such as `./gradlew checkstyleMain test jacocoTestReport` with JaCoCo/Checkstyle XML parsing and optional strict `checkstyleTest`).
   - Direct database, raw HTTP, secret env reads, or host filesystem access are rejected at compile time.
2. **Unbypassable Compile-Time Verification Gate**
   - Raw unverified commit, MR, or merge operations are not exposed to recipes.
   - `GitLabSvc.publish_verified` requires a sealed `VerifiedDocsPlan` (or recipe-specific verified plan) whose `priv proof_hash` field can only be constructed by `verify_*_plan(...)` after output path validation and local checks succeed.
3. **Durable Step Lifecycle, Resumption, and Bounded Repair-Loop**
   - Recipes run ordered steps (`analyze -> generate -> verify -> publish`).
   - Before each step, `find_completed_step` checks prior saved steps by `(step_name, input_hash)`: matching completed steps are reused without replaying connector/LLM/mutation calls; mismatched hashes fail fast with `409 step_input_mismatch`.
   - For `unit-tests`, compile/Checkstyle/test failures enter a **bounded repair-loop** (`max_repairs <= 2`): each repair round uses a distinct step name (`generate-r1`, `generate-r2`) with an error-salted `input_hash` and feeds classified diagnostics back to the model while bounding existing-test style references (`<= 3` files / `12 KiB`). Exhausting repairs marks the job terminal (`retryable=false`) with `0` MRs created.
   - Non-repairable verification failures, connector errors, LLM refusals, or budget breaches stop immediately and report typed failure state with zero subsequent mutations.
4. **Request Budgets, Configurable Multi-Module Targets, and Optional Pi RPC**
   - Fixed per-job budget: `1` `get_delta` (`0` per-file `get_file`), `1` `chat_completions` (+ up to `2` bounded repair calls in `unit-tests`), `1` `create_commit(actions[])`, `1` `create_merge_request`, `1` `merge_merge_request`.
   - Target jobs accept backward-compatible `TargetSpec` fields (`default_branch`, `source_paths`, `output_paths`, `test_prefix`, `verify_cmd`) validated against path traversal and shell metacharacters.
   - Recipes needing an agentic toolchain loop may invoke Pi as a local JSONL RPC subprocess (`Node 22` only in those recipe images); all Pi model requests route through `connector-llm`.

### 5.1 Context Diagram

![Runner SDK Context](docs/diagrams/04-runner-sdk-context.svg)

Source: [docs/diagrams/04-runner-sdk-context.d2](docs/diagrams/04-runner-sdk-context.d2)

### 5.2 Sequence Diagram

![Runner SDK Sequence](docs/diagrams/05-runner-sdk-sequence.svg)

Source: [docs/diagrams/05-runner-sdk-sequence.d2](docs/diagrams/05-runner-sdk-sequence.d2)

---

## 6. Runner & Connector Runtime Configuration

### TargetSpec Job Fields

Target metadata passed at job creation supports single-module defaults and multi-module Java/Gradle overrides (all paths and command tokens are validated by `validate_target_spec`):

| Field | Default | Purpose |
|---|---|---|
| `default_branch` | `main` | Base branch for delta lookup, commit creation, and MR target |
| `source_paths` | `src/` | Comma-separated source directories/globs included in `get_delta` (e.g. `app/src/main/java/**,domain/src/main/java/**`) |
| `output_paths` | `docs/llm/` | Comma-separated allowed output scope for `llm-docs` (excluded from source version hashing for loop protection) |
| `test_prefix` | `tests/` (Python) or `src/test/java/` (Java) | Allowed output prefix for `unit-tests` (e.g. `app/src/test/java/`) |
| `verify_cmd` | unset (uses built-in `pytest`/`javac`) | Optional space-separated command executed directly as argv without a shell (e.g. `./gradlew checkstyleMain test jacocoTestReport --no-daemon`) |

### Key Environment Variables

| Variable | Component | Default | Description |
|---|---|---|---|
| `PEMO_HTTP_TIMEOUT_MS` | `pemo-connector`, `pemo-runner` | `180000` | End-to-end HTTP client and connector server timeout, validated in `[5000, 600000]` ms |
| `PEMO_GITLAB_API_MODE` | `pemo-connector` | `mock` | Set to `v4` for live GitLab REST API v4 (`/branches`, `/tree`, `/compare`, `/archive.tar.gz`) |
| `PEMO_WORKSPACE_DIR` | `pemo-runner` | unset (uses ephemeral temp dir) | Optional pre-cloned local/Gradle workspace; runner applies generated files via fail-closed backup/restore overlay |
| `PEMO_VERIFY_CMD`, `PEMO_VERIFY_TIMEOUT_SEC` | `pemo-runner` | unset / `180` | Fallback verify command when `TargetSpec.verify_cmd` is empty, and verification subprocess timeout in seconds |
| `PEMO_MAX_REPAIRS` | `pemo-runner` | `2` | Maximum bounded repair rounds for `unit-tests` (`0..2`) |
| `PEMO_STRICT_CHECKSTYLE_TEST`, `PEMO_MIN_LINE_COVERAGE_PCT` | `pemo-runner` | `0` / unset | Optional strict `checkstyleTest` XML zero-error gate (`1`) and minimum JaCoCo line coverage gate |
| `PEMO_LLM_BASE_URL`, `PEMO_LLM_MODEL`, `PEMO_LLM_API_KEY` | `pemo-connector` | — | OpenAI-compatible upstream LLM endpoint, model ID, and API key (never passed to runners) |
| `PEMO_LLM_INPUT_COST_PER_1M`, `PEMO_LLM_OUTPUT_COST_PER_1M` | `pemo-connector` | DeepSeek defaults (`0.27` / `1.10`) | Split prompt/completion USD cost per 1M tokens for job budget accounting |

### Kubernetes Runner Resource Profiles

| Recipe Profile | Memory Request / Limit | Ephemeral `emptyDir` | Isolation |
|---|---|---|---|
| Default recipes (`llm-docs`, `confluence-rag`, `jira-backlog`) | `128 MiB` / `384 MiB` | `256 MiB` | `readOnlyRootFilesystem: true`, `runAsNonRoot: true`, `automountServiceAccountToken: false`, `RuntimeClass` (`gvisor`/`kata`) |
| Java / Gradle recipes (`unit-tests`, `svace-trivy-java`, or Gradle `verify_cmd`) | `1 GiB` / `2 GiB` | `2 GiB` | Same sandbox controls; sized for JVM + Gradle + JaCoCo/Checkstyle execution |
