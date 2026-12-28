FROM rust:bookworm@sha256:ee8a3230f0354f37138a93947f3e75893448215e160623e125340aa2da114b1d AS build
WORKDIR /build
COPY Cargo.toml Cargo.lock ./
COPY src src
RUN cargo build --release --locked -j 2
FROM debian:bookworm-slim@sha256:8fc23199a66929a35c183c2592c022cd5a99f07fd512fc0e1b9cee4b7329fe2c
COPY --from=build /build/target/release/penelope-relay /usr/local/bin/penelope-relay
USER 65532:65532
ENTRYPOINT ["/usr/local/bin/penelope-relay"]
