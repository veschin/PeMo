# Shared contracts and fixed parameters

Status: frozen for P0--P5. A task must follow these values; changing a frozen
field requires updating `TZ.md`, this file, and the affected task/scenario.

## Services and addresses

- Kubernetes runtime namespace: `pemo`; mocks namespace: `pemo-mocks`.
- Orchestrator: `http://orchestrator:9000`.
- PostgreSQL: `postgres://pemo:pemo@postgres:5432/pemo` (dev-only credentials;
  production values come from environment).
- Connectors: `http://connector-gitlab:8080`, `http://connector-llm:8080`.
- Mock suite: one image, one port `8080`, hostname routing. Hostnames:
  `mock-gitlab`, `mock-jira`, `mock-confluence`, `mock-llm`, `mock-trivy`,
  `mock-svace`, `mock-rag`.
- Compose service port is fixed at `8080`. The published host port is
  configurable (`127.0.0.1:${PEMO_MOCK_HOST_PORT:-18080}:8080`) and must not
  change service addresses, network aliases, or Kubernetes ports.
- Fixed fixture mappings: `orders-service` -> GitLab project `101`
  (`demo/orders-service`); `payments-api` -> GitLab project `102`
  (`demo/payments-api`); `unknown-service` has no mapping; `billing-admin` is
  outside `payments-api` scope. Mapping ownership is configuration; runners
  only read it.
- Fixture repositories: `tests/fixtures/llm-docs/` (Python source and docs),
  `tests/fixtures/java-fix/` (Java source and `scripts/check_java.sh`), and
  mock projects `103`..`106` for JS/TS, Rust, Go, and Ruby language runners.
- Runner task image for the first use case: `pemo/runner-llm-docs:dev`.
  Language llm-docs images: `pemo/runner-llm-docs-{python,java,js-ts,rust,go,ruby}:dev`
  for projects `101`..`106`; runtime class `pemo-sandbox`; one pod, one
  container per task.
- Runner environment: `PEMO_JOB_ID`, `PEMO_JOB_TOKEN`,
  `PEMO_ORCHESTRATOR_URL`, `PEMO_CONNECTOR_GITLAB_URL`,
  `PEMO_CONNECTOR_LLM_URL`, `PEMO_OTEL_EXPORTER_OTLP_ENDPOINT`,
  `PEMO_LLM_BASE_URL`, `PEMO_LLM_MODEL`, `PEMO_LLM_API_KEY`.
- Compose uses the same names as network aliases and the same ports.
- Unit-test recipe image: `pemo/runner-unit-tests:dev`; Java fix recipe:
  `pemo/runner-java-fix:dev` (JDK 21, declared `javac`/`java` verification or
  Gradle 8.4 when limits allow).
- PostgreSQL version: 16. Mock suite and control services: Rust binaries in
  minimal images.

## Authentication

- Mock fixture token: `pemo-fixture-token`. External mock APIs accept
  `Authorization: Bearer pemo-fixture-token` (GitLab also accepts
  `PRIVATE-TOKEN: pemo-fixture-token`). Missing or invalid token returns 401.
- Internal calls use HS256 JWT in `Authorization: Bearer <token>`, signed with
  `PEMO_INTERNAL_SECRET` (dev example: `pemo-dev-secret`).
  Claims: `iss: "pemo-orchestrator"`, `sub` (runner id), `job_id`, `recipe`,
  `target` object, `exp`. Orchestrator mints a job token; runner sends it to
  orchestrator and connectors. Connectors verify signature, expiry, and target,
  then enforce operation permission.
- No real secrets are stored in the repository. The fixture token and dev
  secret are not production credentials.
- Real provider credentials come from environment or a secret store; the LLM
  connector reads them from `PEMO_LLM_API_KEY` / `ZAI_API_KEY` and never
  prints or persists them.

## Error envelope

Internal services and connectors return:

```json
{"error":{"code":"string","message":"string","retryable":true,"retry_after_ms":0}}
```

HTTP status: `400` invalid input, `401` unauthorized, `403` forbidden,
`404` missing resource, `409` conflict, `422` semantic validation,
`429` rate limit, `500` internal, `503` unavailable. External mock APIs use
their native error shapes from `docs/contracts/mock-wire.md`.

## Limits, budgets, retention

- Orchestrator: lease `60s`, heartbeat `15s`, max attempts `3`, backoff
  `[2s, 10s, 30s]`, job deadline `900s`, finished-job TTL `600s`.
- Request timeouts: step save `5s`, connector operation `30s`, LLM request
  `120s` (Wave P7 runtime default `180s` via `PEMO_HTTP_TIMEOUT_MS`, bounded
  `[5000, 600000]`; `pemo-runner` sends `stream: true` by default).
- Artifacts: max `1 MiB` each, `16 MiB` per job; stored in PostgreSQL only.
- Retention: jobs/steps/actions/connector_runs `90 days`; artifacts `30 days`;
  facts `30 days` after `missing_since`.
- Default job budget: `{ "max_turns": 12, "max_tokens": 200000,
  "max_cost_usd": 2.0, "deadline_sec": 900 }`.
- Quotas: max active jobs `8`; max active jobs per recipe `4`; max concurrent
  HTTP calls per connector `8`.
- Local acceptance runner sandbox memory limit: `384 MiB` for lightweight
  recipes (`llm-docs`, Python fixture); Java/Gradle verification recipes
  (`unit-tests-java`, `svace-trivy-java`, `jira-backlog`, or explicit Gradle
  `verify_cmd`) allocate `1 GiB` request / `2 GiB` limit (`500m / 2` CPU)
  per `TZ.md` §5 and §16 `FR-PG-08`.
- Performance starting targets (measure and record): orchestrator dispatch
  P95 <= `5 s` on local kind/k3d; runner cold start P95 <= `2 s` excluding image
  pull; step journal write P95 <= `200 ms`; Compose total <= `0.5 vCPU / 512 MiB`;
  Kubernetes limits per `TZ.md` §5.

## LLM provider

Mock provider `mock-llm` is OpenAI-compatible at `http://mock-llm:8080/v1`
with default model `pemo-chat`. A real OpenAI-compatible provider is
configured by `PEMO_LLM_BASE_URL`, `PEMO_LLM_MODEL`, `PEMO_LLM_API_KEY`;
`glm-5.3-flash` on the ZAI coding endpoint is the supported example.
`reasoning_effort=medium` is invalid (400). All model calls go through the LLM
connector.

## Contract rule

- `docs/contracts/orchestrator-api.md` and `docs/contracts/storage.sql` are
  produced by task 02.
- `docs/contracts/connector-sdk.md` is produced by task 03 and extended by
  task 27.
- `docs/contracts/runner-sdk.md` is produced by task 06 and extended by
  task 28.
- `docs/contracts/mock-wire.md`, `docs/contracts/llm-docs.md`, and
  `docs/contracts/unit-tests.md` are fixed here and extended by P4/P5 tasks.
- If a task finds a conflict or missing field, it stops and records a blocker;
  it does not silently change a contract.
