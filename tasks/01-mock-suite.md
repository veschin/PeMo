---
id: "01"
title: "Mock suite and topology"
priority: P0
status: pending
depends_on: []
gate_out: G1
tz: ["§2 Connector, LLM connector", "§4 NFR-05, NFR-10, NFR-11, NFR-12, NFR-13", "§5", "§8", "§9 G1"]
scenarios: ["scenarios/e0-mock-suite.feature"]
contracts: ["docs/contracts/shared.md", "docs/contracts/mock-wire.md"]

---

# 01 -- Mock suite and topology

## Outcome

One mock image serves GitLab 18.11.15, Jira 9.4.17 Server, Confluence 7.19.19, llm `pemo-chat`, Trivy, SVACE, and RAG with deterministic in-memory state. It uses one port and hostname routing and exposes identical hostnames in Compose and Kubernetes.

## Subtasks

### 01.1 Primary external contracts and versions
- **Bad path -- missing token.** Given the GitLab mock is reset (`Missing token is rejected without state change`), when a request has no token, then 401; invariant: project list and all state stay unchanged. `[TZ.md §3 FR-C-05; §4 NFR-01, NFR-12]`
- **Bad path -- stale Confluence version.** Given page 1001 is at version 5 (`Stale Confluence update returns 409 and keeps the page`), when an update sends version 4, then 409 "Version must be incremented"; invariant: page body and version remain 5. `[TZ.md §3 FR-C-06; §4 NFR-01, NFR-12]`
- **Bad path -- invalid llm effort.** When a chat request sends `reasoning_effort=medium` (`llm rejects reasoning_effort medium`), then 400 naming `low, high, xhigh, off`; invariant: no completion counted, no cost recorded, no response emitted. `[TZ.md §3 FR-L-02, FR-L-03; §4 NFR-06]`
- **Bad path -- malformed or unknown input.** When a request has malformed JSON, an unknown object, or an unexpected method, then 400, 404, or 405; invariant: no state changes and no other mock is affected. `[TZ.md §3 FR-C-05; §4 NFR-10, NFR-12]`
- **Happy path — target-version interactions.** Given reset mocks, when GitLab API v4, Jira Server REST v2, Confluence REST, llm OpenAI-compatible, RAG, and Trivy/SVACE calls run, then each returns the scouted shape and status; invariant: state follows fixtures. `[TZ.md §2 Connector, LLM connector; §3 FR-C-01..FR-C-05, FR-L-01..FR-L-03]`

### 01.2 State, reset, auth, idempotency, concurrency
- **Bad path -- idempotency replay conflict.** Given a merge request was created with key K (`GitLab idempotency key returns one merge request`), when key K arrives with different input, then 409; invariant: original merge request unchanged, no second merge request. `[TZ.md §3 FR-C-06; §4 NFR-01]`
- **Bad path -- concurrent duplicate mutation.** Given two concurrent requests share key K and the same input, when both execute, then one object exists and both responses return the same external ID; invariant: state unchanged beyond that one object. `[TZ.md §3 FR-C-06; §4 NFR-01, NFR-02]`
- **Bad path -- unauthorized mutation or unknown host.** When a mutation has an invalid token or targets an unknown host, then 401 or 404; invariant: no entity, version, or cross-mock state changes. `[TZ.md §3 FR-C-05; §4 NFR-05, NFR-12]`
- **Bad path -- reset after partial mutation.** Given mutations were applied, when reset runs, then a following request sees fixtures; if reset fails or is skipped, the test fails; invariant: no residual entity or version survives a successful reset. `[TZ.md §4 NFR-12; §9 G1]`
- **Happy path -- reset and isolated state.** Given all mocks changed (`Reset restores the fixture state`), when `POST /_admin/reset` is called, then every mock matches its initial fixture and a second reset is idempotent; invariant: fixture token remains accepted and hosts stay isolated. `[TZ.md §4 NFR-12; §9 G1]`

### 01.3 Compose and Kubernetes topology, limits, failures
- **Bad path -- host or port mismatch.** Given Compose aliases and Kubernetes Services, when a mock hostname or port differs between them, then the topology test fails; invariant: all six base URLs are identical in both environments. `[TZ.md §4 NFR-11, NFR-13; §5]`
- **Bad path -- missing or breached resource cap.** Given manifests or Compose limits, when a cap is missing or Compose exceeds `0.5 vCPU / 512 MiB`, then validation/gate fails; invariant: no unbounded resource and no accepted over-budget stack. `[TZ.md §4 NFR-11, NFR-13; §5]`
- **Bad path -- persistent storage or external egress.** When deployment adds a database dependency, secret, or external egress, then validation fails; invariant: state is memory-only, no real credential, no external network. `[TZ.md §2 Service storage; §4 NFR-05, NFR-12; §5]`
- **Bad path -- mock restart.** Given a mock process is killed, when it restarts, then it serves fixtures only and no stale partial mutation; invariant: no persistent state and no cross-mock corruption. `[TZ.md §4 NFR-10, NFR-12]`
- **Happy path -- same image in both environments.** Given the same image starts in Compose and Kubernetes, when each mock hostname is called, then it answers on the one port with limits enforced; invariant: identical hostnames, no sidecar or external dependency. `[TZ.md §4 NFR-11, NFR-12, NFR-13; §5]`

