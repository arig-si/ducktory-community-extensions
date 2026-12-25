# syntax=docker/dockerfile:1
FROM rust:1.100.0-slim-trixie AS build
ARG TARGETARCH
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY sdk sdk
COPY extensions extensions
# Every checkout builds in the same target cache, and Cargo tells changed files by their time alone.
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,id=ducktory-community-extensions-target-${TARGETARCH},target=/src/target,sharing=locked \
    find sdk extensions -type f -exec touch {} + \
 && cargo build --locked --release \
 && mkdir /binaries \
 && for extension in extensions/*; do \
      install -m 0755 "target/release/ducktory-${extension#extensions/}" /binaries/ || exit 1; \
    done

FROM debian:trixie-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/*
COPY --from=build /binaries/ /usr/local/bin/
COPY LICENSE NOTICE /usr/share/doc/ducktory-community-extensions/
USER 10001:10001
EXPOSE 8080
