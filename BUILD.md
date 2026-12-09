# Сборка H7 Studio

## Что нужно

- Rust stable (1.87+): `curl https://sh.rustup.rs -sSf | sh`
- C-компилятор (Xcode CLT на macOS, MSVC на Windows) для виртуальной платы
- Репозиторий прошивки H743ZI2 рядом: `../H743ZI2` (или переменная `H7_FW_DIR`)
- Для SWD: OpenOCD 0.12+ (`brew install open-ocd`), в нём `target/stm32h7x.cfg`

## Сборка

```bash
cd ~/Project/ProjectSTM/H7-Studio
cargo build --release          # target/release/h7-studio
cargo test                     # 12 тестов, включая прошивку по TCP
cargo clippy --all-targets     # без предупреждений
```

`build.rs` ищет `app/app_main.c` в `$H7_FW_DIR` или `../H743ZI2`. Если не нашёл,
выводит предупреждение и собирает студию без виртуальной платы.

## Настоящая плата

1. Прошить H743ZI2 (см. START.md в репозитории прошивки).
2. Перемычка задаёт роль: X11:25B свободен → БУ `192.168.1.50:50051`,
   на GND → БЗ `192.168.1.51:50052`, дребезг → UNDEFINED `192.168.1.59:50059`.
3. В студии выбрать роль и нажать «Подключиться»; лог — порт ST-Link (`cu.usbmodem*`).

## SWD через OpenOCD

Студия сама запускает OpenOCD (путь в Настройках) и говорит с ним по TCL RPC на `:6667`:

```bash
openocd -f interface/stlink.cfg -f target/stm32h7x.cfg
```

Читаются DBGMCU_IDCODE `0x5C001000` (DEV_ID 0x450), RCC_RSR `0x580244D0`,
GPIOG_IDR `0x58021810` (бит 14 = PG14).

## Скриншоты экранов

```bash
APP_SHOTS=/tmp/shots ./target/release/h7-studio
```

Проходит все экраны в тёмной и светлой теме и сохраняет их в папку.
