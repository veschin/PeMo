# pemo (perpetuum mobile) — Technical Specification

High-level clean copy.

## 1. Purpose and scope

pemo (perpetuum mobile) is an SDK for autonomous agent development. Solutions are built from an orchestrator, connectors, runners, and PostgreSQL service storage.

External systems are reachable only through connectors. All LLM calls go through the LLM proxy connector.

Priority: llm-docs, unit-test generator, SVACE and Trivy for Java. Next: Confluence to RAG, Jira backlog, other stacks.

## 2. Architecture

| Element | Responsibility |
|---|---|
| Orchestrator | Separate module. Schedules, events, job queue, dedupe, target locks, leases, retries, deadlines, budgets, Kubernetes Job lifecycle. Runs one pod with one runner container per task. Exposes a typed job and step API to the SDK. |
| Connector | One per external system. Scheduled sync, versioned fact contract, typed read and mutation operations for runners. Sole external access. |
| LLM connector | Proxy to the configured LLM provider: OpenAI-compatible API, model from configuration. Quotas, budgets, audit, Pi support. |
| Runner | One container per task. Rust runtime and recipe stack. Executes durable steps through the orchestrator API. Calls connectors. Pi runs as an RPC subprocess only when a recipe needs it. |
| Service storage | PostgreSQL only: facts, jobs, steps, actions, audit, mappings, artifacts. |

- One connector serves many runners.
- Batch fact reads come from versioned views; live reads and mutations go through the connector.
- Runner task containers run in a virtualized runtime: Kata Containers with Firecracker or Cloud Hypervisor, or gVisor.
- No file or object storage.
- `pi-durable` is not used.

## 3. Functional requirements

### Orchestrator

- FR-O-01. Accepts schedules, fact events, and manual triggers. Creates a job with a unique key `(recipe, target, input_version)`.
- FR-O-02. Runs one Kubernetes Job per task: one pod, one runner container, image, `runtimeClassName`, resource limits, TTL. No ServiceAccount token.
- FR-O-03. Owns job and step state. Lease with heartbeat. Retries, deadlines, cancellation. A new attempt resumes from saved step state.
- FR-O-04. Locks a target key for the job duration. Concurrent work on the same target is rejected or queued.
- FR-O-05. Exposes a typed job and step API to the runner SDK. The runner does not write service tables directly.
- FR-O-06. Has Kubernetes and local executors with identical behavior.
- FR-O-07. Passes time, token, and cost budgets to the job; receives OTel traces and job events.
- FR-O-08. Cleans finished Jobs and pods by TTL; no orphan resources remain.

### Connector

- FR-C-01. Syncs external data through its API on schedule.
- FR-C-02. Exposes a versioned contract: entities, stable keys, versions, new/changed/missing changes.
- FR-C-03. Writes facts atomically. On failure facts, cursor, and `missing` stay unchanged.
- FR-C-04. Keeps a run log: time, status, counters, error.
- FR-C-05. Exposes typed read and mutation operations to runners. It is the only module with external access.
- FR-C-06. A mutation requires an idempotency key. A repeat returns the previous external ID. A different input with the same key returns `conflict`.
- FR-C-07. Reconciles the key with external state on retry and looks up a deterministic external object before creating it.
- FR-C-08. Enforces runner permission by target and operation; records an audit trail for mutations.
- FR-C-09. Returns typed errors with a retry flag and delay. Serves multiple runners within external limits: queue, backoff, priorities.

### LLM connector

- FR-L-01. Is the only path to the configured LLM provider.
- FR-L-02. Supports tools, streaming, `reasoning_content`, image input, and structured output.
- FR-L-03. Enforces quotas and job budget; records tokens and cost.
- FR-L-04. Returns a typed error. A step does not continue after a refusal.

### Runner

