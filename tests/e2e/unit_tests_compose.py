#!/usr/bin/env python3
"""Compose acceptance for the unit-test generator on mocks."""
from __future__ import annotations

import argparse
import base64
import json
import sys
import time
import urllib.parse
import urllib.request
from pathlib import Path
from typing import Any

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

from llm_docs_compose import (
    FIXTURE,
    ROOT,
    compose,
    http,
    psql,
    wait_health,
)

RECIPE = ROOT / "recipes/unit-tests.yaml"
FIXTURE_APP = ROOT / "tests/fixtures/llm-docs/src/app.py"


def run_trigger(extra_env: list[str] | None = None) -> dict[str, Any]:
    args = ["exec", "-T"]
    for item in extra_env or []:
        args += ["-e", item]
    args += ["scheduler-unit-tests", "/usr/local/bin/pemo-trigger", "--once"]
    result = compose(args, timeout=30)
    if result.returncode != 0:
        raise AssertionError(f"unit-tests trigger failed: {result.stdout}\n{result.stderr}")
    lines = [line for line in result.stdout.splitlines() if line.strip().startswith("{")]
    if not lines:
        raise AssertionError(f"no trigger summary: {result.stdout!r} {result.stderr!r}")
    return json.loads(lines[-1])


def job_snapshot(job_id: str) -> dict[str, Any]:
    row = psql(
        "SELECT json_build_object('status',status,'attempt',attempt,'error',error,'usage',usage,"
        "'input_version',input_version,'trace_id',trace_id)::text FROM core.jobs "
        f"WHERE id='{job_id}';"
    )
    if not row:
        return {}
    return json.loads(row)


def wait_job(job_id: str, timeout: float = 60.0) -> dict[str, Any]:
    deadline = time.time() + timeout
    last: dict[str, Any] = {}
    while time.time() < deadline:
        last = job_snapshot(job_id)
        if last.get("status") in ("succeeded", "failed", "cancelled"):
            return last
        time.sleep(0.3)
    raise AssertionError(f"job {job_id} did not finish: {last}")


def job_steps_and_actions(job_id: str) -> tuple[list[dict[str, Any]], list[dict[str, Any]]]:
    raw = psql(
        "SELECT json_build_object("
        "'steps',(SELECT json_agg(json_build_object('name',name,'seq',seq,'output',output) ORDER BY seq) "
        f"FROM core.job_steps WHERE job_id='{job_id}'),"
        "'actions',(SELECT json_agg(json_build_object('operation',operation,'idempotency_key',idempotency_key,"
        f"'status',status,'external_id',external_id) ORDER BY created_at) FROM core.actions WHERE job_id='{job_id}'))::text;"
    )
    payload = json.loads(raw) if raw else {"steps": [], "actions": []}
    return payload.get("steps") or [], payload.get("actions") or []


def mock_head_sha(project: int = 101) -> str:
    _, branch = http(
        "GET",
        f"http://127.0.0.1:18081/api/v4/projects/{project}/repository/branches/main",
        FIXTURE,
        host="mock-gitlab",
    )
    return branch["commit"]["id"]


