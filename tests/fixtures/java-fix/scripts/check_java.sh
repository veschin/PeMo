#!/usr/bin/env bash
set -euo pipefail
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
javac -d "${out}" src/main/java/com/demo/Payments.java
echo "java ok"
