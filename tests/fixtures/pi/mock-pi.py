#!/usr/bin/env python3
"""Deterministic Pi RPC subprocess for runner SDK tests."""
import json
import sys
import time


def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()


def read():
    line = sys.stdin.readline()
    if not line:
        sys.exit(0)
    return json.loads(line)


hello = read()
model = hello.get("model", "pemo-chat")
send({"type": "hello_ok", "protocol": "pemo-pi-v1", "pi_version": "mock-1.0"})
prompt = read()
text = ""
for message in prompt.get("messages", []):
    text += str(message.get("content", ""))
prompt_id = prompt.get("id", "prompt")
if "MOCK_PI_CRASH" in text:
    sys.exit(1)
if "MOCK_PI_TIMEOUT" in text:
    time.sleep(60)
    sys.exit(0)
if "MOCK_PI_BADLINE" in text:
    sys.stdout.write("not-json\n")
    sys.stdout.flush()
    sys.stdin.readline()
    sys.exit(0)
send({"type": "reasoning", "id": prompt_id, "content": "mock pi reasoning"})
send({
    "type": "llm_request",
    "id": "m1",
    "request": {
        "model": model,
        "messages": [{"role": "user", "content": text}],
        "tools": prompt.get("tools", []),
    },
})
while True:
    message = read()
    kind = message.get("type")
    if kind == "llm_error":
        send({"type": "done", "id": prompt_id, "content": "{}", "schema_valid": False})
        sys.exit(0)
    if kind == "llm_response":
        content = message["response"]["choices"][0]["message"]["content"]
        send({"type": "done", "id": prompt_id, "content": content, "schema_valid": True})
        sys.stdin.readline()
        sys.exit(0)