- FR-R-01. The job container receives the job id and reads job context and step state from the orchestrator.
- FR-R-02. Executes a recipe as ordered steps: facts, connector, LLM, toolchain or Pi, verification, mutation.
- FR-R-03. Saves step result atomically through the orchestrator. A completed step with the same input is not replayed.
- FR-R-04. Mutates only after a successful verification and only through a connector with an idempotency key.
- FR-R-05. Stops on a verification or connector error; records the reason and retry flag.
- FR-R-06. Controls the LLM within iteration, token, cost, and time budgets; stops and escalates on breach.
- FR-R-07. Untrusted content cannot change the target, permissions, or mutation scope.
- FR-R-08. Processes only new and changed data. Unchanged data produces a no-op.
- FR-R-09. Loop protection: an automated mutation does not trigger a new run of the same recipe.
- FR-R-10. The container runs with a read-only rootfs, non-root user, writable `emptyDir` workspace, resource limits, no direct external network, and no external secrets. RuntimeClass is virtualized.
- FR-R-11. Pi runs as an RPC subprocess only in recipe images that need it; model calls go through the LLM connector.
- FR-R-12. Automatic merge is allowed only for an `auto_merge` recipe after successful checks; otherwise a human approves.
- FR-R-13. A recipe without a verification step before mutation is rejected at build time.
- FR-R-14. Emits an OTel trace: job, steps, mutations, keys, model cost.

### Storage

- FR-S-01. PostgreSQL is the single store: facts, jobs, steps, actions, audit, mappings, artifacts.
- FR-S-02. Fact views are versioned; runners read them read-only.
- FR-S-03. Stores canonical cross-connector links: service to repository, finding to repository, page to RAG document. Configuration owns the links; runners only read them.
- FR-S-04. Artifacts are stored in PostgreSQL with a size limit and retention. No file or object storage.
- FR-S-05. The step journal keeps input, output, hash, and artifact reference; large payloads are not stored.

## 4. Non-functional requirements

| ID | Requirement |
|---|---|
| NFR-01 | Retries and failures do not create duplicate MRs, branches, RAG records, or Jira actions. |
| NFR-02 | Only one runner processes a target at a time. |
| NFR-03 | One connector serves many runners within external system limits: queue, quotas, backoff. |
| NFR-04 | Only new and changed data is processed. |
| NFR-05 | Task containers are virtualized and isolated; least privilege; secrets only at connectors; injected content is contained. |
| NFR-06 | All LLM calls go through the proxy connector with quotas, budgets, and cost tracking. |
| NFR-07 | Mutation only after verification. Auto-merge is allowed by recipe policy, reversible, and loop-protected. |
| NFR-08 | Every run, step, mutation, and cost is traceable with OpenTelemetry. |
| NFR-09 | Retention for facts, steps, artifacts, and transcripts; contract versions; migrations; bounded data growth. |
| NFR-10 | An external system or connector failure does not corrupt facts or lose jobs. |
| NFR-11 | Performance budgets are set and measured for every epic: job dispatch latency, cold start, RSS, image size, step write latency. Regression blocks acceptance. |
| NFR-12 | Static typing: contract and types from the manifest, separate ID and key types, checked SQL, exhaustive error handling. The step API exposes no direct DB writes, HTTP, or secrets. |
| NFR-13 | Local Compose is hard-capped by CPU, memory, and process limits. The local Kubernetes cluster has quotas and limit ranges. |

## 5. Technology constraints and starting budgets

- Orchestrator, connectors, and runner are Rust. PostgreSQL only. No file or object storage.
- Kubernetes with a virtualized RuntimeClass (Kata Containers or gVisor).
- Pi is an RPC subprocess in recipe images that need it. Node.js 22.19+ lives only in those images. `pi-durable` is not used.
- OpenTelemetry for traces, metrics, and logs.
- Local development uses Compose with hard limits. Integration tests use a single-node kind or k3d cluster.
- Mocks are one image with one port and Host routing; the same image runs in Compose and Kubernetes.

| Module | CPU request / limit | RAM request / limit | Disk |
|---|---|---|---|
| Orchestrator | 50m / 200m | 64 / 128 MiB | 0 |
| Connector or LLM connector | 100m / 500m | 64 / 256 MiB | temporary 100--256 MiB |
| Runner task: Java, Gradle, Pi | 1 / 2 vCPU | 2 / 4 GiB | 2--4 GiB ephemeral |
| Runner task: medium service | 2 / 4 vCPU | 4 / 6 GiB | 4--8 GiB ephemeral |
| PostgreSQL | 1 / 2 vCPU | 2 / 4 GiB | 20--50 GiB |
| Local Compose total cap | 0.5 vCPU | 512 MiB | local |

