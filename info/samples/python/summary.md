# Python sample

Representative build and test stack for a Python fixture service.

## Build and runtime

| Item | Version |
|---|---|
| Python | `3.12.10` |
| Packaging | `requirements.txt` + pip |
| Web server | FastAPI CLI: `fastapi run app/main.py --port 8080` |
| Tests | `pytest -c ./pyproject.toml` |
| Lint | `flake8 --config ./.flake8 .` |

## Libraries

FastAPI `0.139.0`, Pydantic `2.13.4`, pydantic-settings `2.14.2`,
aiohttp `3.14.1`, loguru `0.7.3`, numpy `2.5.1`, pandas `3.0.3`,
clickhouse-connect `1.4.2`, torch `2.12.1+cpu`.
Test stack: pytest `9.1.1`, pytest-asyncio `1.4.0`, pytest-cov `7.1.0`.

Pytest config: `asyncio_mode = "auto"`, `pythonpath = [".", "src", "tests"]`,
coverage fail-under `80`.

The fixture repository lives in `tests/fixtures/llm-docs/`.
