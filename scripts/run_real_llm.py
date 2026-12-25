#!/usr/bin/env python3
"""Run PeMo live-LLM tests/commands using DeepSeek credentials from env or local ~/.omp.

Never prints or persists API keys to stdout, stderr, files, or git.
Usage:
    python3 -B scripts/run_real_llm.py              # runs `blood test` with PEMO_REAL_LLM=1
    python3 -B scripts/run_real_llm.py blood test -k "real LLM"
"""

import json
import os
import sqlite3
import subprocess
import sys


def load_omp_deepseek_key() -> str:
    db_path = os.path.expanduser(os.environ.get("OMP_AGENT_DB", "~/.omp/agent/agent.db"))
    if not os.path.isfile(db_path):
        return ""
    con = sqlite3.connect(f"file:{db_path}?mode=ro", uri=True)
    try:
        row = con.execute(
            "SELECT data FROM auth_credentials "
            "WHERE provider = 'deepseek' AND disabled_cause IS NULL "
            "ORDER BY id DESC LIMIT 1"
        ).fetchone()
    finally:
        con.close()
    if not row or not row[0]:
        return ""
    payload = json.loads(row[0])
    key = payload.get("key", "")
    return key.strip() if isinstance(key, str) else ""


def main() -> int:
    api_key = (
        os.environ.get("PEMO_LLM_API_KEY", "").strip()
        or os.environ.get("DEEPSEEK_API_KEY", "").strip()
        or os.environ.get("ZAI_API_KEY", "").strip()
        or load_omp_deepseek_key()
    )
    if not api_key:
        sys.stderr.write(
            "run_real_llm: provider_auth_missing (set PEMO_LLM_API_KEY/DEEPSEEK_API_KEY "
            "or configure deepseek in ~/.omp/agent/agent.db)\n"
        )
        return 2

    env = os.environ.copy()
    blood_bin = os.path.expanduser("~/.blood/bin")
    if os.path.isdir(blood_bin) and blood_bin not in env.get("PATH", ""):
        env["PATH"] = f"{blood_bin}:{env.get('PATH', '')}"
    if not env.get("JAVA_HOME") and os.path.isdir("/opt/homebrew/opt/openjdk@21"):
        env["JAVA_HOME"] = "/opt/homebrew/opt/openjdk@21"

    env["PEMO_REAL_LLM"] = "1"
    env["PEMO_LLM_API_KEY"] = api_key
    env.setdefault("PEMO_LLM_BASE_URL", "https://api.deepseek.com/v1")
    env.setdefault("PEMO_LLM_MODEL", "deepseek-flash")

    cmd = sys.argv[1:] if len(sys.argv) > 1 else ["blood", "test"]
    res = subprocess.run(cmd, env=env, check=False)
    return res.returncode


if __name__ == "__main__":
    raise SystemExit(main())
