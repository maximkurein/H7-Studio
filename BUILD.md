# Сборка H7 Studio

Как собрать **H7 Studio** под **Windows** (`.exe` + установщик Inno Setup), **macOS** (`.app` + `.dmg`) и **Linux** (нативный бинарник). Это нативное приложение на Rust и egui (`eframe 0.33`): Electron и Node.js нет. Мост для UGCTL (gRPC-сервер на tonic) работает внутри того же процесса.

Все команды ниже выполняются из корня репозитория `H7-Studio`. Версия берётся из поля `version` в [`Cargo.toml`](Cargo.toml) и вшивается в бинарник через `CARGO_PKG_VERSION`. Для `eframe 0.33` нужен Rust **≥ 1.88** (проверено на Rust 1.96 + `stable-msvc`).

Краткая справка по экранам и протоколу — в [README.md](README.md).

## Результаты сборки по ОС

| Платформа | Скрипт / команда | Результат | Нужен ли пользователю Rust? |
|---|---|---|---|
| **Windows** | `powershell -ExecutionPolicy Bypass -File .\build_windows.ps1` | `H7-Studio-vX.Y.Z-windows-x64-setup.exe`, `.zip`, `checksum-windows.txt` | Нет |
| **macOS** | `python3 build_macos.py` (или `--universal`) | `H7-Studio-vX.Y.Z-macos-<arch>.dmg`, `.app.zip`, `checksum.txt` | Нет |
| **Linux** | `cargo build --release` | `target/release/h7-studio` | Нет |
| **Из исходников** | `cargo run --release` | Запуск окна студии без упаковки | Да |

Готовые пакеты складываются в `release/vX.Y.Z/` (папка в `.gitignore` и в git не попадает).

## Требования

