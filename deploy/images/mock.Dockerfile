FROM rust:1.100-slim-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY tests/fixtures ./tests/fixtures
COPY info/versions ./info/versions
RUN cargo build --release -p pemo-mocks

FROM debian:bookworm-slim
RUN useradd --uid 65534 --home-dir /nonexistent --shell /usr/sbin/nologin pemo || true
COPY --from=build /src/target/release/pemo-mocks /usr/local/bin/pemo-mocks
USER 65534:65534
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/pemo-mocks"]
