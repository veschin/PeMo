# Scenarios

Acceptance scenarios for pemo, an SDK for autonomous agent development.
Each feature file covers one use case. `sdk-core.feature` captures platform
guarantees shared by all runners. All model calls go through the LLM proxy
connector to the configured LLM provider.

- `uc1-vulnerability-fixes.feature` -- daily vulnerability fixes, one MR per vulnerability
- `uc2-confluence-rag.feature` -- daily Confluence to RAG ingestion
- `uc3-jira-backlog.feature` -- scheduled Jira backlog delivery
- `uc4-llm-docs.feature` -- automatic llm-docs update and merge
- `uc5-unit-tests.feature` -- automated unit-test generation
- `sdk-core.feature` -- SDK-level guarantees across recipes
- `e0-mock-suite.feature` -- mock suite contract and state
- `open-questions.md` -- decisions not fixed yet; dependent scenarios are tagged `@proposal`
