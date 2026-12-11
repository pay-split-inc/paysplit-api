# Build the dependencies, then the API, then copy only the program into a small image
# with no shell.
FROM rust:1.100-slim-trixie AS chef
RUN cargo install cargo-chef --version 0.1.78 --locked
WORKDIR /src

# List the dependencies.
FROM chef AS plan
COPY . .
RUN cargo chef prepare --recipe-path recipe.json

FROM chef AS build
COPY --from=plan /src/recipe.json .
# Compile only those. Docker reuses this until they change.
RUN cargo chef cook --release --locked --package api
COPY . .
RUN cargo build --release --locked --package api

FROM gcr.io/distroless/cc-debian13:nonroot
COPY --from=build /src/target/release/api /api
ENTRYPOINT ["/api"]
