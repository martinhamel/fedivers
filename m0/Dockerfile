FROM docker.io/library/rust:1-bookworm AS builder

WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY m0 ./m0
COPY crates ./crates
RUN cargo build --release -p fedivers-m0 --bin fedivers-m0

FROM docker.io/library/debian:bookworm-slim

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/*

COPY --from=builder /src/target/release/fedivers-m0 /usr/local/bin/fedivers-m0

EXPOSE 8080
ENTRYPOINT ["fedivers-m0"]
