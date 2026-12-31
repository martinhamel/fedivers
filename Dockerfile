FROM docker.io/library/rust:1-bookworm AS builder

WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
RUN cargo build --release -p fedivers-server --bin fedivers

FROM docker.io/library/debian:bookworm-slim

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/*

COPY --from=builder /src/target/release/fedivers /usr/local/bin/fedivers

EXPOSE 8080
ENTRYPOINT ["fedivers"]
