# Dalla radice della repo: docker build -f deploy/Dockerfile -t relay .
FROM rust:1-slim-bookworm AS build
RUN rustup target add wasm32-unknown-unknown && cargo install wasm-bindgen-cli --version 0.2.130 --locked
WORKDIR /src
COPY . .
RUN sh scripts/web.sh && cargo build --release --locked -p relay --bin relay
RUN mkdir /data

FROM gcr.io/distroless/cc-debian12:nonroot
COPY --from=build /src/target/release/relay /relay
COPY --from=build --chown=nonroot:nonroot /data /data
EXPOSE 7878 7878/udp 7879/udp
ENTRYPOINT ["/relay"]
