# pemo -- perpetuum mobile

SDK for autonomous agent development: orchestrator, connectors, runners and service data storage.

- `AGENTS.md` -- repository map and working rules
- `TZ.md` -- high-level technical specification
- `TODO.md` -- task queue, priorities and gates
- `tasks/` -- one task per file with bad-path scenarios and acceptance
- `scenarios/` -- Gherkin acceptance scenarios and open questions
- `info/` -- scouted external versions, samples and mock targets
- `docs/contracts/` -- fixed cross-component contracts, limits and fixtures
- `.omp/skills/pemo-tasks/SKILL.md` -- parallel tasks, review and merge procedure

Default rule: every LLM call goes through the LLM proxy connector.
External systems are reachable only through connectors.

The implementation tree is created by the tasks. The `archive/implementation`
branch holds an earlier reference implementation of tasks 01--36.
