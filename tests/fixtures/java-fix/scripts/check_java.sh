#!/usr/bin/env sh
set -eu
mkdir -p build/classes
javac -d build/classes src/main/java/com/demo/Payments.java
