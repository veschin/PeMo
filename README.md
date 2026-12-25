# PeMo

SDK for autonomous software engineering agents built on Blood, Kubernetes, and PostgreSQL.

## Table of Contents

- [1. Introduction to PeMo](#1-introduction-to-pemo)
- [2. Use Cases](#2-use-cases)
- [3. System Context](#3-system-context)
- [4. Connector SDK](#4-connector-sdk)
- [5. Runner SDK](#5-runner-sdk)

## 1. Introduction to PeMo

PeMo is an SDK for building isolated, deterministic autonomous development agents from four primitives: an **Orchestrator**, **Connectors**, **Runners**, and **PostgreSQL**.

- External systems are reachable only through Connectors; runners hold no external credentials or direct egress.
- All LLM traffic routes through `connector-llm` with quotas, budgets, and audit.
- Every task runs in a virtualized single-container Kubernetes Job (`Kata Containers` or `gVisor`, read-only rootfs, non-root).
- PostgreSQL 16 is the single store for state, versioned facts, audit logs, and bounded artifacts.

## 2. Use Cases

| ID | Use Case | Scope |
|---|---|---|
| UC-1 | `llm-docs` | Refresh `docs/llm/**` from Git deltas across Python, Java, JS/TS, Rust, Go, Ruby; verify and auto-merge MR. |
| UC-2 | Unit-test generator | Generate tests from changed source, verify (`pytest`, `javac`, or Gradle/JaCoCo/Checkstyle) + mutation check + bounded repair-loop, open MR. |
| UC-3 | SVACE & Trivy (Java) | Process daily scanner findings, verify fix compilation, open one MR per vulnerability. |
| UC-4 | Confluence to RAG | Reprocess changed Confluence pages into RAG embeddings; clean up archived pages. |
| UC-5 | Jira backlog to MR | Execute scoped changes from Jira issues, verify, open MR, transition issue state. |

## 3. System Context

![System Context](docs/diagrams/01-system-context.svg)

## 4. Connector SDK

Provides the sole external boundary for PeMo:

- **Manifest codegen**: YAML manifest generates typed Blood clients, versioned PostgreSQL fact views, and JSON schemas; unkeyed mutations are rejected.
- **Atomic sync**: scheduled fact ingestion commits upserts, missing markers, cursor, and run log in one PostgreSQL transaction with an empty-snapshot guard.
- **Operation gateway**: verifies runner HS256 JWT and target/operation permissions before calling external APIs (including live GitLab REST API v4 and OpenAI-compatible LLM providers).
- **Idempotency & reconciliation**: enforces `X-Idempotency-Key` replay/conflict semantics, reconciles pending actions after crashes, and bounds upstream concurrency with backoff.

### Context

![Connector SDK Context](docs/diagrams/02-connector-sdk-context.svg)

### Sequence

![Connector SDK Sequence](docs/diagrams/03-connector-sdk-sequence.svg)

## 5. Runner SDK

Executes typed recipes inside isolated single-container jobs:

- **Compile-time isolation**: recipes declare `caps: []` in Blood and access only injected `OrchestratorSvc`, `GitLabSvc`, `LlmSvc`, and `VerifySvc` services.
- **Verification gate**: publishing requires a sealed verification proof produced only after path-scope and local checks pass; unverified mutations cannot compile.
- **Durable steps**: ordered steps (`analyze -> generate -> verify -> publish`) checkpoint atomically and resume by `input_hash` without replaying completed calls (with bounded repair rounds for `unit-tests`).
- **Strict budgets & optional Pi**: single batch delta read, batch commit/MR/merge, structural loop protection, and optional Pi RPC subprocess via `connector-llm`.

### Context

![Runner SDK Context](docs/diagrams/04-runner-sdk-context.svg)

### Sequence

![Runner SDK Sequence](docs/diagrams/05-runner-sdk-sequence.svg)
