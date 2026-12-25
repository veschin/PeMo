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

One mock image serves GitLab 18.11.15, Jira 9.4.17 Server, Confluence 7.19.19, LLM provider `mock-llm` (default model `pemo-chat`), Trivy, SVACE, and RAG with deterministic in-memory state. It uses one port and hostname routing and exposes identical hostnames in Compose and Kubernetes.

## Subtasks

### 01.1 Primary external contracts and versions
- **Bad path -- missing token.** Given the GitLab mock is reset (`Missing token is rejected without state change`), when a request has no token, then 401; invariant: project list and all state stay unchanged. `[TZ.md §3 FR-C-05; §4 NFR-01, NFR-12]`
- **Bad path -- stale Confluence version.** Given page 1001 is at version 5 (`Stale Confluence update returns 409 and keeps the page`), when an update sends version 4, then 409 "Version must be incremented"; invariant: page body and version remain 5. `[TZ.md §3 FR-C-06; §4 NFR-01, NFR-12]`
- **Bad path -- invalid LLM effort.** When a chat request sends `reasoning_effort=medium` (`LLM mock rejects reasoning_effort medium`), then 400 naming `low, high, xhigh, off`; invariant: no completion counted, no cost recorded, no response emitted. `[TZ.md §3 FR-L-02, FR-L-03; §4 NFR-06]`
- **Bad path -- malformed or unknown input.** When a request has malformed JSON, an unknown object, or an unexpected method, then 400, 404, or 405; invariant: no state changes and no other mock is affected. `[TZ.md §3 FR-C-05; §4 NFR-10, NFR-12]`
- **Bad path -- fixture selection without source content.** Given a chat request without known fixture source content or with a magic marker only, when `mock-llm` handles it, then 422 `fixture_unmatched`; invariant: no completion counted and production recipes never rely on markers. `[TZ.md §11 FR-RW-04; §4 NFR-10]`
- **Happy path — target-version interactions.** Given reset mocks, when GitLab API v4, Jira Server REST v2, Confluence REST, mock-llm OpenAI-compatible, RAG, and Trivy/SVACE calls run, then each returns the scouted shape and status; invariant: state follows fixtures. `[TZ.md §2 Connector, LLM connector; §3 FR-C-01..FR-C-05, FR-L-01..FR-L-03]`

### 01.2 State, reset, auth, idempotency, concurrency
- **Bad path -- idempotency replay conflict.** Given a merge request was created with key K (`GitLab idempotency key returns one merge request`), when key K arrives with different input, then 409; invariant: original merge request unchanged, no second merge request. `[TZ.md §3 FR-C-06; §4 NFR-01]`
- **Bad path -- concurrent duplicate mutation.** Given two concurrent requests share key K and the same input, when both execute, then one object exists and both responses return the same external ID; invariant: state unchanged beyond that one object. `[TZ.md §3 FR-C-06; §4 NFR-01, NFR-02]`
- **Bad path -- unauthorized mutation or unknown host.** When a mutation has an invalid token or targets an unknown host, then 401 or 404; invariant: no entity, version, or cross-mock state changes. `[TZ.md §3 FR-C-05; §4 NFR-05, NFR-12]`
- **Bad path -- reset after partial mutation.** Given mutations were applied, when reset runs, then a following request sees fixtures; if reset fails or is skipped, the test fails; invariant: no residual entity or version survives a successful reset. `[TZ.md §4 NFR-12; §9 G1]`
- **Happy path -- reset and isolated state.** Given all mocks changed (`Reset restores the fixture state`), when `POST /_admin/reset` is called, then every mock matches its initial fixture and a second reset is idempotent; invariant: fixture token remains accepted and hosts stay isolated. `[TZ.md §4 NFR-12; §9 G1]`

### 01.3 Compose and Kubernetes topology, limits, failures
- **Bad path -- host or port mismatch.** Given Compose aliases and Kubernetes Services, when a mock hostname or port differs between them, then the topology test fails; invariant: all base URLs and the service port `8080` are identical in both environments. `[TZ.md §4 NFR-11, NFR-13; §5]`
- **Bad path -- host port assumption.** Given the local host port 8080 is occupied, when Compose starts with `PEMO_MOCK_HOST_PORT` set, then the published host port changes while service port 8080 and hostnames stay unchanged; invariant: no contract address changes. `[TZ.md §4 NFR-11, NFR-12; §5]`
- **Bad path -- missing or breached resource cap.** Given manifests or Compose limits, when a cap is missing or Compose exceeds `0.5 vCPU / 512 MiB`, then validation/gate fails; invariant: no unbounded resource and no accepted over-budget stack. `[TZ.md §4 NFR-11, NFR-13; §5]`
- **Bad path -- persistent storage or external egress.** When deployment adds a database dependency, secret, or external egress, then validation fails; invariant: state is memory-only, no real credential, no external network. `[TZ.md §2 Service storage; §4 NFR-05, NFR-12; §5]`
- **Bad path -- mock restart.** Given a mock process is killed, when it restarts, then it serves fixtures only and no stale partial mutation; invariant: no persistent state and no cross-mock corruption. `[TZ.md §4 NFR-10, NFR-12]`
- **Happy path -- same image in both environments.** Given the same image starts in Compose and Kubernetes, when each mock hostname is called, then it answers on the one port with limits enforced; invariant: identical hostnames, no sidecar or external dependency. `[TZ.md §4 NFR-11, NFR-12, NFR-13; §5]`

## Exit gate G1

Every scenario above passes; `scenarios/e0-mock-suite.feature` P0 scenarios pass in Compose and Kubernetes; image size, RSS, cold start, and limits are recorded with commands and results. Failure blocks task 02.
