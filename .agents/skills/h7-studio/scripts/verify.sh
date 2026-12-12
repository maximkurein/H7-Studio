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
git -c core.whitespace=cr-at-eol diff --check
