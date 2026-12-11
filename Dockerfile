FROM rust:1.100.1-slim-trixie AS build
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p oxitrace-cli --no-default-features

FROM debian:trixie-20261123-slim
COPY --from=build /src/target/release/oxt /usr/local/bin/oxt
WORKDIR /work
ENTRYPOINT ["oxt"]
