# Build the API, then copy only the program into a small image with no shell.
FROM rust:1.100-slim-trixie AS build
WORKDIR /src
COPY . .
RUN cargo build --release --locked --package api

FROM gcr.io/distroless/cc-debian13:nonroot
COPY --from=build /src/target/release/api /api
ENTRYPOINT ["/api"]
