#!/bin/sh
set -eu
cd "${1:-.}"
test -f vboard/hal_mock.c && grep -q '^name = "h7-studio"' Cargo.toml || {
    echo 'Укажите каталог H7-Studio первым аргументом.' >&2
    exit 2
}
fw=${H7_FW_DIR:-../H743ZI2}
test -f "$fw/app/app_main.c" || { echo 'Задайте H7_FW_DIR с app/app_main.c' >&2; exit 2; }
H7_FW_DIR=$(cd "$fw" && pwd -P)
export H7_FW_DIR
for tool in cargo arm-none-eabi-gcc arm-none-eabi-objdump; do
    command -v "$tool" >/dev/null || { echo "Не найден $tool" >&2; exit 2; }
done
sh tests/elf/build.sh
arm-none-eabi-gcc -std=c11 -Wall -Werror -mcpu=cortex-m7 -mthumb -g -c tools/diagnostics/h7_diag.c -o target/fixture/h7_diag.o
cargo clippy --locked --release --all-targets -- -D warnings
cargo test --locked --release
cargo test --locked --release core::elf::tests::offline_m7 -- --ignored --exact --nocapture
# Rust (1.7.0): фикстура и ELF прототипов, если есть target thumbv7em-none-eabihf.
if rustup target list --installed 2>/dev/null | grep -q thumbv7em-none-eabihf; then
    sh tests/rust_elf/build.sh
    cargo test --locked --release core::elf::rust_fixture::offline_rust_m7 -- --ignored --exact --nocapture
    if test -f "$H7_FW_DIR/rust/superloop/Cargo.toml" && test -f "$H7_FW_DIR/rust/async/Cargo.toml"; then
        (cd "$H7_FW_DIR/rust/superloop" && cargo build --release)
        (cd "$H7_FW_DIR/rust/async" && cargo build --release)
        cargo test --locked --release core::elf::rust_fixture::firmware_rust_elfs -- --ignored --exact --nocapture
    fi
else
    echo 'Пропуск Rust-ELF: rustup target add thumbv7em-none-eabihf' >&2
fi
git -c core.whitespace=cr-at-eol diff --check
