# Single-container task runner image for the virtualized pemo-sandbox runtime class.
# One non-root container, python3 for repository checks, no Node/Pi, no secrets.
FROM rust:1.100-slim-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY docs ./docs
COPY crates ./crates
COPY generated ./generated
COPY recipes ./recipes
RUN cargo build --release -p pemo-runner

FROM python:3.9-slim
RUN useradd --uid 65534 --home-dir /nonexistent --shell /usr/sbin/nologin pemo || true
RUN mkdir -p /workspace
COPY --from=build /src/target/release/pemo-runner /usr/local/bin/pemo-runner
COPY --from=build /src/recipes /opt/pemo/recipes
USER 65534:65534
ENV PEMO_WORKSPACE=/workspace
ENTRYPOINT ["/usr/local/bin/pemo-runner"]
