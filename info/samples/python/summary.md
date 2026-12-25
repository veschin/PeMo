# Python sample -- semantic-search-service

Source: `fixtures/semantic-search-service`
Origin: `ssh://git@gitlab.example.com:12888/demo/semantic-search-service.git`

## Build and runtime

| Item | Version |
|---|---|
| Base image | `gitlab.example.com:4567/demo/ci-templates/python-3.12.10-astra-1.8.5` |
| CI test/build image variable | `PYTHON_TEST_IMAGE` |
| Build image in CI build job | `gitlab.example.com:4567/demo/ci-templates/python-semantic:3.12.10-astra` |
| Python in README | `3.12.5` on `Ubuntu 20.04` |
| ClickHouse in README | `24.3.7` |
| Packaging | `requirements.txt` + pip (no build-system in `pyproject.toml`) |
| Web server | FastAPI CLI: `fastapi run app/main.py --port 8080` |

Build-time packages: `setuptools==81.0.0`, `wheel`, `Cython`,
`youtokentome==1.0.6` with `--no-build-isolation`,
`huggingface-hub==0.23.2`, plus apt build tools and `g++`.

## Libraries

FastAPI `0.139.0` (with `standard` extras), Pydantic `2.13.4`,
pydantic-settings `2.14.2`, aiohttp `3.14.1`, loguru `0.7.3`,
numpy `2.5.1`, pandas `3.0.3`, clickhouse-connect `1.4.2`,
natasha `1.6.0`, onnxruntime `1.27.0`, ruclip `0.0.2`,
torch `2.12.1+cpu`, torchvision `0.27.1+cpu`.
Test stack: pytest `9.1.1`, pytest-asyncio `1.4.0`, pytest-cov `7.1.0`,
pytest-dotenv `0.5.2`.

## Commands and checks

- Dependencies: `pip install -r requirements.txt --extra-index-url https://download.pytorch.org/whl/cpu`
- Tests: `pytest -c ./pyproject.toml`
- Lint: `flake8 --config ./.flake8 .`
- Pytest config: `asyncio_mode = "auto"`, `pythonpath = [".", "src", "tests"]`,
  coverage fail-under `80`.

## Layout

`src/main.py`, `src/config.py`, `src/dto`, `src/ml/predictors`,
`src/repositories`, `src/service_layer`, `src/services`, `src/utils`;
`tests/` with `conftest.py`, fakes, fixtures.
See `source-tree.txt`.

Copied files: `requirements.txt`, `pyproject.toml`, `Dockerfile`, `.flake8`.
`src/.env` was not copied.
