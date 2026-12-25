#!/usr/bin/env python3
"""Measure runner SDK cold start, RSS and binary size with a fake orchestrator."""
from __future__ import annotations

import argparse
import http.server
import json
import os
import subprocess
import sys
import tempfile
import threading
import time
import uuid
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]

SIMPLE_RECIPE = """recipe_version: 1
name: measure
version: 1.0.0
target: {type: repository, required_fields: [key]}
input_version: {algorithm: sha256, paths: ["src/**"], output_paths: []}
steps:
  - name: sleep
    seq: 1
    kind: sandbox
    command: [python3, "-c", "import time; time.sleep(1)"]
    working_dir: /workspace
    timeout_sec: 10
    input: {type: object, properties: {}}
    output:
      type: object
      properties:
        exit_code: {type: integer}
        log_artifact: {type: string}
"""


class State:
    def __init__(self):
        self.first_request_at: float | None = None
        self.job_id = str(uuid.uuid4())
        self.job_token = "fake-job-token"
        self.steps: list[dict] = []
        self.artifacts: dict[str, dict] = {}
        self.completed = False


def make_handler(state: State):
    class Handler(http.server.BaseHTTPRequestHandler):
        def reply(self, status, body):
            data = json.dumps(body).encode()
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

        def do_GET(self):
            if state.first_request_at is None:
                state.first_request_at = time.perf_counter()
            if self.path == f"/v1/jobs/{state.job_id}":
                self.reply(200, {
                    "job": {
                        "id": state.job_id,
                        "recipe": "measure",
                        "target": {"type": "repository", "key": "101", "service": "orders-service"},
                        "input_version": "measure-v1",
                        "status": "running",
                        "attempt": 1,
                        "budget": {"max_turns": 4, "max_tokens": 4000, "max_cost_usd": 1.0, "deadline_sec": 600},
                        "usage": {"turns": 0, "tokens": 0, "cost_usd": 0.0},
                        "trace_id": "0" * 32,
                    },
                    "lease": {"owner": "runner-measure-a1"},
                    "steps": state.steps,
                })
            else:
                self.reply(404, {"error": {"code": "not_found", "message": "missing", "retryable": False, "retry_after_ms": 0}})

        def do_POST(self):
            length = int(self.headers.get("Content-Length", "0"))
            body = json.loads(self.rfile.read(length) or b"{}")
            if self.path.endswith("/heartbeat"):
                self.reply(200, {"lease_expires_at": "2099-01-01T00:00:00Z", "remaining_budget": {}})
            elif self.path.endswith("/steps"):
                state.steps.append(body)
                self.reply(201, {"saved": True, "replayed": False, "step": body})
            elif self.path.endswith("/artifacts"):
                artifact_id = str(uuid.uuid4())
                state.artifacts[artifact_id] = body
                self.reply(201, {
                    "artifact_id": artifact_id,
                    "size_bytes": body["size_bytes"],
                    "sha256": body["sha256"],
                    "expires_at": "2099-01-01T00:00:00Z",
                })
            elif self.path.endswith("/complete"):
                state.completed = True
                self.reply(200, {"status": "succeeded"})
            elif self.path.endswith("/fail"):
                self.reply(200, {"status": "failed"})
            else:
                self.reply(404, {"error": {"code": "not_found", "message": "missing", "retryable": False, "retry_after_ms": 0}})

    return Handler


def rss_kib(pid: int) -> int:
    try:
        for line in Path(f"/proc/{pid}/status").read_text().splitlines():
            if line.startswith("VmRSS:"):
                return int(line.split()[1])
    except OSError:
        return 0
    return 0


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", default=str(ROOT / "target/release/pemo-runner"))
    args = parser.parse_args()
    binary = Path(args.binary)
    if not binary.is_file():
        raise SystemExit(f"missing {binary}; run cargo build --release -p pemo-runner")
    state = State()
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), make_handler(state))
    port = server.server_address[1]
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    workspace = tempfile.mkdtemp(prefix="pemo-runner-measure-")
    recipe_path = Path(workspace) / "measure.yaml"
    recipe_path.write_text(SIMPLE_RECIPE, encoding="utf-8")
    env = os.environ.copy()
    env.update({
        "PEMO_ORCHESTRATOR_URL": f"http://127.0.0.1:{port}",
        "PEMO_JOB_ID": state.job_id,
        "PEMO_JOB_TOKEN": state.job_token,
        "PEMO_RECIPE_FILE": str(recipe_path),
        "PEMO_WORKSPACE": workspace,
        "PEMO_HEARTBEAT_MS": "60000",
    })
    started = time.perf_counter()
    proc = subprocess.Popen([str(binary)], env=env, cwd=ROOT, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    peak_rss = 0
    while proc.poll() is None:
        peak_rss = max(peak_rss, rss_kib(proc.pid))
        time.sleep(0.01)
    elapsed_ms = (time.perf_counter() - started) * 1000.0
    stderr = proc.stderr.read().decode() if proc.stderr else ""
    server.shutdown()
    if proc.returncode != 0:
        raise SystemExit(f"runner failed: {stderr}")
    if not state.completed or len(state.steps) != 1:
        raise SystemExit(f"runner did not complete normally: steps={len(state.steps)} {stderr}")
    if state.first_request_at is None:
        raise SystemExit("runner never contacted the orchestrator")
    summary = {
        "binary_bytes": binary.stat().st_size,
        "cold_start_ms": round((state.first_request_at - started) * 1000.0, 1),
        "run_ms": round(elapsed_ms, 1),
        "peak_rss_kib": peak_rss,
        "steps_saved": len(state.steps),
        "artifacts_saved": len(state.artifacts),
    }
    print(json.dumps(summary, indent=2))
    print("runner measure ok")
    return 0


if __name__ == "__main__":
    sys.exit(main())
