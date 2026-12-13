#!/bin/sh
# Собрать Rust-фикстуру ELF для `cargo test -- --ignored offline_rust_m7`.
# Нужен target: rustup target add thumbv7em-none-eabihf
set -eu
cd "$(dirname "$0")/../.."
cargo build --release --target thumbv7em-none-eabihf \
  --manifest-path tests/rust_elf/Cargo.toml --target-dir target/rust_fixture
