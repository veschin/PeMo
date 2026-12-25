#!/usr/bin/env python3
"""P1 Compose acceptance for llm-docs: provider fault injection, dashboards and trace chain."""
from __future__ import annotations

import argparse
import json
import sys
import time
from pathlib import Path
from typing import Any

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

from llm_docs_compose import (
    FIXTURE,
    TRIGGER,
    compose,
    http,
    psql,
    trigger_once,
    wait_health,
)


def job_snapshot(job_id: str) -> dict[str, Any]:
    row = psql(
        "SELECT row_to_json(j)::text FROM (SELECT status, attempt, error, usage, "
        "input_version, trace_id, finished_at FROM core.jobs "
        f"WHERE id='{job_id}') j;"
    )
    return json.loads(row) if row else {}


def dashboard() -> dict[str, Any]:
    status, body = http("GET", "http://127.0.0.1:19000/v1/dashboard", TRIGGER)
    assert status == 200, (status, body)
    return body


def dashboard_job(body: dict[str, Any], job_id: str) -> dict[str, Any]:
    for job in body.get("recent_jobs", []):
        if job.get("id") == job_id:
            return job
    raise AssertionError(f"job {job_id} missing from dashboard: {body}")


def trace(job_id: str) -> dict[str, Any]:
    status, body = http("GET", f"http://127.0.0.1:19000/v1/jobs/{job_id}/trace", TRIGGER)
    assert status == 200, (status, body)
    return body


def mock_github(path: str, ref_branch: str | None = None) -> tuple[int, Any]:
    url = f"http://127.0.0.1:18081{path}"
    if ref_branch is not None:
        url += f"?ref={ref_branch}"
    return http("GET", url, FIXTURE, host="mock-gitlab")


def container_telemetry(service: str, path: str) -> list[dict[str, Any]]:
    result = compose(["exec", "-T", service, "cat", path], timeout=20)
    assert result.returncode == 0, (service, result.stderr)
    rows = []
    for line in result.stdout.splitlines():
        if line.strip():
            rows.append(json.loads(line))
    return rows


