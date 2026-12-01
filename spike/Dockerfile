FROM rust:1-bookworm AS builder

WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY spike ./spike
RUN cargo build --release -p fedivers-spike --bin fedivers-spike

FROM debian:bookworm-slim

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/*

COPY --from=builder /src/target/release/fedivers-spike /usr/local/bin/fedivers-spike

EXPOSE 8080
ENTRYPOINT ["fedivers-spike"]
