# JS/TS sample -- notification

Source: `fixtures/notification`
Origin: `ssh://git@gitlab.example.com:12888/demo/frontend/notification.git`

TypeScript/React frontend service (microfrontend, Module Federation name
`notification`; exposes `MessagesPage` and `MessagesConfiguratorPage`).

## Build and runtime

| Item | Version |
|---|---|
| Node image | `gitlab.example.com:4567/demo/ci-templates/node:20.20.0-astra1.8.5` |
| Runtime image | `gitlab.example.com:4567/demo/ci-templates/apache:2.4.65-astra1.8.5` |
| Local requirement | NodeJS `>20`, Yarn `1.22.19` |
| Package manager | Yarn v1 (`yarn.lock` lockfile v1) |
| TypeScript | declared `^5.4.2`, resolved `5.4.5` |
| Bundler | Webpack `5.91.0`, webpack-cli `5.1.4`, webpack-dev-server `5.0.4` |
| Test runner | Jest `29.7.0`, ts-jest `29.1.4`, babel-jest `29.7.0` |
| Lint | ESLint `8.56.0`, typescript-eslint `7.12.0` |
| Dev server port | `8081` |

## Libraries

React `18.3.1`, React DOM `18.3.1`, react-router-dom `5.3.4`,
react-query `3.39.3`, react-hook-form `7.51.5`, Zustand `4.5.2`,
styled-components `5.3.11`, Axios `1.7.2`, apisauce `3.0.1`,
date-fns `2.30.0`, lodash `4.17.21`, immer `10.1.1`.
Dev/quality: Babel `7.24.7`, @testing-library/react `15.0.7`,
@testing-library/jest-dom `6.4.5`, MSW `2.3.1`, Sass `1.77.4`,
Prettier `3.3.1`.

See `resolved-versions.txt` for the complete direct-dependency resolution from
`yarn.lock`.

## Scripts and CI commands

- Install: `yarn install`
- Dev: `yarn start`
- Build: `yarn build:dev`, `yarn build:prod` (CI Dockerfile runs `yarn install` then `yarn build:prod`)
- Typecheck: `yarn typecheck` (`tsc`)
- Tests: `yarn test` (`jest`); CI runs `yarn test --coverage`
- Lint: `yarn lint` (`eslint`)
- Snapshot update: `yarn test:update`

Testing conventions from `docs/6.TEST.md`: `__test__` directories,
testing-library for hooks/components, MSW for API handlers, coverage gate
`>60%` (Sonar) and utility coverage `>80%`.

## Layout

`src/App.tsx`, `src/bootstrap.tsx`, `src/index.tsx`, `webpack.config.ts`,
`jest.config.ts`, `tsconfig.json`, `public/`, `docs/`, `visual-review/`.
See `source-tree.txt`.

Copied files: `package.json`, `tsconfig.json`, `jest.config.ts`,
`webpack.config.ts`, `Dockerfile`, `resolved-versions.txt`, `source-tree.txt`.
The raw `.gitlab-ci.yml` was not copied because it contains credentials.
