# Подлинность прошивки в H7 Studio

Тот же подписанный пакет v1 и та же цепочка проверки, что в Pill Studio: общие файлы
`src/fwtrust.rs`, `src/trust_view.rs` и `tools/sign_fw_package.py` одинаковые в H7-Studio, Pill-Studio,
F103C8T и F411CE (правку переносить во все). Подробное описание исходов, схемы и формата —
`FIRMWARE_TRUST_GUIDE.md` в [Pill Studio](https://github.com/mkurein/Pill-Studio).

## Экран «Подлинность ПО»

- Крупный итог: ✔ **ПОДЛИННОЕ ПО**, ⚠ **ОШИБОЧНОЕ ПО** (подпись верна, но образ битый, не та сборка,
  другая плата **или другой вариант** C / Rust · суперцикл / Rust · Embassy), ✖ **НЕ ПОДТВЕРЖДЕНО —
  возможная подделка** (подписи нет, не сходится, ключ из пакета).
- Схема: ключ → подпись → манифест → плата → образ → Flash платы; ✔ / ✖ / ○ у каждого шага.
- Вариант сверяется с выбранным в «Настройках»; галочка «Принять любой вариант» снимает это требование.
- **«Сверить плату с пакетом»** (нужен ST-Link, экран «SWD-отладка»): только чтение. Файлы
  перечитываются, проверяется IDCODE H743, Flash по SWD сравнивается с подписанным образом:
  ✔ **НА ПЛАТЕ ПОДЛИННОЕ ПО** или ✖ **НА ПЛАТЕ ДРУГОЕ ПО** с адресом первого отличия.
- H7 Studio плату не прошивает. Прошить пакет: `openocd ... -c "program firmware.bin 0x08000000 verify reset exit"`
  или STM32CubeProgrammer, затем сверить здесь.
- «Сверить Flash» с ELF на SWD-экране — путь разработчика: «Flash = локальный ELF» не означает подлинность.

## Подписать сборку H743

Из чистого рабочего каталога прошивки (H743ZI2), закрытый ключ вне Git:

```sh
python tools/sign_fw_package.py --target h743 --variant rust-async --version 0.1.0-rust-async \
    --elf ../H743ZI2/rust/async/target/thumbv7em-none-eabihf/release/ugctl-async \
    --private-key /вне/git/signer.pem --security-counter 1 --out /tmp/pkg-h743
python tools/sign_fw_package.py --target h743 --variant c --version 1.1.1 --elf ../H743ZI2/build/arm/ugctl.elf ...
```

`--version` — строка, которая есть внутри образа (`FW_VERSION` у Rust, `UGCTL_FW_VERSION_STR` у C).
Коммит берётся из Git-каталога, где лежит ELF (или `--repo`), и он должен быть чистым.

Снимок экрана для проверки: `APP_SHOTS=<папка> APP_SHOTS_ONLY=Trust APP_SHOTS_TRUST="<пакет>::<ключ>" h7-studio`.

Во вкладке «Подлинность ПО» есть кнопка **«❓ Справка»**: технология подписи, почему сделано именно так, от чего защищает и от чего нет. Текст — `help_body` в общем `trust_view.rs`.
