#!/usr/bin/env python3
"""Kubernetes acceptance for the unit-test generator on mocks (k3d)."""
from __future__ import annotations

import argparse
import json
import sys
import time
import urllib.parse
from pathlib import Path
from typing import Any

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

from llm_docs_k8s import (
    FIXTURE,
    NAMESPACE,
    NS_MOCKS,
    ROOT,
    kubectl,
    mock_request,
    orchestrator_python,
    psql,
    run,
    wait_rollout,
)

FIXTURE_APP = ROOT / "tests/fixtures/llm-docs/src/app.py"
TRIGGER_ENV = {
    "PEMO_RECIPE": "unit-tests",
    "PEMO_ORCHESTRATOR_URL": "http://orchestrator:9000",
    "PEMO_CONNECTOR_GITLAB_URL": "http://connector-gitlab:8080",
    "PEMO_INTERNAL_SECRET": "pemo-dev-secret",
    "PEMO_TRIGGER_TOKEN": "pemo-trigger-token",
    "PEMO_SERVICE_MAPPINGS": "orders-service=101,payments-api=102",
}


def trigger_job(name: str) -> dict[str, Any]:
    run(["kubectl", "delete", "job", name, "-n", NAMESPACE, "--ignore-not-found", "--wait=true"], timeout=60, check=False)
    kubectl("create", "job", "--from=cronjob/pemo-scheduler-unit-tests", name, "-n", NAMESPACE)
    kubectl("wait", "--for=condition=complete", f"job/{name}", "-n", NAMESPACE, "--timeout=60s", timeout=70)
    logs = kubectl("logs", f"job/{name}", "-n", NAMESPACE)
    lines = [line for line in logs.splitlines() if line.strip().startswith("{")]
    if not lines:
        raise AssertionError(f"no trigger summary in logs: {logs}")
    return json.loads(lines[-1])


def trigger_exec(overrides: dict[str, str]) -> dict[str, Any]:
    env_args: list[str] = []
    merged = {**TRIGGER_ENV, **overrides}
    for key, value in merged.items():
        env_args += [f"{key}={value}"]
    output = kubectl(
        "exec", "deploy/orchestrator", "-n", NAMESPACE, "--",
        "env", *env_args, "/usr/local/bin/pemo-trigger", "--once",
        timeout=40,
    )
    lines = [line for line in output.splitlines() if line.strip().startswith("{")]
    if not lines:
        raise AssertionError(f"no exec trigger summary: {output}")
    return json.loads(lines[-1])


def job_snapshot(job_id: str) -> dict[str, Any]:
    raw = psql(
        "SELECT json_build_object('status',status,'attempt',attempt,'error',error,'usage',usage,"
        f"'input_version',input_version)::text FROM core.jobs WHERE id='{job_id}';"
    )
    return json.loads(raw) if raw else {}


def wait_job(job_id: str, timeout: float = 90.0) -> dict[str, Any]:
    deadline = time.time() + timeout
    last: dict[str, Any] = {}
    while time.time() < deadline:
        last = job_snapshot(job_id)
        if last.get("status") in ("succeeded", "failed", "cancelled"):
            return last
        time.sleep(0.4)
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


def job_count() -> int:
    return int(psql("SELECT count(*) FROM core.jobs;"))


def mock_admin_injection(host: str, count: int, status: int) -> None:
    code = f"""
import json, urllib.request
body = json.dumps({{"fail": {{"host": "{host}", "count": {count}, "status": {status}}}}}).encode()
req = urllib.request.Request("http://{host}:8080/_admin/injection", data=body, method="POST",
    headers={{"Authorization": "Bearer {FIXTURE}", "Content-Type": "application/json"}})
with urllib.request.urlopen(req, timeout=10) as resp:
    print(resp.read().decode())
"""
    orchestrator_python(code)


def mock_file(project: int, branch: str, path: str) -> tuple[int, str]:
    encoded = urllib.parse.quote(path, safe="")
    code = f"""
import base64, json, urllib.request, urllib.error
url = "http://mock-gitlab:8080/api/v4/projects/{project}/repository/files/{encoded}?ref={urllib.parse.quote(branch, safe='')}"
req = urllib.request.Request(url, headers={{"Authorization": "Bearer {FIXTURE}", "PRIVATE-TOKEN": "{FIXTURE}"}})
try:
    with urllib.request.urlopen(req, timeout=10) as resp:
        data = json.loads(resp.read().decode())
        print(json.dumps({{"status": resp.status, "content": base64.b64decode(data.get("content", "")).decode("utf-8", "replace")}}))
except urllib.error.HTTPError as exc:
    print(json.dumps({{"status": exc.code, "content": exc.read().decode()}}))
"""
    return payload_file(orchestrator_python(code))