def mock_file(project: int, branch: str, path: str) -> tuple[int, str]:
    encoded = urllib.parse.quote(path, safe="")
    status, body = http(
        "GET",
        f"http://127.0.0.1:18081/api/v4/projects/{project}/repository/files/{encoded}"
        f"?ref={urllib.parse.quote(branch, safe='')}",
        FIXTURE,
        host="mock-gitlab",
    )
    if status == 200:
        raw = body.get("content", "")
        try:
            return status, base64.b64decode(raw).decode("utf-8", errors="replace")
        except Exception:  # noqa: BLE001
            return status, raw
    return status, json.dumps(body)


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--keep", action="store_true")
    parser.add_argument("--skip-build", action="store_true")
    args = parser.parse_args()
    if not args.skip_build:
        build = compose(["build"], timeout=900)
        if build.returncode != 0:
            raise RuntimeError(f"compose build failed: {build.stderr[-2000:]}")
    compose(["down", "-v", "--remove-orphans"], timeout=60)
    up = compose(["up", "-d", "--no-build"], timeout=120)
    if up.returncode != 0:
        raise RuntimeError(f"compose up failed: {up.stderr[-2000:]}")
    try:
        wait_health()

        # Missing service mapping: skip with recorded reason, no job, no mutation.
        missing = run_trigger(["PEMO_TARGET_SERVICE=unknown-service"])
        assert missing.get("recipe") == "unit-tests", missing
        assert missing.get("skipped") is True and missing.get("reason") == "service_mapping_missing", missing
        assert missing.get("status") == "skipped", missing

        # Stale mapping (project does not exist in connector policy/mock): skip, no mutation.
        stale = run_trigger(["PEMO_SERVICE_MAPPINGS=orders-service=999"])
        assert stale.get("skipped") is True and stale.get("reason") == "service_mapping_stale", stale
        assert str(stale.get("status")) in ("403", "404", "422"), stale

        # Provider outage: job stays retryable/queued with zero usage and no mutation.
        _, _ = http(
            "POST",
            "http://127.0.0.1:18081/_admin/injection",
            FIXTURE,
            {"fail": {"host": "mock-llm", "count": 1, "status": 503}},
            host="mock-llm",
        )
        first = run_trigger()
        assert first.get("deduped") is False, first
        assert first.get("recipe") == "unit-tests", first
        job_id = first["job_id"]
        outage = {}
        outage_deadline = time.time() + 15
        while time.time() < outage_deadline:
            outage = job_snapshot(job_id)
            error = outage.get("error") or {}
            if outage.get("status") == "queued" and error.get("code") == "upstream_unavailable":
                break
            time.sleep(0.05)
        assert outage.get("status") == "queued", outage
        assert outage["error"]["code"] == "upstream_unavailable" and outage["error"]["retryable"] is True, outage
        assert outage["usage"]["tokens"] == 0 and outage["usage"]["cost_usd"] == 0, outage
        steps, actions = job_steps_and_actions(job_id)
        assert [step["name"] for step in steps] == ["analyze"], steps
        assert actions == [], actions
        assert mock_file(101, "main", "tests/test_app.py")[0] == 404
        _, mrs = http("GET", "http://127.0.0.1:18081/api/v4/projects/101/merge_requests", FIXTURE, host="mock-gitlab")
        assert mrs == [], mrs

        # Orchestrator retry recovers and merges one tests-only MR.
        final = wait_job(job_id)
        assert final["status"] == "succeeded", final
        assert final["attempt"] == 2, final
        assert final["usage"]["tokens"] > 0 and final["usage"]["cost_usd"] > 0, final
        steps, actions = job_steps_and_actions(job_id)
        assert [step["name"] for step in steps] == [
            "analyze",
            "generate",
            "verify",
            "publish_commit",
            "publish_mr",
            "publish_merge",
        ], steps
        keys = [action["idempotency_key"] for action in actions]
        assert keys == [
            f"unit-tests:101:{final['input_version']}:commit",
            f"unit-tests:101:{final['input_version']}:mr",
            f"unit-tests:101:{final['input_version']}:merge",
        ], keys
        assert all(action["status"] == "succeeded" for action in actions), actions
        verify = next(step for step in steps if step["name"] == "verify")
        output = verify["output"]
        assert output["passed"] is True and output["check_name"] == "unit_tests_check", output
        assert output["effectiveness"]["effective"] is True, output
        assert output["effectiveness"]["broken_passed"] is False, output

        _, mrs = http("GET", "http://127.0.0.1:18081/api/v4/projects/101/merge_requests", FIXTURE, host="mock-gitlab")
        assert len(mrs) == 1, mrs
        mr = mrs[0]
        assert mr["state"] == "merged", mr
        expected_branch = f"pemo/unit-tests-{final['input_version'][:8]}"
        assert mr["source_branch"] == expected_branch, mr
        status, test_file = mock_file(101, "main", "tests/test_app.py")
        assert status == 200 and "assert total([1, 2, 3]) == 6" in test_file, (status, test_file)
        main_app = mock_file(101, "main", "src/app.py")[1]
        assert main_app == FIXTURE_APP.read_text(encoding="utf-8"), "production source untouched"
        docs = mock_file(101, "main", "docs/llm/overview.md")[1]
        assert "# Orders service" in docs, "docs unchanged by unit-tests"

        # Unchanged source: trigger after successful run dedupes to no new job/action/MR.
        unchanged = run_trigger()
        assert unchanged["deduped"] is True and unchanged["job_id"] == job_id, unchanged
        _, mrs_after = http("GET", "http://127.0.0.1:18081/api/v4/projects/101/merge_requests", FIXTURE, host="mock-gitlab")
        assert len(mrs_after) == 1, mrs_after

        summary = {
            "input_version": final["input_version"],
            "branch": expected_branch,
            "steps": [step["name"] for step in steps],
            "actions": [action["operation"] for action in actions],
            "effectiveness": output["effectiveness"],
            "usage": final["usage"],
            "attempt": final["attempt"],
            "missing_mapping": missing,
            "stale_mapping": stale,
            "outage": {
                "status": outage["status"],
                "error": outage["error"]["code"],
                "usage": outage["usage"],
            },
            "unchanged_deduped": unchanged["deduped"],
            "mr_state": mr["state"],
        }
        print(json.dumps(summary, indent=2))
        print("unit-tests compose ok")
        return 0
    finally:
        if not args.keep:
            compose(["down", "-v", "--remove-orphans"], timeout=60)


if __name__ == "__main__":
    sys.exit(main())
