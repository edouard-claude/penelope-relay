FROM rust:bookworm AS build
WORKDIR /build
COPY Cargo.toml Cargo.lock ./
COPY src src
RUN cargo build --release --locked -j 2
FROM debian:bookworm-slim
COPY --from=build /build/target/release/penelope-relay /usr/local/bin/penelope-relay
USER 65532:65532
ENTRYPOINT ["/usr/local/bin/penelope-relay"]