Task images must be pre-pulled on nodes; cold image pull is the main startup cost.

## 6. Use cases and priority

| ID | Use case | Priority |
|---|---|---|
| UC-1 | llm-docs: refresh `docs/llm` from source, open MR, auto-merge. | 1 |
| UC-2 | Unit-test generator from source, verification, MR. | 2 |
| UC-3 | SVACE and Trivy for Java: daily findings, one MR per vulnerability. | 3 |
| UC-4 | Confluence to RAG: daily page reprocessing. | Later |
| UC-5 | Jira backlog to MR. | Later |

## 7. Delivery epics

- E0. Mocks and topology: Compose and Kubernetes, resource-capped.
- E1. Orchestrator.
- E2. Connector SDK.
- E3. Runner SDK.
- E4. llm-docs.
- E5. Unit-test generator.
- E6. SVACE and Trivy for Java.
- E7. Confluence to RAG.
- E8. Jira backlog to MR.

E0 -> E1 (orchestrator) and E2 (connector SDK) may run in parallel after E0.
E2 outputs and implementation follow E2 design; E3 runner design follows the
orchestrator and connector contracts; E3 implementation follows the runner
design and connector implementation; E4 follows the runner and connectors.
Then E5 and E6, then E7 and E8.

## 8. Acceptance

- Gherkin scenarios in `scenarios/` cover happy paths and bad paths.
- Contract tests verify idempotency, atomic sync, leasing, and step resumption.
- Kubernetes tests verify Job topology, runtime class, limits, NetworkPolicy, and absence of a ServiceAccount token.
- Performance budgets are measured for every epic; a regression blocks acceptance.

## 9. Work priority and delivery waves

Every task and subtask has a priority:

- `P0` is the core result. Missing any `P0` item fails the task regardless of `P1` or `P2`.
- `P1` covers TZ requirements outside the core. It is done after all `P0` work and cannot replace `P0`.
- `P2` is an optional improvement.

Every task and subtask is a result with bad-path scenarios; a task is accepted
only when its scenarios and TZ references pass.

Dependencies are hard gates, not a single linear chain. Parallel branches are
allowed when all depends_on gates are open and file ownership is disjoint.

- P0: G1 mock suite and topology. After G1, G2 orchestrator and G3 connector
  SDK design may run in parallel. G27 Git-native source version and batch
  connector operations follows G3; G4 connector outputs follows G27; G5
  connector implementation follows G1+G4; G6 runner design follows G2+G3;
  G28 runner content flow follows G6+G27; G7 runner implementation follows
  G2+G5+G6+G28; G8 llm-docs follows G5+G6+G7; G9 end-to-end verification
  follows G8.
- P1: after G9, 10–14 and 21–22 are parallel branches; G15 waits for G10–G14
  and G21–G22. Task 21 is the unit-test generator; task 22 is SVACE and Trivy
  for Java.
- P2: after G15, 16–20 and 23–24 are parallel branches. Task 23 is Confluence
  to RAG; task 24 is Jira backlog.
- P3 quality gates: G26 audits P0/P1 for overengineering; G29 applies the
  audit findings and reassesses P0/P1; G30 audits process and evidence.
- P4: after G15, task 31 batch multi-repository trigger gates task 32 language
  runners; task 33 real provider integration gates tasks 34–35 real runs;
  task 36 accepts the real-provider flows.
- P5: task 25 is the final TZ acceptance audit and depends on G16–G20, G23,
  G24, G29, G30, and G32–G36.

A design starts only after its input contracts and mocks are accepted. An
implementation starts only after its design, generated artifacts, and input
implementation gates are accepted. A failed gate blocks every task that
depends on it.

## 10. Fixed contracts and parameters

- Cross-cutting parameters are fixed in `docs/contracts/shared.md`: service
  addresses, auth, error envelope, timeouts, budgets, quotas, retention,
  artifact limits, images, and performance targets.
- Mock HTTP behavior and fixture versions are fixed in
  `docs/contracts/mock-wire.md`.
