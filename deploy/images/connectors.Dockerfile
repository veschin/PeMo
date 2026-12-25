FROM rust:1.100-slim-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY docs ./docs
COPY crates ./crates
COPY generated ./generated
RUN cargo build --release -p pemo-connector-example -p pemo-connectors

FROM debian:bookworm-slim
RUN useradd --uid 65534 --home-dir /nonexistent --shell /usr/sbin/nologin pemo || true
COPY --from=build /src/target/release/connector-gitlab /usr/local/bin/connector-gitlab
COPY --from=build /src/target/release/connector-llm /usr/local/bin/connector-llm
USER 65534:65534
EXPOSE 8080
CMD ["/usr/local/bin/connector-gitlab"]
