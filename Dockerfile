# syntax=docker/dockerfile:1

FROM node:22-bookworm-slim AS web
WORKDIR /src
COPY package.json package-lock.json LICENSE-APACHE LICENSE-MIT THIRD_PARTY_NOTICES.md ./
COPY licenses licenses
COPY packages/core packages/core
COPY apps/web apps/web
RUN --mount=type=cache,target=/root/.npm npm ci && npm run build

FROM rust:1.100.1-bookworm AS build
# Lower this on a small machine: `--build-arg JOBS=2`.
ARG JOBS=4
# Two systems can be built at once, and one must not pick up the other's program.
ARG TARGETARCH
WORKDIR /src
COPY Cargo.toml Cargo.lock LICENSE-APACHE LICENSE-MIT ./
COPY crates crates
COPY scripts/quality/rust-notices.mjs scripts/quality/rust-notices.mjs
COPY --from=web /src/apps/web/dist apps/web/dist
# Node only runs the script that collects the crates' licences.
COPY --from=web /usr/local/bin/node /usr/local/bin/node
# The C library is linked in, so the image needs none. Naming the target keeps
# that setting away from the programs that only run during the build.
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,id=strimi-target-${TARGETARCH},target=/src/target \
    host="$(rustc --print host-tuple)" \
    && RUSTFLAGS="-C target-feature=+crt-static" CARGO_BUILD_JOBS=${JOBS} \
       cargo build --release --locked --target "$host" -p strimi-server \
    && install -D "target/$host/release/strimi-server" /out/usr/local/bin/strimi-server \
    && node scripts/quality/rust-notices.mjs /out/usr/share/doc/strimi/RUST-THIRD-PARTY-NOTICES.txt "$host" \
    && install -m 644 -t /out/usr/share/doc/strimi LICENSE-APACHE LICENSE-MIT apps/web/dist/third-party-notices.txt \
    && install -d -m 700 /out/data

# Certificates and nothing else: no C library, no shell, no package manager.
FROM gcr.io/distroless/static-debian12:nonroot
COPY --from=build /out/usr /usr
# Private, and owned by the image's own user, so a new volume is too.
COPY --from=build --chown=65532:65532 --chmod=700 /out/data /data
ENV STRIMI_BIND=0.0.0.0:8640 \
    STRIMI_DATA_DIR=/data
USER 65532:65532
VOLUME ["/data"]
EXPOSE 8640
HEALTHCHECK --interval=30s --timeout=5s --start-period=5s CMD ["/usr/local/bin/strimi-server", "healthcheck"]
ENTRYPOINT ["/usr/local/bin/strimi-server"]
CMD ["serve"]
