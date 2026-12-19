FROM --platform=$BUILDPLATFORM rust:1.100.1-trixie@sha256:197e079cca950a0a98a9f397bc58ba4a2f5880904437a92cd43c02bf42245401 AS builder

WORKDIR /app
# OverlayFS can reject directory renames during rustup component installation.
ENV RUSTUP_PERMIT_COPY_RENAME=1

ARG BUILDARCH TARGETOS TARGETARCH
RUN set -eu; \
    case "$TARGETOS/$TARGETARCH" in \
      linux/amd64) target=x86_64-unknown-linux-gnu ;; \
      linux/arm64) target=aarch64-unknown-linux-gnu ;; \
      *) echo "Unsupported target: $TARGETOS/$TARGETARCH" >&2; exit 1 ;; \
    esac; \
    if [ "$BUILDARCH" != "$TARGETARCH" ]; then \
      apt-get update; \
      apt-get install -y --no-install-recommends "crossbuild-essential-$TARGETARCH"; \
      rm -rf /var/lib/apt/lists/*; \
      rustup target add "$target"; \
    fi; \
    printf '%s\n' "$target" > /rust-target

RUN set -eu; \
    case "$BUILDARCH" in \
      amd64) arch=x86_64; checksum=3ad1e94ea1e63d69d1961f4fb15ccbbe9575d906111f96d2cb4dce6df48f71b4 ;; \
      arm64) arch=aarch64; checksum=eb4d9ff6ebd2518152a8308729431a04b3836e71d2bd5ead7aea69f91a71162e ;; \
      *) echo "Unsupported builder: $BUILDARCH" >&2; exit 1 ;; \
    esac; \
    name="cargo-about-0.9.3-$arch-unknown-linux-musl"; \
    curl -fsSL "https://github.com/EmbarkStudios/cargo-about/releases/download/0.9.3/$name.tar.gz" -o /tmp/cargo-about.tar.gz; \
    echo "$checksum  /tmp/cargo-about.tar.gz" | sha256sum -c -; \
    tar -xzf /tmp/cargo-about.tar.gz -C /usr/local/bin --strip-components=1 "$name/cargo-about"; \
    rm /tmp/cargo-about.tar.gz; \
    rustup component add rust-docs

COPY Cargo.toml Cargo.lock ./
RUN mkdir src && touch src/main.rs && cargo fetch --locked

COPY about.toml licenses.hbs ./
RUN set -eu; \
    mkdir -p /out/root/data /out/rust-licenses; \
    chmod 0775 /out/root/data; \
    cargo about generate --frozen --fail -o /out/THIRD-PARTY-LICENSES licenses.hbs; \
    docs="$(rustc --print sysroot)/share/doc/rust"; \
    cp -r "$docs/COPYRIGHT-library.html" "$docs/licenses" /out/rust-licenses/

COPY src/ ./src/

ARG VERSION=dev
RUN --mount=type=cache,id=rust-target-${BUILDARCH}-${TARGETARCH},target=/app/target,sharing=locked \
    set -eu; \
    target="$(cat /rust-target)"; \
    if [ "$BUILDARCH" != "$TARGETARCH" ]; then \
      linker="${target%-unknown-linux-gnu}-linux-gnu-gcc"; \
      target_env="$(printf '%s' "$target" | tr '-' '_')"; \
      cargo_target="$(printf '%s' "$target_env" | tr '[:lower:]' '[:upper:]')"; \
      export "CARGO_TARGET_${cargo_target}_LINKER=$linker" \
             "CC_${target_env}=$linker" "AR_${target_env}=${linker%gcc}ar"; \
    fi; \
    find src -type f -exec touch {} +; \
    BRIDGE_VERSION="$VERSION" cargo build --locked --offline --release --target "$target"; \
    cp "target/$target/release/server" /server

FROM gcr.io/distroless/cc-debian13:nonroot@sha256:147226966a55b5d45e282d5c504872f2b0abcc2ef2a3a7eba44f8e175f872bdd

COPY --from=builder /server /server
COPY LICENSE NOTICE /
COPY --from=builder /out/THIRD-PARTY-LICENSES /THIRD-PARTY-LICENSES
COPY --from=builder /out/rust-licenses /rust-licenses
COPY Cargo.lock /usr/share/sonarr-anime-bridge/Cargo.lock
COPY --from=builder --chown=65532:65532 /out/root/ /

EXPOSE 8080

VOLUME ["/data"]

HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
  CMD ["/server", "--healthcheck"]

ENTRYPOINT ["/server"]