def payload_file(out: str) -> tuple[int, str]:
    data = json.loads(out)
    return int(data["status"]), data["content"]


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--skip-import", action="store_true")
    args = parser.parse_args()
    if not args.skip_import:
        run(
            [
                "k3d", "image", "import", "-c", "pemo",
                "pemo-orchestrator:dev",
                "pemo-connectors:dev",
                "pemo-mocks:dev",
                "pemo/runner-llm-docs:dev",
                "pemo/runner-unit-tests:dev",
            ],
            timeout=300,
        )
    kubectl("apply", "-f", str(ROOT / "deploy/k8s/mocks.yaml"))
    kubectl("rollout", "restart", "deployment/mock-suite", "-n", NS_MOCKS)
    kubectl("rollout", "status", "deploy/mock-suite", "-n", NS_MOCKS, "--timeout=60s", timeout=70)
    run(["kubectl", "delete", "namespace", NAMESPACE, "--ignore-not-found", "--wait=true"], timeout=120, check=False)
    while kubectl("get", "namespace", NAMESPACE, "--ignore-not-found", check=False).strip():
        time.sleep(0.5)
    kubectl("apply", "-f", str(ROOT / "deploy/k8s/pemo.yaml"))
    for name in ("postgres", "orchestrator", "connector-gitlab", "connector-llm"):
        wait_rollout(name)
    orchestrator_python("""
import urllib.request
req = urllib.request.Request("http://mock-gitlab:8080/_admin/reset", method="POST",
    headers={"Authorization": "Bearer " + "pemo-fixture-token"})
print(urllib.request.urlopen(req, timeout=10).read().decode())
""")

    # Missing mapping and stale mapping: skipped, no job, no GitLab mutation.
    before = job_count()
    missing = trigger_exec({"PEMO_TARGET_SERVICE": "unknown-service"})
    assert missing.get("recipe") == "unit-tests", missing
    assert missing.get("skipped") is True and missing.get("reason") == "service_mapping_missing", missing
    stale = trigger_exec({"PEMO_SERVICE_MAPPINGS": "orders-service=999"})
    assert stale.get("skipped") is True and stale.get("reason") == "service_mapping_stale", stale
    assert str(stale.get("status")) in ("403", "404", "422"), stale
    assert job_count() == before, "mapping skips must not create jobs"

    # Provider outage: injected once; first trigger creates job, stays queued retryable with zero usage, then retries.
    mock_admin_injection("mock-llm", 1, 503)
    first = trigger_job("pemo-unit-e2e-1")
    assert first.get("deduped") is False and first.get("recipe") == "unit-tests", first
    job_id = first["job_id"]
    outage: dict[str, Any] = {}
    deadline = time.time() + 20
    while time.time() < deadline:
        outage = job_snapshot(job_id)
        error = outage.get("error") or {}
        if outage.get("status") == "queued" and error.get("code") == "upstream_unavailable":
            break
        time.sleep(0.1)
    assert outage.get("status") == "queued", outage
    assert outage["error"]["code"] == "upstream_unavailable" and outage["error"]["retryable"] is True, outage
    assert outage["usage"]["tokens"] == 0 and outage["usage"]["cost_usd"] == 0, outage
    steps, actions = job_steps_and_actions(job_id)
    assert [step["name"] for step in steps] == ["analyze"], steps
    assert actions == [], actions
    assert mock_file(101, "main", "tests/test_app.py")[0] == 404
    mrs = mock_request("GET", "/api/v4/projects/101/merge_requests")
    assert mrs == [], mrs

    final = wait_job(job_id, timeout=120)
    assert final["status"] == "succeeded", final
    assert final["attempt"] == 2, final
    assert final["usage"]["tokens"] > 0 and final["usage"]["cost_usd"] > 0, final
    steps, actions = job_steps_and_actions(job_id)
    assert [step["name"] for step in steps] == [
        "analyze", "generate", "verify", "publish_commit", "publish_mr", "publish_merge"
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

    mrs = mock_request("GET", "/api/v4/projects/101/merge_requests")
    assert len(mrs) == 1, mrs
    mr = mrs[0]
    expected_branch = f"pemo/unit-tests-{final['input_version'][:8]}"
    assert mr["state"] == "merged" and mr["source_branch"] == expected_branch, mr
    status, test_file = mock_file(101, "main", "tests/test_app.py")
    assert status == 200 and "assert total([1, 2, 3]) == 6" in test_file, (status, test_file)
    status, main_app = mock_file(101, "main", "src/app.py")
    assert status == 200 and main_app == FIXTURE_APP.read_text(encoding="utf-8"), "production source untouched"
    status, docs = mock_file(101, "main", "docs/llm/overview.md")
    assert status == 200 and "# Orders service" in docs, "docs unchanged"

    # Unchanged source dedupes: same job id, no extra MR or action.
    unchanged = trigger_job("pemo-unit-e2e-2")
    assert unchanged["deduped"] is True and unchanged["job_id"] == job_id, unchanged
    _, mrs_after = mock_request("GET", "/api/v4/projects/101/merge_requests")
    assert len(mrs_after) == 1, mrs_after

    summary = {
        "job_id": job_id,
        "input_version": final["input_version"],
        "branch": expected_branch,
        "steps": [step["name"] for step in steps],
        "actions": [action["operation"] for action in actions],
        "effectiveness": output["effectiveness"],
        "usage": final["usage"],
        "attempt": final["attempt"],
        "outage": {
            "status": outage["status"],
            "error": outage["error"]["code"],
            "usage": outage["usage"],
        },
        "missing_mapping": missing,
        "stale_mapping": stale,
        "unchanged_deduped": unchanged["deduped"],
        "mr_state": mr["state"],
    }
    print(json.dumps(summary, indent=2))
    print("unit-tests k8s ok")
    return 0


if __name__ == "__main__":
    sys.exit(main())
