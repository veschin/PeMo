# pemo — perpetuum mobile

SDK for autonomous agent development: orchestrator, connectors, runners and service data storage.

- `AGENTS.md` -- repository map and working rules
- `TZ.md` -- high-level technical specification
- `TODO.md` -- task queue, priorities and gates
- `tasks/` -- one task per file with bad-path scenarios and acceptance
- `scenarios/` -- Gherkin acceptance scenarios and open questions
- `info/` -- scouted external versions, samples and mock targets
- `docs/contracts/` -- frozen cross-component contracts, limits and fixtures
- `docs/remarks.md` -- owner remarks that block or reopen tasks
- `docs/rework-audit.md` -- audit of reopened P0/P1 tasks and overengineering
- `tests/fixtures/` -- fixture repositories for use-case tests
- `.omp/skills/pemo-tasks/SKILL.md` -- parallel tasks, review and merge procedure

Default rule: every LLM call goes through the LLM proxy connector to the configured LLM provider.
External systems are reachable only through connectors.
