FROM rust:1.100-slim-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
RUN cargo build --release -p pemo-runner-stub

FROM debian:bookworm-slim
RUN useradd --uid 65534 --home-dir /nonexistent --shell /usr/sbin/nologin pemo || true
COPY --from=build /src/target/release/pemo-runner-stub /usr/local/bin/pemo-runner-stub
USER 65534:65534
ENTRYPOINT ["/usr/local/bin/pemo-runner-stub"]
