# JS/TS sample

Representative build and test stack for a TypeScript/React fixture service.

## Build and runtime

| Item | Version |
|---|---|
| Node | `20.20.0` |
| Yarn | `1.22.19` |
| TypeScript | `5.4.5` |
| Webpack | `5.91.0` |
| Jest | `29.7.0` |
| React | `18.3.1` |
| MSW | `2.3.1` |

## Commands and checks

- Dev: `yarn start`
- Build: `yarn build:dev`, `yarn build:prod`
- Typecheck: `yarn typecheck` (`tsc`)
- Tests: `yarn test` (`jest`)
- Lint: `yarn lint` (`eslint`)

Testing conventions: `__test__` directories, testing-library for hooks and
components, MSW for API handlers, coverage gate `>60%` (Sonar) and utility
coverage `>80%`.

The fixture repository is mock GitLab project `103` (`web-console`).
