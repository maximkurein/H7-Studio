//! Справочные данные платы: роли, адреса, цепь перемычки, виды устройств, регистры H743.
//! Источник — `H743ZI2/README.md`, `app/board/board_pins.h`, `app/board/board_role.c`.

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Role {
    Bu,
    Bz,
    Undefined,
}

impl Role {
    pub const ALL: [Role; 3] = [Role::Bu, Role::Bz, Role::Undefined];

    pub fn name(self) -> &'static str {
        match self {
            Role::Bu => "БУ",
            Role::Bz => "БЗ",
            Role::Undefined => "UNDEFINED",
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            Role::Bu => "BU",
            Role::Bz => "BZ",
            Role::Undefined => "UNDEFINED",
        }
    }
    pub fn from_key(s: &str) -> Option<Role> {
        Role::ALL.into_iter().find(|r| r.key() == s)
    }
    pub fn from_fw(v: u8) -> Role {
        match v {
            1 => Role::Bu,
            2 => Role::Bz,
            _ => Role::Undefined,
        }
    }
    pub fn ip(self) -> &'static str {
        match self {
            Role::Bu => "192.168.1.50",
            Role::Bz => "192.168.1.51",
            Role::Undefined => "192.168.1.59",
        }
    }
    pub fn port(self) -> u16 {
        match self {
            Role::Bu => 50051,
            Role::Bz => 50052,
            Role::Undefined => 50059,
        }
    }
    /// Префикс `device_id`.
    pub fn prefix(self) -> &'static str {
        match self {
            Role::Bz => "bz",
            _ => "bu",
        }
    }
    /// Уровень на PG14 (после инверсии DD25).
    pub fn pg14(self) -> &'static str {
        match self {
            Role::Bu => "0 (LOW)",
            Role::Bz => "1 (HIGH)",
            Role::Undefined => "дребезг: 1..15 из 16",
        }
    }
    pub fn jumper(self) -> &'static str {
        match self {
            Role::Bu => "X11:25B свободен (жгут БУ)",
            Role::Bz => "X11:25B на 26B GND (жгут БЗ)",
            Role::Undefined => "нестабильный контакт",
        }
    }
}

/// Цепь перемычки от разъёма до пина (README, раздел 1).
pub const CHAIN: &[(&str, &str)] = &[
    ("X11.2:25B", "контакт разъёма, цепь BU/BZ"),
    ("R74 5,1 кОм", "подтяжка к +5 В"),
    ("DD25 1564ТЛ2У", "инвертирующий триггер Шмитта, выв. 11 → 9"),
    ("DD6 SN74LVC8T245", "5 В → 3,3 В, A5 → B5"),
    ("CN12", "разъём NUCLEO-H743ZI2"),
    ("PG14", "GPIO_Input, без подтяжки"),
];

/// Как вводить значение для WRITE.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// только READ (датчики, версия, аптайм…)
    Read,
    /// вкл/выкл: `generic_payload = [0|1]`, у светодиода — `SetLedStatePayload`
    OnOff,
    /// ослабление в дБ: `SetAttenuatorPayload`
    Db,
    /// целый код: ЛЗП, МВОК, МКВЧ, ЦАП АЧХ, ПОМ/ПрОМ (`generic_payload`, см. `code_spec`)
    Code,
    /// процесс: значение / скорость, float32 LE (`bu_block_attenuation`, `bz_block_delay`, `*_block_speed_direction`)
    Process,
    /// сырые байты `generic_payload`
    Hex,
}

pub fn kind_of(id: &str) -> Kind {
    let ro = [
        "temperature",
        "voltage",
        "firmware",
        "uptime",
        "block_state",
        "event_log",
        "_serial",
        "_ram",
        "_rom",
        "sd_detector",
    ];
    if ro.iter().any(|k| id.contains(k)) && !id.contains("memory_init") {
        return Kind::Read;
    }
    if id.contains("attenuator") {
        return Kind::Db;
    }
    if id.ends_with("_block_attenuation") || id.ends_with("_block_delay") || id.ends_with("_block_speed_direction") {
        return Kind::Process;
    }
    if code_spec(id).is_some() {
        return Kind::Code;
    }
    let onoff = ["rfswitch", "led", "fan", "lna", "amp_diag"];
    if onoff.iter().any(|k| id.contains(k)) {
        return Kind::OnOff;
    }
    Kind::Hex
}

