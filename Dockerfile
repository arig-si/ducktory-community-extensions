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

# The Moli headless browser of the Moli Extension, from its release on GitHub.
FROM scratch AS moli-amd64
ADD --checksum=sha256:ed63ac9dcb83c8a0513fa6f3c5e0bf573eaf7e749555c8fe5dc42b9a48fa0203 \
    https://github.com/lexmount/moli/releases/download/v1.1.37/moli-x86_64-unknown-linux-gnu.tar.gz /moli.tar.gz

FROM scratch AS moli-arm64
ADD --checksum=sha256:a5fba551a2085fab6d5e509ed514934047f28893843574c247399f383b0bf27e \
    https://github.com/lexmount/moli/releases/download/v1.1.37/moli-aarch64-unknown-linux-gnu.tar.gz /moli.tar.gz

FROM moli-${TARGETARCH} AS moli

FROM debian:trixie-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates libfontconfig1 \
 && rm -rf /var/lib/apt/lists/*
RUN --mount=from=moli,source=/moli.tar.gz,target=/moli.tar.gz \
    mkdir /opt/moli && tar -xzf /moli.tar.gz -C /opt/moli --strip-components=1 --no-same-owner
COPY --from=build /binaries/ /usr/local/bin/
COPY LICENSE NOTICE /usr/share/doc/ducktory-community-extensions/
USER 10001:10001
EXPOSE 8080