## Exit gate G1

Every scenario above passes; `scenarios/e0-mock-suite.feature` P0 scenarios pass in Compose and Kubernetes; image size, RSS, cold start, and limits are recorded with commands and results. Failure blocks task 02.

## Verification evidence

> Reopened 2026-12-24 by owner review. Previous evidence is historical only.

Passes 1 and 2 were run from a clean state after the final edits. Both were green.

| Check | Command / procedure | Observed result | Limits / notes |
|---|---|---|---|
| Rust contract + wire tests | `cargo test -p pemo-mocks` | 14 passed (9 contract, 5 wire), 0 failed, twice | Covers 01.1 and 01.2 bad paths, concurrency, idempotency, reset, auth, malformed input, target-version happy paths |
| Topology positive check | `python3 scripts/validate_topology.py` | `topology ok` | Compose aliases, seven Kubernetes Services, port 8080, identical images and base URLs |
| Topology bad paths | `python3 -m unittest discover -s tests/topology` | 20 tests OK, twice | Alias/port mismatch, missing/over cap, storage, DB, secret, external egress, SA token, limits, image drift, quota/namespace gaps |
| Compose acceptance | `python3 tests/e2e/mock_suite_http.py --base-url http://127.0.0.1:18080` | `mock suite e2e ok`, twice | Same `pemo-mocks:dev` image; host port 18080 maps to container port 8080 |
| Kubernetes acceptance | `kubectl -n pemo-mocks port-forward svc/mock-gitlab 18084:8080` + same script | `mock suite e2e ok`, twice | Routed via Host headers over the port-forwarded Service; Namespace `pemo-mocks` |
| Kubernetes service DNS | Alpine probe pod in `pemo-mocks` calling `/_admin/reset` on all seven Service names | `mock-gitlab:ok` ... `mock-rag:ok` | Confirms every Service name resolves and answers on port 8080 |
| Compose restart | create MR, `docker restart <container>`, query MR list | opened MRs 1 -> 0; fixtures restored | No persistent storage; fixture token still accepted |
| Kubernetes restart | create MR, `kubectl -n pemo-mocks delete pod -l app=mock-suite --grace-period=1`, query MR list | opened MRs 1 -> 0; fixture state only | Pod recreated by Deployment; restart took 3251 ms including kubectl overhead |
| Image size | `docker image inspect pemo-mocks:dev --format '{{.Size}}'` | 75,405,157 bytes (~71.9 MiB) | Minimal debian bookworm runtime image |
| Code guard | `python3 guard.py --deep` | `summary: clean` | Covers changed Rust, Python and shell files |
| Compose RSS / limits | `docker stats --no-stream`; `docker inspect` | 672 KiB / 256 MiB; nano_cpus 250000000, memory 268435456, pids 64, read-only rootfs, user 65534:65534 | Compose total 0.25 vCPU / 256 MiB is within 0.5 vCPU / 512 MiB |
| Binary cold start | 5 process starts until first HTTP 200 on `/api/v4/version` | 1.5, 0.5, 0.4, 0.5, 0.5 ms; median 0.5 ms | Local workstation, release binary, warm page cache |
| Kubernetes pod start | `kubectl get pods -o jsonpath` startTime / Ready condition | start `2026-12-23T23:04:28Z`, Ready `2026-12-23T23:04:29Z` (~1 s) | Image already imported on k3d node; excludes image pull |
| Kubernetes limits | `kubectl -n pemo-mocks get resourcequota,limitrange,deployment` | quota 500m / 512Mi; pod limits 250m / 256Mi; requests 50m / 64Mi | Enforcement active; quota full at one mock pod plus default probe | 

Environment note: workstation host port 8080 is occupied by an unrelated listener, so Compose publishes `18080:8080`; the mock process, Compose network aliases, and Kubernetes Services all use port 8080 as fixed by `docs/contracts/shared.md`.

The `@P1` fault-injection scenario in `scenarios/e0-mock-suite.feature` belongs to task 10 (`tasks/10-mock-suite-p1.md`) and is not part of gate G1.