/// Шаг и предел аттенюатора: (шаг дБ, максимум дБ, что за ступень).
/// Источник — обработчики `bu_devices.c` / `bz_devices.c` и драйверы RUDAT / ZX76.
pub fn att_spec(id: &str) -> (f32, f32, &'static str) {
    if id.contains("output") {
        (0.25, 120.0, "RUDAT-4000-120 по RS-232, шаг 0,25 дБ")
    } else if id.contains("_sd") {
        (0.0625, 63.9375, "DD14+DD15, 10 бит, шаг 0,0625 дБ")
    } else if id.contains("pom") {
        (0.5, 31.5, "ZX76 по 3-проводному SPI, шаг 0,5 дБ")
    } else if id.contains("correcting") {
        (0.5, 31.5, "WU3, 6 бит + LE, шаг 0,5 дБ")
    } else if id.contains("input") || id.contains("msv") {
        (1.0, 63.0, "50P-1207, 6 бит, шаг 1 дБ")
    } else {
        (0.25, 63.0, "шаг не известен студии")
    }
}

/// Кодовое устройство: (максимум, байт в payload, что это). Источник — `bu_devices.c` / `bz_devices.c`.
pub fn code_spec(id: &str) -> Option<(u32, usize, &'static str)> {
    if id.ends_with("_mkvc_a1") {
        Some((3, 1, "МКВЧ A1: 2 бита на DD14+DD15 (b14..15)"))
    } else if id.contains("_mvok_") {
        Some((15, 1, "МВОК: 4 бита на DD10+DD11 (грубая задержка, шаг 2 м)"))
    } else if id.ends_with("_lzp") {
        Some((1023, 2, "ЛЗП PADL3-20: 10 бит на DD8+DD9 + строб LE (точная задержка)"))
    } else if id.ends_with("_afc_corrector") {
        Some((255, 1, "Корректор АЧХ: ЦАП 1272ПН3Т, 0–255 → 0–5 В"))
    } else if id.contains("_pom_") || id.contains("_prom_") {
        Some((255, 1, "Оптический модуль по RS-485 (MP2320): байт состояния"))
    } else {
        None
    }
}

/// Диапазон процесса роли: (минимум, максимум, единица). Из `process.c`.
pub fn process_limits(id: &str) -> (f32, f32, &'static str) {
    if id.starts_with("bz_") {
        (5.0, 10000.0, "м")
    } else {
        (50.0, 180.0, "дБ")
    }
}

/// Значение к ближайшей ступени аттенюатора в пределах 0..max.
pub fn att_snap(id: &str, db: f32) -> f32 {
    let (step, max, _) = att_spec(id);
    ((db / step).round() * step).clamp(0.0, max)
}

/// Полезная нагрузка WRITE для числового значения: дБ для аттенюаторов, 0/1 для ключей.
pub fn payload_for(id: &str, value: f64) -> Option<super::pb::Payload> {
    use super::pb::{Payload, SetAttenuatorPayload, SetLedStatePayload};
    match kind_of(id) {
        Kind::Db => Some(Payload::SetAttenuator(SetAttenuatorPayload { attenuation_value_db: value as f32 })),
        Kind::OnOff => {
            let on = value >= 0.5;
            Some(if id.contains("led") {
                Payload::SetLedState(SetLedStatePayload { state: on })
            } else {
                Payload::Generic(vec![on as u8])
            })
        }
        Kind::Code => {
            let (max, bytes, _) = code_spec(id)?;
            let c = (value.round().max(0.0) as u32).min(max);
            Some(Payload::Generic(if bytes == 2 { vec![(c >> 8) as u8, c as u8] } else { vec![c as u8] }))
        }
        Kind::Process => Some(Payload::Generic((value as f32).to_le_bytes().to_vec())),
        _ => None,
    }
}

/// Группа для списка устройств.
pub fn group_of(id: &str) -> &'static str {
    let g: &[(&str, &str)] = &[
        ("controller", "Контроллер"),
        ("serial", "Контроллер"),
        ("uptime", "Контроллер"),
        ("time_sync", "Контроллер"),
        ("event_log", "Контроллер"),
        ("temperature", "Датчики 1-Wire / АЦП"),
        ("voltage", "Датчики 1-Wire / АЦП"),
        ("block_", "Блок и процесс"),
        ("attenuator", "Аттенюаторы"),
        ("rfswitch", "Ключи и шина 1564ИР23"),
        ("mkvc", "Ключи и шина 1564ИР23"),
        ("mvok", "Ключи и шина 1564ИР23"),
        ("pom", "Оптические модули"),
        ("prom", "Оптические модули"),
        ("rf_amp", "Усилители"),
        ("sd_", "Генератор / детектор СД"),
        ("lzp", "ЛЗП (RS-485)"),
        ("delay", "ЛЗП (RS-485)"),
        ("afc", "Корректор АЧХ"),
    ];
    g.iter().find(|(k, _)| id.contains(k)).map(|(_, v)| *v).unwrap_or("Прочее")
}