- The first-use-case fixture, check command, idempotency keys, and auto-merge
  policy are fixed in `docs/contracts/llm-docs.md`.
- The unit-test generator fixture and verification command are fixed in
  `docs/contracts/unit-tests.md`.
- Task 02 produces `docs/contracts/orchestrator-api.md` and
  `docs/contracts/storage.sql`.
- Task 03 produces `docs/contracts/connector-sdk.md`.
- Task 06 produces `docs/contracts/runner-sdk.md`.
- Task 27 extends `docs/contracts/connector-sdk.md` with Git-native GitLab
  operations and batch snapshot/delta operations.
- Task 28 extends `docs/contracts/runner-sdk.md` with batch content flow,
  actual model input, and request budgets.
- These contracts are frozen for P0–P2. A conflicting task stops and records
  a blocker; it does not silently change a contract.

## 11. Source identity, batch operations, and model input

This section is part of the product contract for all tasks.

- FR-RW-01. Source version identity MUST come from Git commit or tree metadata
  for the configured source paths. Triggers MUST NOT download file contents to
  compute `input_version`, and `output_paths` MUST be excluded from change
  detection.
- FR-RW-02. Change detection MUST use Git history, compare, or tree data so
  added, changed, deleted, and renamed source paths are detected. Hardcoded
  file lists MUST NOT define source identity.
- FR-RW-03. External reads and writes MUST use batch operations. Triggers,
  connectors, runners, and sync MUST NOT loop one request per file or item
  where a batch operation exists.
- FR-RW-04. The runner MUST read a task snapshot or delta through one batch
  operation and MUST pass actual source content to the model or an isolated Pi
  step. Fixture markers MUST NOT substitute for product content flow, and
  production recipes MUST NOT send fixture markers; mock fixtures are selected
  from actual request content.
- FR-RW-05. Publishing MUST stay batch: one commit carrying `actions[]`, one
  merge request, and one merge request call per task, with idempotency keys.
- FR-RW-06. Every implemented P0/P1 task MUST pass an independent audit for
  overengineering, duplicate work, dead code, contract drift, scenario
  coverage, and observed evidence. Findings MUST be fixed or removed.
- NFR-RW-01. Measured request budget: trigger content-file reads = 0; runner
  snapshot or delta connector requests = 1 per job; docs-only commits create
  0 jobs; commit, MR, and merge = 1 request each.
- NFR-RW-02. Overengineering cleanup MUST preserve all P0/P1 invariants,
  isolation, idempotency, budgets, and bad-path coverage while removing
  unused flags, fields, helpers, and mock-only shortcuts. Pagination, backoff,
  and idempotency logic MUST be part of runtime behavior, not a test-only API.

## 12. Batch repositories and language runners

- FR-BL-01. A single trigger run MUST accept a batch repository list and create
  one independent job per repository, with the project key, service, and
  language recorded in the job target.
- FR-BL-02. Each repository language MUST have a dedicated llm-docs runner
  image and recipe for Python, Java, JavaScript/TypeScript, Rust, Go, and Ruby.
- FR-BL-03. A language runner MUST read the repository through one batch
  delta or snapshot, pass actual source content to the model, verify generated
  docs locally, and publish one commit, one MR, and one merge per repository.
- FR-BL-04. Batch isolation MUST hold: one repository failure or missing
  language mapping MUST NOT create mutations for other repositories and MUST
  NOT hide successful job summaries.
- FR-BL-05. Trigger input-version detection MUST use Git source metadata
  (`gitlab.get_source_version` in mocks; Git tree/commit metadata upstream),
  exclude output paths, and MUST NOT fetch file contents.
- NFR-BL-01. Batch and language tests MUST verify request budgets: zero
  trigger file-content reads, one delta or snapshot read per job, one
  commit/MR/merge call per repository, and deterministic deduplication per
  project and input version.

## 13. Real provider integration and acceptance

- FR-ZAI-01. `connector-llm` MUST support a real OpenAI-compatible provider
  configured by environment (`PEMO_LLM_BASE_URL`, `PEMO_LLM_MODEL`,
  `PEMO_LLM_API_KEY`); `glm-5.3-flash` on the ZAI coding endpoint is the
  supported example. Live-provider tests are gated by `PEMO_REAL_LLM=1` and
  stay skipped when no credentials are configured.
