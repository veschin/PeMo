---
id: "23"
title: "Confluence to RAG"
priority: P2
status: pending
depends_on: ["G15"]
gate_out: G23
tz: ["§3 FR-C-01..FR-C-09, FR-L-01..FR-L-04, FR-R-01..FR-R-14, FR-S-03", "§4 NFR-01, NFR-02, NFR-04, NFR-05, NFR-06, NFR-08, NFR-10", "§6 UC-4", "§8"]
scenarios: ["scenarios/uc2-confluence-rag.feature"]
contracts: ["docs/contracts/shared.md", "docs/contracts/mock-wire.md"]

---

# 23 -- Confluence to RAG

## Outcome

A working RAG ingestion use case: the Confluence connector reads pages, the runner chunks and embeds changed pages through the LLM connector, writes to the RAG connector, isolates page failures, deduplicates retries, and removes pages after a successful full sync when they disappear from Confluence.

## Subtasks

### 23.1 Connectors and page ingestion
- **Bad path -- unchanged page (`An unchanged page is not re-embedded`).** Given page version equals the last successful ingestion, when the daily batch runs, then the page is skipped without an LLM call; invariant: existing RAG chunks stay unchanged. `[TZ.md §3 FR-R-08; §4 NFR-04]`
- **Bad path -- changed page (`A changed page replaces its previous chunks`).** Given page version 3 is in RAG and Confluence reports version 4, when ingestion runs, then old version-3 chunks are removed and version-4 chunks exist; invariant: no duplicate version remains. `[TZ.md §3 FR-C-02, FR-R-04; §4 NFR-01, NFR-04]`
- **Bad path -- retry after RAG write (`A retry after a RAG write does not duplicate chunks`).** Given the page job wrote chunks and died before completion, when resumed, then exactly one chunk set exists and the job completes once; invariant: no duplicate chunks. `[TZ.md §3 FR-R-03, FR-C-06; §4 NFR-01]`
- **Bad path -- failed Confluence sync (`A failed Confluence sync preserves the existing index`).** Given the previous index exists, when sync fails before completion, then no page is marked missing or deleted and the run is recorded failed; invariant: old RAG mapping stays valid. `[TZ.md §3 FR-C-03, FR-C-04; §4 NFR-10]`
- **Bad path -- one failed page (`One failed page does not fail the whole batch`).** Given LLM failure on one page, then that page is failed and retryable while other pages remain indexed; invariant: successful pages are not rolled back and no partial page chunks exist. `[TZ.md §3 FR-R-05, FR-L-04; §4 NFR-06, NFR-10]`
- **Happy path -- daily batch (`Daily batch indexes every current page`).** Given current Confluence pages, when the batch runs, then each changed page is chunked, embedded through the LLM connector, and upserted into RAG with trace and cost. `[TZ.md §6 UC-4; §3 FR-C-01..FR-R-14; §4 NFR-04, NFR-08]`

### 23.2 Concurrency, deletion, and RAG mutation
- **Bad path -- concurrent page runners (`Two runners do not index the same page concurrently`).** Given two runners claim the same page, then one owns it and the other skips; invariant: no duplicate chunks or partial page. `[TZ.md §3 FR-R-02; §4 NFR-02]`
- **Bad path -- archived page on partial sync.** Given a full sync is required to detect deletion but the sync failed, then the archived page is not removed; invariant: index unchanged and deletion happens only after a successful full snapshot. `[TZ.md §3 FR-C-03; §4 NFR-04, NFR-10]`
- **Bad path -- RAG mutation timeout or conflict.** Given the RAG connector times out or rejects a write, then the page job fails with a typed error; invariant: no partial chunk set and no false completion. `[TZ.md §3 FR-R-05, FR-C-08; §4 NFR-10]`
- **Bad path -- missing Confluence-to-RAG mapping.** Given no space-to-index mapping exists, then the job is skipped with a recorded reason; invariant: no RAG mutation and no partial run. `[TZ.md §3 FR-S-03; §4 NFR-10]`
- **Bad path -- LLM budget breach.** Given embedding batch exceeds its budget, then the page stops before RAG write; invariant: no partial page and no budget overrun. `[TZ.md §3 FR-R-06; §4 NFR-06, NFR-07]`
- **Happy path -- archived page removed (`An archived page is removed from RAG after a successful full sync`).** Given "Old Policy" is absent from a successful full sync, when the batch completes, then its chunks are removed from RAG; invariant: current pages stay indexed. `[TZ.md §3 FR-C-02, FR-C-03; §6 UC-4]`

## Exit gate G23

Every scenario above passes on mocks; P0/P1/P2 core tests stay green; evidence with commands, results, and limits is recorded. Failure blocks task 24 if used in the same wave.