def spans(rows: list[dict[str, Any]]) -> list[dict[str, Any]]:
    return [row["span"] for row in rows if row.get("kind") == "span"]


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

        # Default configuration has no injected fault: mock LLM provider responds normally.
        status, models = http(
            "GET", "http://127.0.0.1:18081/v1/models", FIXTURE, host="mock-llm"
        )
        assert status == 200, (status, models)

        # Inject two provider failures: attempt 1 and 2 fail, attempt 3 succeeds.
        status, injected = http(
            "POST",
            "http://127.0.0.1:18081/_admin/injection",
            FIXTURE,
            {"fail": {"host": "mock-llm", "count": 2, "status": 503}},
            host="mock-llm",
        )
        assert status == 200, (status, injected)

        triggered = trigger_once()
        assert triggered["deduped"] is False, triggered
        job_id = triggered["job_id"]

        failure_snapshot: dict[str, Any] | None = None
        failure_dashboard: dict[str, Any] | None = None
        final_snapshot: dict[str, Any] | None = None
        deadline = time.time() + 45
        while time.time() < deadline:
            snapshot = job_snapshot(job_id)
            if (
                failure_snapshot is None
                and snapshot.get("status") == "queued"
                and (snapshot.get("error") or {}).get("code") == "upstream_unavailable"
            ):
                failure_snapshot = snapshot
                error = snapshot["error"]
                assert error["retryable"] is True, snapshot
                assert snapshot["usage"].get("tokens", 0) == 0, snapshot
                assert snapshot["usage"].get("cost_usd", 0.0) == 0.0, snapshot
                board = dashboard()
                job_view = dashboard_job(board, job_id)
                assert job_view["status"] == "queued", job_view
                assert job_view["trace_id"] == snapshot["trace_id"], job_view
                assert job_view["error"]["code"] == "upstream_unavailable", job_view
                assert job_view["checks"] == [], job_view
                assert job_view["actions"] == [], job_view
                assert job_view["usage"].get("tokens", 0) == 0, job_view
                failure_dashboard = job_view
                trace_body = trace(job_id)
                assert trace_body["trace_id"] == snapshot["trace_id"], trace_body
                assert [
                    step["name"] for step in trace_body["steps"]
                ] == ["analyze"], trace_body
                branch = f"pemo/llm-docs-{snapshot['input_version'][:8]}"
                branch_status, _ = mock_github(
                    f"/api/v4/projects/101/repository/branches/pemo%2Fllm-docs-{snapshot['input_version'][:8]}"
                )
                assert branch_status == 404, (branch, branch_status)
                status, mrs = mock_github("/api/v4/projects/101/merge_requests")
                assert status == 200 and mrs == [], (status, mrs)
            if snapshot.get("status") == "succeeded":
                final_snapshot = snapshot
                break
            if snapshot.get("status") == "failed":
                raise AssertionError(f"job failed instead of retrying: {snapshot}")
            time.sleep(0.08)
        assert failure_snapshot is not None, "did not observe retryable provider failure state"
        assert failure_dashboard is not None, "failure dashboard snapshot missing"
        assert final_snapshot is not None, "job did not succeed on retry"
        assert final_snapshot["attempt"] == 3, final_snapshot
        assert final_snapshot["trace_id"] == failure_snapshot["trace_id"]
        assert final_snapshot["usage"]["tokens"] > 0, final_snapshot
        assert final_snapshot["usage"]["cost_usd"] > 0.0, final_snapshot
        trace_id = final_snapshot["trace_id"]
        input_version = final_snapshot["input_version"]

        # One fresh docs-only MR merged by the successful attempt.
        status, mrs = mock_github("/api/v4/projects/101/merge_requests")
        assert status == 200 and len(mrs) == 1, (status, mrs)
        mr = mrs[0]
        assert mr["state"] == "merged", mr
        assert mr["source_branch"] == f"pemo/llm-docs-{input_version[:8]}", mr

        board = dashboard()
        rendered = json.dumps(board)
        for forbidden in ("pemo-dev-secret", "pemo-fixture-token", "Bearer", "job_token"):
            assert forbidden not in rendered, f"dashboard leaks {forbidden}"
        job_view = dashboard_job(board, job_id)
        assert job_view["status"] == "succeeded", job_view
        assert job_view["trace_id"] == trace_id, job_view
        assert job_view["usage"]["cost_usd"] > 0.0, job_view
        checks = job_view["checks"]
        assert len(checks) == 1, checks
        assert checks[0]["step"] == "verify"
        assert checks[0]["check_name"] == "docs_check"
        assert checks[0]["passed"] is True
        assert checks[0]["exit_code"] == 0
        actions = job_view["actions"]
        assert len(actions) == 3, actions
        by_operation = {action["operation"]: action for action in actions}
        assert by_operation["create_merge_request"]["external_id"] == "1", actions
        assert by_operation["merge_merge_request"]["external_id"] == "1", actions
        trace_body = trace(job_id)
        assert trace_body["trace_id"] == trace_id, trace_body
        assert [step["name"] for step in trace_body["steps"]] == [
            "analyze",
            "generate",
            "verify",
            "publish_commit",
            "publish_mr",
            "publish_merge",
        ], trace_body
        assert len(trace_body["actions"]) == 3, trace_body

        # Continuous trace chain across orchestrator runner, GitLab connector and LLM connector.
        runner_spans = spans(container_telemetry("orchestrator", "/tmp/runner-telemetry.jsonl"))
        gitlab_spans = spans(container_telemetry("connector-gitlab", "/tmp/telemetry.jsonl"))
        llm_spans = spans(container_telemetry("connector-llm", "/tmp/telemetry.jsonl"))
        assert runner_spans and all(span["trace_id"] == trace_id for span in runner_spans), (
            "runner spans must share job trace_id",
            {span["trace_id"] for span in runner_spans},
            trace_id,
        )
        job_spans = [span for span in runner_spans if span["name"] == "runner.job"]
        assert any(span["attributes"].get("outcome") == "success" for span in job_spans), job_spans
        assert any(span["attributes"].get("outcome") == "error" for span in job_spans), job_spans
        step_spans = [span for span in runner_spans if span["name"] == "runner.step"]
        assert any(
            span["attributes"].get("step.name") == "publish_merge"
            and span["attributes"].get("outcome") == "success"
            for span in step_spans
        ), step_spans
        gitlab_ops = [
            span
            for span in gitlab_spans
            if span.get("attributes", {}).get("connector.operation") == "create_merge_request"
        ]
        assert gitlab_ops and all(span["trace_id"] == trace_id for span in gitlab_ops), gitlab_ops
        llm_ops = [
            span
            for span in llm_spans
            if span.get("attributes", {}).get("connector.operation") == "chat_completions"
        ]
        assert llm_ops and all(span["trace_id"] == trace_id for span in llm_ops), llm_ops

        summary = {
            "job_id": job_id,
            "trace_id": trace_id,
            "failure_status": failure_snapshot["status"],
            "failure_error": failure_snapshot["error"]["code"],
            "failure_usage": failure_snapshot["usage"],
            "failure_dashboard": {
                "status": failure_dashboard["status"],
                "checks": failure_dashboard["checks"],
                "actions": failure_dashboard["actions"],
            },
            "final_attempt": final_snapshot["attempt"],
            "usage": final_snapshot["usage"],
            "mr_iid": mr["iid"],
            "mr_state": mr["state"],
            "checks": checks,
            "actions": [
                {
                    "operation": action["operation"],
                    "external_id": action["external_id"],
                    "status": action["status"],
                }
                for action in actions
            ],
            "trace_spans": {
                "runner": len(runner_spans),
                "gitlab_operations": len(gitlab_ops),
                "llm_operations": len(llm_ops),
            },
        }
        print(json.dumps(summary, indent=2))
        print("llm-docs p1 compose ok")
        return 0
    finally:
        if not args.keep:
            compose(["down", "-v", "--remove-orphans"], timeout=60)


if __name__ == "__main__":
    sys.exit(main())
