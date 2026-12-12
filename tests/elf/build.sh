#!/bin/sh
set -eu
cd "$(dirname "$0")/../.."
fw=${H7_FW_DIR:-../H743ZI2}
mkdir -p target/fixture
arm-none-eabi-gcc -mcpu=cortex-m7 -mthumb -Og -g3 -ffunction-sections -nostdlib -Wl,--gc-sections -Ttests/elf/fixture.ld -I"$fw/app/common" tests/elf/fixture.c "$fw/app/common/crc16.c" -o target/fixture/offline.elf