- FR-ZAI-02. Provider credentials MUST come from the environment or a secret
  store and MUST NOT appear in git, manifests, recipes, logs, or responses.
  A missing key fails with `provider_auth_missing` and makes no upstream
  request.
- FR-ZAI-03. `llm-docs` MUST generate documentation from actual changed
  source content of the configured Java fixture repository (mock GitLab
  project `102`), not from a fixture marker, and MUST publish only
  `docs/llm/**`.
- FR-ZAI-04. The real-provider docs run MUST verify generated Markdown, create
  one commit/MR/merge, and keep source files unchanged.
- FR-ZAI-05. `unit-tests` MUST support a Java target for the fixture
  repository, generating tests from actual changed source delta only.
- FR-ZAI-06. The real-provider tests run MUST execute the generated tests
  locally with the declared fixture verification command, publish only test
  paths, and merge one MR on success.
- NFR-ZAI-01. Request budgets: one GitLab delta/snapshot read, one LLM call
  (plus bounded retry), one commit/MR/merge per task; zero mock markers,
  zero per-file reads, zero secret leakage. Results are observed from a clean
  state, independently reviewed, and record the environment limits (sandbox
  memory, available toolchain, mock GitLab).

## 14. Blood language stack adaptation (2026-12-25)

Approved addendum replacing the Rust implementation stack in §2 and §5 with
Blood while keeping every functional, non-functional, contract, isolation,
and request-budget requirement of §1–§13 unchanged.

- FR-BLD-01. Orchestrator, connectors, runner SDK, mock suite, and recipes
  are implemented in a Blood workspace (`workspace.blood`, pinned toolchain
  `0.0.22`) using first-party `pkg/http`, `pkg/pg`, and `pkg/yaml`.
- FR-BLD-02. Runner recipe packages MUST declare `caps: []` and interact with
  orchestrator and connectors strictly through Blood `service` effects
  (`needs`/`fails`). Direct DB (`pkg/pg`), raw HTTP (`http.Client`), secret
  env reads, or host filesystem escape in recipes MUST be rejected at compile
  time by Blood capability checking (`service_wiring`).
- FR-BLD-03. Verification before mutation (`FR-R-13`) MUST be enforced at
  compile time via a sealed verification token whose constructor is private
  to the verification gate.
- NFR-BLD-01. Pre-alpha Blood `0.0.22` cryptography/TLS is unaudited:
  in-cluster/mock traffic uses cleartext HTTP/PG within isolated networks;
  external HTTPS providers (Wave P5) terminate TLS via an audited proxy or
  explicitly documented non-production test boundary. No overengineering or
  dead abstractions from `archive/implementation` are carried over.

## 15. Owner-approved operational decisions (2026-12-25)

Approved clarifications for acceptance on `main` without weakening any §1–§14
functional, isolation, or budget invariant:

- **Real LLM provider (§13 `FR-ZAI-01`):** DeepSeek OpenAI-compatible API
  (`https://api.deepseek.com/v1`, model `deepseek-flash`) is officially
  accepted as the active live provider for Wave P5 acceptance alongside ZAI
  (`glm-5.3-flash`); switching providers remains purely environment-driven
  (`PEMO_LLM_BASE_URL`, `PEMO_LLM_MODEL`, `PEMO_LLM_API_KEY`).
- **Local `k3d` RuntimeClass handler (§3 `FR-O-02`, §5):** Production manifests
  and Orchestrator validation keep `runtimeClassName: pemo-sandbox` with
  `handler: kata`; in local macOS `k3d` acceptance (no Kata/gVisor hypervisor),
  recreating `RuntimeClass/pemo-sandbox` with `handler: runc` is officially
  accepted while keeping `runtimeClassName: pemo-sandbox` and full pod
  hardening enforced.

## 16. Production Java/Gradle repository readiness — Wave P7 (2026-12-25)

Appended specification for connecting PeMo out of the box to real multi-module
Java/Gradle repositories and real GitLab API v4 instances without weakening
any §1–§15 requirement, isolation boundary, or request budget (`NFR-RW-01`).

