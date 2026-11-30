# One Dockerfile for the three Rust deployables:
#   docker build -f infra/docker/rust.Dockerfile --build-arg BIN=ink-api -t inkwild/ink-api .
#   (BIN = ink-api | ink-room | ink-worker)
FROM rust:1.94-bookworm AS build
ARG BIN
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p ${BIN} && cp target/release/${BIN} /app

FROM gcr.io/distroless/cc-debian12:nonroot
COPY --from=build /app /app
USER nonroot
ENTRYPOINT ["/app"]
