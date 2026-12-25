FROM rust:1.100-slim-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY docs ./docs
COPY crates ./crates
COPY generated ./generated
COPY recipes ./recipes
RUN cargo build --release -p pemo-orchestrator -p pemo-runner -p pemo-trigger

FROM python:3.9-slim
RUN useradd --uid 65534 --home-dir /nonexistent --shell /usr/sbin/nologin pemo || true
RUN mkdir -p /workspace /opt/pemo/recipes
COPY --from=build /src/target/release/pemo-orchestrator /usr/local/bin/pemo-orchestrator
COPY --from=build /src/target/release/pemo-runner /usr/local/bin/pemo-runner
COPY --from=build /src/target/release/pemo-trigger /usr/local/bin/pemo-trigger
COPY --from=build /src/recipes /opt/pemo/recipes
COPY deploy/images/orchestrator-entrypoint.sh /usr/local/bin/pemo-entrypoint.sh
RUN chmod +x /usr/local/bin/pemo-entrypoint.sh \
    && pip install --no-cache-dir pytest==8.3.4 \
    && python3 -c "import urllib.request, os; urllib.request.urlretrieve('https://dl.k8s.io/release/v1.30.4/bin/linux/amd64/kubectl','/usr/local/bin/kubectl'); os.chmod('/usr/local/bin/kubectl', 0o755)"
USER 65534:65534
EXPOSE 9000
ENTRYPOINT ["/usr/local/bin/pemo-entrypoint.sh"]