- FR-PG-01. `connector-llm` and `pemo-runner` HTTP clients MUST apply an
  explicit `ClientTimeout` of at least `120 s` (default `180 s`, configurable
  via `PEMO_HTTP_TIMEOUT_MS` within `[5000, 600000]`), and `pemo-runner` MUST
  request SSE streaming (`stream: true`) by default on LLM completions
  (overridable via `PEMO_LLM_STREAM`).
- FR-PG-02. `connector-llm` MUST calculate completion cost from separate
  `prompt_tokens` and `completion_tokens` rates (`PEMO_LLM_INPUT_COST_PER_1M`,
  `PEMO_LLM_OUTPUT_COST_PER_1M`, with realistic model-aware defaults instead
  of a flat `$0.00001/token` constant), expose `prompt_tokens` and
  `completion_tokens` in `WireLlmResp`/`LlmCompletion`, and reject negative
  pricing configurations with `400 invalid_pricing_config`.
- FR-PG-03. Orchestrator `complete_job` MUST clear stale `error_code`,
  `error_message`, and `retryable` fields on terminal success (`completed`,
  `noop`, `awaiting_review`, `stale_base`) so prior attempt errors do not
  persist after recovery.
- FR-PG-04. Repository path layout, branch, test output prefix, and
  verification command MUST be configurable per job via `TargetSpec`
  (`default_branch`, `source_paths`, `output_paths`, `test_prefix`,
  `verify_cmd`) and optional runner env fallbacks, replacing hardcoded
  `src/**`, `main`, and fixture class names in `llm-docs` and `unit-tests`.
  Invalid paths (`..`, leading `/`) or shell metacharacters in `verify_cmd`
  MUST be rejected with `400`.
- FR-PG-05. `connector-gitlab` MUST support standard GitLab API v4 mode
  (`PEMO_GITLAB_API_MODE=v4`) using `/repository/branches/{ref}`, paginated
  `/repository/tree?recursive=true`, `/repository/compare`, and
  `/repository/archive.tar.gz` (pure in-process gzip+tar extraction with size
  and traversal guards), attaching unified `git diff` to `DeltaFile.diff`
  while preserving `gitlab_get_file = 0` (`NFR-RW-01`) and backward-compatible
  `mock` mode.
- FR-PG-06. `pemo-runner` unit-test verification MUST support running a
  configured build/verification command (e.g. `./gradlew checkstyleMain test
  jacocoTestReport --no-daemon`) directly via argv without shell injection,
  classify compile (`java_compile_failed`), Checkstyle (`checkstyle_failed`,
  optional strict `checkstyle_test_failed`), and test failures
  (`tests_failed_pristine`), parse `jacoco.xml` coverage counters, and leave
  any workspace overlay clean on exit.
- FR-PG-07. `unit-tests` MUST implement a bounded in-job repair loop (default
  up to `2` repair rounds, clamped `[0, 2]`, strictly within job `max_turns`,
  `max_tokens`, and `max_cost_usd` budgets) whose step names and `input_hash`
  include the repair round and error digest, feeding compiler/Checkstyle/test
  diagnostics back to the LLM instead of replaying a cached broken step. If
  repairs or budget are exhausted, the job MUST fail with `retryable=false`
  and perform `0` commits and `0` MRs.
- FR-PG-08. Kubernetes Job specs for Java/Gradle verification recipes MUST
  allocate at least `2 GiB` memory limit (`1 GiB` request, `500m / 2` CPU)
  consistent with §5, while lightweight recipes keep `128 MiB / 384 MiB`.
- NFR-PG-01. Zero private service names, internal URLs, package paths, or
  provider credentials may enter the public PeMo repository, logs, or PG rows.
- NFR-PG-02. All existing Wave P0–P6 tests, compile-time `caps: []` and
  sealed verification gates (`verify_p0_gates.blood`), `blood lint` (0
  warnings), and `NFR-RW-01` request budgets MUST remain green.
- NFR-PG-03. Every Wave P7 capability MUST be verified by bad-path-first
  automated tests and an isolated live field pilot using unmodified release
  binaries (`pemo-orchestrator`, `pemo-connector`, `pemo-runner`).
