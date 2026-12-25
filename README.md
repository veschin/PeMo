# PeMo

![Blood](https://img.shields.io/badge/language-Blood-2395d3?style=flat-square)
![Kubernetes](https://img.shields.io/badge/runtime-Kubernetes-343a40?style=flat-square)
![PostgreSQL](https://img.shields.io/badge/storage-PostgreSQL_16-343a40?style=flat-square)

**Autonomous software engineering SDK.**  
Write agent logic once. Run it in isolated sandboxes with typed boundaries and durable state.

---

## Table of Contents

1. [Introduction to PeMo](#1-introduction-to-pemo)
2. [Use Cases](#2-use-cases)
3. [System Context](#3-system-context)
4. [Connector SDK](#4-connector-sdk)
5. [Runner SDK](#5-runner-sdk)

---

## 1. Introduction to PeMo

PeMo builds deterministic coding agents from four small primitives.  
Each primitive has one role and a strict boundary.

| Primitive | Stack | Owns | Does Not Own |
| :--- | :--- | :--- | :--- |
| **Orchestrator** | Blood | Scheduling and resumes | External secrets |
| **Connectors** | Blood | External APIs and sync | Agent logic |
| **Runners** | K8s Job | Recipe execution | Secrets or egress |
| **PostgreSQL** | PG 16 | State, facts, audit | Business logic |

> [!IMPORTANT]
> **Single egress boundary.**  
> Runners have no credentials and no direct internet access. Every external API and LLM call goes through a Connector.

---

## 2. Use Cases

PeMo runs repeatable engineering workflows with automated verification.

| ID | Case | Input | Verification | Output |
| :--- | :--- | :--- | :--- | :--- |
| `UC-1` | **LLM Docs** | Git delta | Doc checks | Auto-merged MR |
| `UC-2` | **Unit Tests** | Changed code | Tests + mutation | Verified MR |
| `UC-3` | **Security Fixes** | Scanner report | Build check | One MR per CVE |
| `UC-4` | **Docs to RAG** | Confluence delta | Index sync | Updated RAG store |
| `UC-5` | **Backlog Tasks** | Jira issue | Scoped check | MR + issue update |

<details>
<summary>Stack & tooling matrix</summary>

<br>

| Case | Target | Languages | Tools / APIs |
| :--- | :--- | :--- | :--- |
| `UC-1` | `docs/llm/**` | Python, Java, JS/TS, Rust, Go, Ruby | GitLab API v4 |
| `UC-2` | Test suite | Python, Java | `pytest`, `javac`, Gradle, JaCoCo, Checkstyle |
| `UC-3` | Vulnerabilities | Java | SVACE, Trivy |
| `UC-4` | Knowledge base | — | Confluence REST API |
| `UC-5` | Backlog issues | — | Jira REST API, GitLab API v4 |

</details>

---

## 3. System Context

The Orchestrator drives execution. Connectors own every external boundary.

<p align="center">
  <a href="docs/diagrams/01-system-context.svg">
    <img src="docs/diagrams/01-system-context.svg" alt="PeMo System Context" width="100%">
  </a>
  <br>
  <sub>Source: <a href="docs/diagrams/01-system-context.d2"><code>01-system-context.d2</code></a></sub>
</p>

> [!NOTE]
> Each Runner starts as a single-container Kubernetes Job (`Kata Containers` or `gVisor`, non-root, read-only rootfs).  
> PostgreSQL 16 is the single store for state, synced facts, audit logs, and artifacts.

---

## 4. Connector SDK

Describe an external system in YAML once. The SDK generates the typed client, auth checks, sync loop, and idempotency layer.

<p align="center">
  <a href="docs/diagrams/02-connector-sdk-context.svg">
    <img src="docs/diagrams/02-connector-sdk-context.svg" alt="Connector SDK Context" width="100%">
  </a>
  <br>
  <sub>Source: <a href="docs/diagrams/02-connector-sdk-context.d2"><code>02-connector-sdk-context.d2</code></a></sub>
</p>

| Concern | Without SDK | With Connector SDK |
| :--- | :--- | :--- |
| **Clients & Views** | Manual HTTP & SQL glue | Generated from YAML manifest |
| **Access Control** | Custom auth middleware | Runner HS256 JWT + scope check |
| **Fact Sync** | Fragile cron scripts | Atomic PostgreSQL transactions |
| **Crash Recovery** | Duplicate writes | `X-Idempotency-Key` + reconciliation |
| **Rate Limits** | Ad-hoc retries | Bounded concurrency + backoff |

> [!TIP]
> GitLab REST API v4 and OpenAI-compatible LLM providers already run behind this contract.  
> Adding another integration requires only a manifest and adapter logic.

---

## 5. Runner SDK

Write pure recipe logic. The SDK enforces isolation, checkpoints, budgets, and mandatory verification before publish.

<p align="center">
  <a href="docs/diagrams/03-runner-sdk-context.svg">
    <img src="docs/diagrams/03-runner-sdk-context.svg" alt="Runner SDK Context" width="100%">
  </a>
  <br>
  <sub>Source: <a href="docs/diagrams/03-runner-sdk-context.d2"><code>03-runner-sdk-context.d2</code></a></sub>
</p>

| Guarantee | Mechanism | Benefit |
| :--- | :--- | :--- |
| **Zero Secret Leak** | Blood `caps: []` + sandbox | Recipe cannot touch network or keys |
| **Verified Publish** | Sealed verification proof | Unchecked code cannot open an MR |
| **Durable Resume** | Checkpoints by `input_hash` | Restarts skip completed LLM calls |
| **Cost Control** | Batch I/O + loop limits | Predictable token and API spend |

### Step Lifecycle

```text
analyze  ──▶  generate  ──▶  verify  ──▶  publish
                 ▲             │
                 └─ repair ────┘
```

> [!NOTE]
> Recipes talk to the outside world only through injected typed services.  
> Optional Pi RPC runs inside the same sandbox and routes model traffic through `connector-llm`.

<details>
<summary>Injected runner services</summary>

<br>

| Service | Role |
| :--- | :--- |
| `OrchestratorSvc` | Report status and step checkpoints |
| `GitLabSvc` | Batch reads, commits, MRs, and merges |
| `LlmSvc` | Prompt execution via `connector-llm` |
| `VerifySvc` | Local test, lint, and build checks |

</details>
