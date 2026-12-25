# Dedicated llm-docs task runner image for rust.
# One non-root container, one batch snapshot, builtin docs verification, no Node/Pi/secrets.
FROM rust:1.100-slim-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY docs ./docs
COPY crates ./crates
COPY generated ./generated
COPY recipes ./recipes
RUN cargo build --release -p pemo-runner

FROM rust:1.100-slim-bookworm
RUN mkdir -p /workspace
COPY --from=build /src/target/release/pemo-runner /usr/local/bin/pemo-runner
COPY --from=build /src/recipes /opt/pemo/recipes
USER 65534:65534
ENV PEMO_WORKSPACE=/workspace
ENTRYPOINT ["/usr/local/bin/pemo-runner"]
