#!/bin/sh
set -eu

rust_version=$(python3 scripts/tool_pins.py rust-version)
rustup toolchain install "$rust_version" --profile minimal --no-self-update
target=$(rustup run "$rust_version" rustc --print host-tuple)
export CARGO_TARGET_DIR="$RUNNER_TEMP/fixture-target"
# A recovered release may not have a dynamic loader.
RUSTFLAGS='-C target-feature=+crt-static' rustup run "$rust_version" cargo build \
    --release --locked --manifest-path testdata/runtime-fixture/Cargo.toml --target "$target"
mv "$CARGO_TARGET_DIR/$target/release/runtime-fixture" "$RUNNER_TEMP/runtime-fixture"
