# Wave P0 Blood Audit (Gates G1..G9, branch `blood-p0`)

Wave P0 (`llm-docs` end-to-end MVP) is implemented in Blood `0.0.22` (`workspace.blood`) with strict HTTP boundaries, compile-time capability isolation (`caps: []`), unbypassable compile-time verification-before-mutation (`VerifiedDocsPlan`), and live PostgreSQL 16 verification.

## Observed verification

- `blood check`: `ok` across all 8 workspace packages (`pemo_core`, `pemo_mocks`, `pemo_orchestrator`, `pemo_connector`, `pemo_runner_sdk`, `pemo_recipe_llm_docs`, `pemo_runner`, `pemo_e2e`).
- `blood test`: `21/21` passed (`0` failed, `0` refused) in 2 consecutive clean passes against live PostgreSQL 16 (`postgres:16-alpine`).
- `blood run scripts/verify_p0_gates.blood`: verified both compile-time negative gates (`caps: []` rejection of `std.sys.Net` and `privacy_violation` rejection of unverified `VerifiedDocsPlan` construction).
- Live 5-process TCP run (`pemo-mocks`, `pemo-orchestrator`, `connector-gitlab`, `connector-llm`, `pemo-runner --mode=trigger` + `--mode=run` with zero DB URL or external secrets in runner): `completed status=completed mr=1 merged=true` in `123.4 ms`.
- Independent code review (`research` subagent): 2 rejection rounds (11 + 4 findings all fixed) -> final `ACCEPT`.

## Budgets and measurements

| Metric | Observed | Budget (TZ §5 / §11) |
|---|---|---|
| Trigger `get_file` calls | `0` | `0` |
| Runner `get_delta` calls | `1` | `1` |
| Runner LLM `chat_completions` | `1` | `1` (+ bounded retry) |
| Runner `commit` / `MR` / `merge` | `1` / `1` / `1` | `1` / `1` / `1` |
| `pemo-runner` cold start (median) | `2.7 ms` | `<= 2000 ms` |
| Live 5-proc end-to-end `llm-docs` | `123.4 ms` | `<= 5000 ms` dispatch |
| `pemo-mocks` binary / RSS | `1.1 MiB` / `2.53 MiB` | `<= 64 MiB` |
| `pemo-orchestrator` binary / RSS | `2.1 MiB` / `2.88 MiB` | `<= 128 MiB` |
| `pemo-connector` binary / RSS | `2.5 MiB` / `2.84 MiB` (x2) | `<= 256 MiB` |
| `pemo-runner` binary | `1.9 MiB` | `<= 384 MiB` sandbox |
| Total 4-service Blood RSS | `11.09 MiB` | `<= 512 MiB` Compose cap |

## Environment limits & remaining waves

- Tested natively on macOS arm64 (`blood 0.0.22`, `Apple clang 21.0.0`) with live PostgreSQL 16 in Colima Docker; live `kind`/`k3d` Kubernetes cluster execution was not run locally (`kind`/`k3d` binaries are not installed; K8s Job spec validation and manifests in `deploy/k8s/pemo-stack.yaml` are validated by unit tests and review).
- Waves P1–P5 (tasks `10..24`, `26`, `29..36`) and P6 final audit (`25`) remain pending and start only after P0 acceptance.