| Компонент | Windows | macOS | Linux (Ubuntu / Debian) |
|---|---|---|---|
| **Rust** | `rustup` stable ≥ 1.88, тулчейн **MSVC** (`rustup default stable-msvc`) | `rustup` stable ≥ 1.88 | `rustup` stable ≥ 1.88 |
| **C-компилятор** (для виртуальной платы) | Visual Studio 2022 / Build Tools — компонент «Разработка классических приложений на C++» | Xcode Command Line Tools (`xcode-select --install`) | `build-essential` (`gcc` / `clang`) |
| **Графика и порты** | Встроены в Windows | Встроены в macOS | `pkg-config`, `libudev-dev`, `libxkbcommon-dev`, `libwayland-dev`, `libx11-dev`, `libxcb-shape0-dev`, `libxcb-xfixes0-dev`, `libgl-dev`, `libgtk-3-dev` |
| **Упаковка установщика** | [Inno Setup 6](https://jrsoftware.org/isdl.php) (`ISCC.exe`) | `brew install librsvg` (`rsvg-convert`) + `python3` **≥ 3.11** (`tomllib`) | Не требуется |
| **Иконка** | Вшивается в `build.rs` и `build_windows.ps1` из `assets/icon.png` (Python не нужен) | Генерируется `build_macos.py` из `assets/icon.svg` → `.icns` | Вшивается из `assets/icon.png` |

## Виртуальная плата и `H7_FW_DIR`

`build.rs` при сборке компилирует настоящий C-код `app/` из репозитория прошивки поверх mock-HAL (`vboard/hal_mock.c`) и встраивает виртуальную плату прямо в бинарник студии.

Студия ищет папки `H743ZI2` и `STM32H743` с `app/app_main.c` рядом с проектом или приложением, а также в `ProjectSTM` и `ProjectSTM32` внутри `C:\Project` на Windows и `~/Project` на macOS. Автовыбор сравнивает номера из `app/common/version.h` численно. При равных версиях приоритет у более свежего файла версии.

В «Настройки» → «Папка прошивки» можно оставить «Авто», выбрать найденную папку из списка или ввести путь. При запуске виртуальной платы студия пересобирает её, если выбранные исходники отличаются от загруженных. Кнопка «Пересобрать виртуальную плату» применяет выбор к уже запущенной плате. Для пересборки нужен C-компилятор на компьютере.

`H7_FW_DIR` принудительно указывает папку при сборке студии. Запущенная студия включает этот путь в автоматический поиск. Если при сборке исходников нет, `build.rs` собирает студию с `cfg(no_vboard)`. Виртуальную плату можно собрать из найденных исходников при запуске.

Явное указание пути к прошивке:

- **Windows (PowerShell):**
  ```powershell
  $env:H7_FW_DIR = "C:\Project\ProjectSTM32\H743ZI2"
  cargo build --release
  ```
- **macOS / Linux:**
  ```bash
  H7_FW_DIR=~/Project/ProjectSTM/H743ZI2 cargo build --release
  ```

---

## Windows

### Подготовка (один раз)

1. Установите Rust с тулчейном MSVC и откройте новое окно PowerShell:

   ```powershell
   winget install Rustlang.Rustup
   rustup default stable-msvc
   rustc --version
   cargo --version
   ```

2. Установите Visual Studio 2022 (Community или Build Tools) с нагрузкой **«Разработка классических приложений на C++»** (нужны `cl.exe` для виртуальной платы и компоновщик `link.exe`).
3. Для сборки установщика поставьте [Inno Setup 6](https://jrsoftware.org/isdl.php). Проверка:

   ```powershell
   Test-Path "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe"
   ```

Python и `rsvg-convert` на Windows **не требуются**.

### Запуск из исходников

```powershell
cd C:\Project\H7-Studio
cargo run --release
```

Одиночный exe без установщика: `target\release\h7-studio.exe`. В release-сборке консольное окно скрыто (`windows_subsystem = "windows"`), иконка вшивается из `assets/icon.png` через `build.rs`.

### Сборка установщика и portable zip

Собирается только на Windows:

```powershell
cd C:\Project\H7-Studio
powershell -ExecutionPolicy Bypass -File .\build_windows.ps1
```

Если прошивка лежит в нестандартной папке, можно передать путь параметром `-FwDir`:

```powershell
powershell -ExecutionPolicy Bypass -File .\build_windows.ps1 -FwDir "C:\путь\к\H743ZI2"
```

Скрипт прогоняет `cargo test --locked`, собирает `--release`, упаковывает portable `.zip`, формирует `target\icon.ico` из `assets/icon.png`, вызывает `ISCC.exe` по [`installer.iss`](installer.iss) и считает SHA-256:

```text
release\v1.7.0\
  H7-Studio-v1.7.0-windows-x64-setup.exe   установщик (в %LOCALAPPDATA%\Programs\H7 Studio, без прав администратора)
  H7-Studio-v1.7.0-windows-x64.zip         та же программа без установки
  checksum-windows.txt                     контрольные суммы SHA-256
```

> `build_windows.ps1` и `installer.iss` хранятся в **UTF-8 с BOM и CRLF**, иначе Windows PowerShell 5.1 и Inno Setup искажают кириллицу.

---

## macOS

### Подготовка (один раз)

```bash
xcode-select --install
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
brew install librsvg
rustc --version
python3 --version
rsvg-convert --version
```

`xcode-select --install` даёт C-компилятор, `iconutil`, `codesign`, `hdiutil`, `lipo`. `librsvg` даёт `rsvg-convert` для сборки `icon.icns` из `assets/icon.svg`. Нужен Python **3.11+** (`tomllib`).

### Запуск из исходников

```bash
cd ~/Project/H7-Studio
cargo run --release
```

### Сборка `.app` и `.dmg`

Работает только на Mac:

```bash
cd ~/Project/H7-Studio
python3 build_macos.py                 # архитектура текущего Mac (arm64 или x64)
python3 build_macos.py --universal     # один пакет для Apple Silicon + Intel (lipo)
python3 build_macos.py --open          # открыть папку с результатом после сборки
```

С прошивкой из нестандартной папки:

```bash
H7_FW_DIR=~/Project/ProjectSTM/H743ZI2 python3 build_macos.py --universal
```

Результат (вместо `arm64` будет `x64` или `universal`):

```text
release/v1.7.0/
  H7-Studio-v1.7.0-macos-arm64.dmg
  H7-Studio-v1.7.0-macos-arm64.app.zip
  checksum.txt
```

Приложение подписывается **ad-hoc** (`codesign --sign -`). При первом запуске скачанного `.dmg` macOS может предупредить о неизвестном разработчике — используйте правый клик по `H7 Studio.app` → «Открыть», либо после копирования в «Программы»:

```bash
xattr -dr com.apple.quarantine "/Applications/H7 Studio.app"
```

---

## Linux

### Подготовка (один раз)

Ubuntu / Debian:

```bash
sudo apt update
sudo apt install -y build-essential pkg-config libudev-dev \
  libxkbcommon-dev libwayland-dev libx11-dev libxcb-shape0-dev libxcb-xfixes0-dev \
  libgl-dev libgtk-3-dev
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```

Fedora:

```bash
sudo dnf install -y gcc pkg-config systemd-devel libxkbcommon-devel \
  wayland-devel libX11-devel libxcb-devel mesa-libGL-devel gtk3-devel
```

### Сборка и запуск

```bash
cd ~/Project/H7-Studio
cargo build --release
./target/release/h7-studio
```

Для доступа к ST-Link VCP (`/dev/ttyACM*`) без `root` добавьте пользователя в группу `dialout` (на Arch — `uucp`) и перелогиньтесь:

```bash
sudo usermod -aG dialout "$USER"
```

Для SWD через OpenOCD поставьте пакет `openocd` и udev-правила ST-Link (обычно ставятся вместе с `openocd` или `stlink-tools`).

### Rust-прошивка (`H7_FW_KIND`)

Встроенная виртуальная плата всегда собирается из C `app/`. Для Rust-прошивки (`exp/rust`)
студия собирает плату при запуске: копирует шаблон `vboard/rust/lib.rs` во временную папку,
добавляет path-зависимость на `<прошивка>/rust/ugctl-core` и вызывает `cargo build --release
--offline` (cdylib с тем же C-ABI `vb_*`, что `vboard/vboard.h`). Нужен только cargo; без
`rust/ugctl-core` студия честно сообщает, что Rust-плату собрать не из чего.

`H7_FW_KIND` задаёт вид прошивки по умолчанию: `c` (по умолчанию), `rust-superloop`,
`rust-async`. Настройка «Вид прошивки» в GUI важнее.

```bash
H7_FW_DIR=~/Project/ProjectSTM/H743ZI2 H7_FW_KIND=rust-async cargo build --release
```

Чтобы собрать сами Rust-ELF и Rust-фикстуру тестов, один раз нужен target:

```bash
rustup target add thumbv7em-none-eabihf
```

---

## Тесты, линтер и скриншоты

Команды одинаковы на Windows, macOS и Linux:

```bash
cargo test
cargo clippy --all-targets -- -D warnings
```

- С найденной прошивкой (`H7_FW_DIR`) выполняются **24 теста**, включая прогон реального кода прошивки по TCP во всех трёх ролях (`BU`, `BZ`, `UNDEFINED`) и мост UGCTL (gRPC → студия → виртуальная плата).
- Без прошивки (`no_vboard`) тесты виртуальной платы пропускаются.
- В 1.7.0 всего 51 тест, 3 из них `#[ignore]` (нужны собранные ELF). Rust-плата через cdylib
  (`rust_cdylib_vb_abi`) проверяется, если рядом есть `rust/ugctl-core` (`H7_FW_DIR`,
  `../H743ZI2-rust-studio` или `../H743ZI2`), иначе тест пропускается.
- ELF-тесты с фикстурами:

  ```bash
  sh tests/elf/build.sh          # C: crc16.c из прошивки
  sh tests/rust_elf/build.sh     # Rust: no_std-крейт под thumbv7em-none-eabihf
  (cd ../H743ZI2/rust/superloop && cargo build --release)
  (cd ../H743ZI2/rust/async && cargo build --release)
  H7_FW_DIR=../H743ZI2 cargo test -- --include-ignored
  ```
- Тест моста занимает порты `50171`/`50172` на `127.0.0.1`; скриншот-режим (`APP_SHOTS`) поднимает мост на `50151`/`50152`, чтобы не мешать запущенному UGCTL Server Node.

Автоматический проход всех экранов в тёмной и светлой темах (`NN_View_theme.bmp`, виртуальная плата и мост поднимаются сами). Картинки для README лежат в `docs/screens/` (PNG, ширина 1440):

```bash
# macOS / Linux
APP_SHOTS=target/shots ./target/release/h7-studio
```

```powershell
# Windows (PowerShell)
$env:APP_SHOTS = "target\shots"; .\target\release\h7-studio.exe
```

## Подключение платы и SWD (OpenOCD)

1. Прошейте `H743ZI2` (см. `START.md` в репозитории прошивки).
2. Перемычка PG14 задаёт роль при старте:
   - `X11:25B` свободен → **БУ** `192.168.1.50:50051`
   - `X11:25B` на GND → **БЗ** `192.168.1.51:50052`
   - дребезг → **UNDEFINED** `192.168.1.59:50059`
3. Настройте Ethernet на ПК вручную (`192.168.1.10 / 255.255.255.0`), в студии на экране «Связь» нажмите «Найти плату».
4. Лог USART3 (115200 8N1) — виртуальный COM-порт ST-Link (`COM*` на Windows, `/dev/cu.usbmodem*` на macOS, `/dev/ttyACM*` на Linux).
5. **SWD:** студия сама запускает OpenOCD и общается с ним по TCL RPC на `:6667` (плюс открывает GDB `:3333` для IDE). Читаются `DBGMCU_IDCODE` (`0x5C001000`, `DEV_ID 0x450`), `RCC_RSR` (`0x580244D0`), `GPIOG_IDR` (`0x58021810`, бит 14 = PG14).
   - **Windows:** если установлен STM32CubeIDE (`C:\ST\...`), студия сама находит `st_scripts` и использует `interface/stlink-dap.cfg` + `dapdirect_swd`. Положите `openocd.exe` в `PATH` или укажите полный путь в «Настройках».
   - **macOS:** `brew install open-ocd` (OpenOCD 0.12+, нужен `target/stm32h7x.cfg`).
   - **Linux:** `sudo apt install openocd`.

## Где что лежит после сборки

| Что | Путь |
|---|---|
| Бинарник этой машины | `target/release/h7-studio` (Windows: `target\release\h7-studio.exe`) |
| Staging Windows перед zip / Inno | `target\win-bundle\H7 Studio\` |
| Staging macOS перед `.dmg` | `target/egui-bundle/` |
| Иконки установщиков | `target/icon.ico`, `target/icon.icns` |
| Готовые релизы | `release/vX.Y.Z/` |

## Проблемы и решения

- **«укажите папку прошивки в настройках»** — студия не нашла `app/app_main.c`. Укажите корень `H743ZI2` или `STM32H743` в настройках. Чтобы встроить прошивку в установщик, задайте `H7_FW_DIR` при сборке.
- **Windows: `link.exe not found` или ошибки компиляции C** — установите Visual Studio Build Tools с компонентом «Разработка классических приложений на C++» или запускайте сборку из *Developer PowerShell for VS*.
- **Windows: `нужен Inno Setup 6 (ISCC.exe)`** — установите [Inno Setup 6](https://jrsoftware.org/isdl.php); скрипт ищет `ISCC.exe` в `Program Files (x86)` и `Program Files`.
- **macOS: `нужен rsvg-convert`** — `brew install librsvg`.
- **macOS: `tomllib` не найден** — нужен Python 3.11+.
- **Linux: ошибки `libudev` / `wayland` / `xkbcommon`** — доустановите dev-пакеты из раздела Linux выше.