/// Регистры STM32H743, которые студия читает по SWD (RM0433).
pub mod reg {
    pub const DBGMCU_IDCODE: u32 = 0x5C00_1000;
    pub const RCC_RSR: u32 = 0x5802_44D0;
    pub const GPIOB_ODR: u32 = 0x5802_0414;
    pub const GPIOE_ODR: u32 = 0x5802_1014;
    pub const GPIOF_IDR: u32 = 0x5802_1410;
    pub const GPIOF_ODR: u32 = 0x5802_1414;
    pub const GPIOG_IDR: u32 = 0x5802_1810;
    pub const GPIOG_ODR: u32 = 0x5802_1814;
    /// DEV_ID STM32H742/743/750/753.
    pub const DEV_ID_H743: u32 = 0x450;
}

/// Флаги RCC_RSR → русские причины сброса.
#[cfg(test)]
pub fn rsr_reasons(rsr: u32) -> Vec<&'static str> {
    let bits: [(u32, &str); 8] = [
        (30, "LPWR — низкое энергопотребление"),
        (28, "WWDG1 — оконный сторож"),
        (26, "IWDG1 — независимый сторож"),
        (24, "SFT — программный сброс"),
        (23, "POR — включение питания"),
        (22, "PIN — кнопка/вывод NRST"),
        (21, "BOR — просадка питания"),
        (17, "CPU — сброс ядра"),
    ];
    bits.iter().filter(|(b, _)| rsr & (1 << b) != 0).map(|(_, s)| *s).collect()
}

/// Банки 16-битной шины по стробам PGn (`par_1564ir23.h`).
pub const BANKS: &[(u8, &str, &str)] = &[
    (0, "PG0", "DD8+DD9: Упр ЛМЗ, SWCTLA/B, WR_OUT, CS0..2"),
    (1, "PG1", "DD10+DD11: МВОК, CS3, VT0, CE_G1, PDBRF_G1"),
    (2, "PG2", "DD12+DD13: АТТ МСВ, S1, S4 · АТТ ВХ, S5, S6"),
    (3, "PG3", "DD14+DD15: АТТ СД, S9, S10, МШУ2, A1"),
    (5, "PG5", "DD19: D0..D7_OUT межблочной шины"),
    (6, "PG6", "DD20+DD21: LE0..10, МШУ1, PWD1/2, VT1..3"),
    (8, "PG8", "УПРLE_ЛМЗ: строб ЛЗП PADL3-20"),
];

pub const SPI_BUSES: &[&str] = &[
    "SPI_A (SPI1): АЦП 5115НВ015",
    "SPI_G1: синтезатор ГС (БУ), LE PD2",
    "SPI2: ЦАП 1272ПН3 / ZX76, LE PB12",
    "SPI0: внешняя память",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds() {
        assert_eq!(kind_of("bu_temperature_sensor_1"), Kind::Read);
        assert_eq!(kind_of("bu_attenuator_output"), Kind::Db);
        assert_eq!(kind_of("bu_rfswitch_s3"), Kind::OnOff);
        assert_eq!(kind_of("bu_sd_generator"), Kind::Hex);
        assert_eq!(kind_of("bu_controller_memory_init"), Kind::Hex);
    }

    #[test]
    fn att_steps() {
        assert_eq!(att_snap("bu_attenuator_output", 10.1), 10.0);
        assert_eq!(att_snap("bu_attenuator_pom", 40.0), 31.5);
        assert_eq!(att_snap("bu_attenuator_input", 7.4), 7.0);
        assert_eq!(att_snap("bu_attenuator_sd", 1.03), 1.0);
        assert!(payload_for("bu_temperature_sensor_1", 1.0).is_none());
        assert_eq!(kind_of("bz_lzp"), Kind::Code);
        assert_eq!(kind_of("bz_pom_1"), Kind::Code);
        assert_eq!(kind_of("bu_attenuator_pom"), Kind::Db);
        assert_eq!(kind_of("bu_block_attenuation"), Kind::Process);
        match payload_for("bz_lzp", 700.0) {
            Some(super::super::pb::Payload::Generic(b)) => assert_eq!(b, vec![0x02, 0xbc]),
            _ => panic!(),
        }
    }

    #[test]
    fn reset_reasons() {
        let r = rsr_reasons(1 << 26 | 1 << 22);
        assert_eq!(r.len(), 2);
    }
}
