//! Две платы одной студии (как Blue Pill / Black Pill в Pill Studio):
//! NUCLEO-H743ZI2 — основная, на ней проект контроллера БУ/БЗ;
//! NUCLEO-F767ZI — учебная, для проверки возможностей и тренировки.
//! Всё, что зависит от платы, берётся отсюда: чип, память, регистры, OpenOCD, папка прошивки,
//! справочные таблицы. Обе — NUCLEO-144 с Cortex-M7, ST-LINK на борту и Ethernet LAN8742A.

use super::h743::{self, IrqVector, McuBlock, MemRegion, PinDef};
use super::{catalog, f767};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BoardId {
    #[default]
    H743,
    F767,
}

impl BoardId {
    pub const ALL: [BoardId; 2] = [BoardId::H743, BoardId::F767];

    pub fn profile(self) -> &'static Profile {
        match self {
            BoardId::H743 => &H743,
            BoardId::F767 => &F767,
        }
    }
}

/// Схема «Структура и шины»: левая колонка у ядра и три шины справа (подпись, блоки).
pub struct Layout {
    pub matrix: &'static str,
    pub left: &'static [&'static str],
    pub top: (&'static str, &'static [&'static str]),
    pub mid: (&'static str, &'static [&'static str]),
    pub bottom: (&'static str, &'static [&'static str]),
    /// `bus` блока → подпись в карточке.
    pub bus_names: &'static [(&'static str, &'static str)],
}

pub struct Profile {
    pub id: BoardId,
    /// NUCLEO-H743ZI2
    pub board: &'static str,
    pub board_code: &'static str,
    /// STM32H743ZIT6
    pub chip: &'static str,
    /// H743 — для коротких надписей.
    pub short: &'static str,
    /// «основная · проект БУ/БЗ» / «учебная»
    pub role: &'static str,
    /// Подзаголовок экрана «Контроллер».
    pub summary: &'static str,
    pub stlink: &'static str,
    pub core_mhz: u32,
    pub dev_id: u32,
    pub idcode_addr: u32,
    /// Регистр флагов причины сброса и его имя.
    pub reset_reg: (&'static str, u32),
    pub reset_bits: &'static [(u32, &'static str)],
    pub gpio_base: u32,
    pub ocd_target: &'static str,
    /// Имена папок прошивки для автопоиска рядом со студией и в ~/Project[/ProjectSTM].
    pub fw_dirs: &'static [&'static str],
    /// Есть ли у платы проект БУ/БЗ (роли, шина, задачи FreeRTOS из справочника).
    pub project: bool,
    pub mem: &'static [MemRegion],
    pub blocks: &'static [McuBlock],
    pub layout: Layout,
    pub clocks: &'static [(&'static str, &'static str, &'static str)],
    pub clock_title: &'static str,
    /// PCLK шины USART3 (VCP) для калькулятора BRR, Гц.
    pub usart_pclk: f64,
    pub pins: &'static [PinDef],
    pub pins_title: &'static str,
    pub vectors: &'static [IrqVector],
    /// Число слов таблицы векторов (16 системных + прерывания).
    pub vector_words: u32,
    /// Светодиоды LD1..LD3: подпись и (порт, бит) для живого чтения ODR.
    pub leds: [(&'static str, char, u8); 3],
}

impl Profile {
    pub fn gpio(&self, port: char, offset: u32) -> u32 {
        self.gpio_base + 0x400 * (port as u32 - 'A' as u32) + offset
    }

    pub fn odr(&self, port: char) -> u32 {
        self.gpio(port, 0x14)
    }

    pub fn idr(&self, port: char) -> u32 {
        self.gpio(port, 0x10)
    }

    /// Флаги сброса → причины по-русски.
    pub fn reset_reasons(&self, flags: u32) -> Vec<&'static str> {
        self.reset_bits.iter().filter(|(b, _)| flags & (1 << b) != 0).map(|(_, s)| *s).collect()
    }

    /// Адрес попадает в память этой платы (RAM, Flash, TCM).
    pub fn in_memory(&self, addr: u32, len: u32) -> bool {
        self.mem.iter().any(|r| addr >= r.start && addr.saturating_add(len) <= r.start + r.size_kb * 1024)
    }

    /// Живые регистры SWD-экрана: (подпись, адрес).
    pub fn swd_regs(&self) -> Vec<(String, u32)> {
        let [l1, l2, l3] = self.leds;
        let mut v = vec![(format!("{} — причина сброса", self.reset_reg.0), self.reset_reg.1)];
        if self.project {
            v.extend([
                ("GPIOG_IDR — PG14 перемычка, PG0..8 стробы".to_string(), self.idr('G')),
                ("GPIOG_ODR".to_string(), self.odr('G')),
                ("GPIOF_ODR — шина PF0..15".to_string(), self.odr('F')),
                ("GPIOF_IDR".to_string(), self.idr('F')),
            ]);
        } else {
            v.push(("GPIOC_IDR — B1 USER PC13".to_string(), self.idr('C')));
        }
        let mut ports: Vec<char> = vec![];
        for (_, port, _) in [l1, l2, l3] {
            if !ports.contains(&port) {
                ports.push(port);
            }
        }
        for port in ports {
            let names: Vec<&str> = [l1, l2, l3].iter().filter(|l| l.1 == port).map(|l| l.0).collect();
            v.push((format!("GPIO{port}_ODR — {}", names.join(", ")), self.odr(port)));
        }
        v.push(("DBGMCU_IDCODE".to_string(), self.idcode_addr));
        v
    }
}

/// Какая из плат отвечает по SWD: `read(addr)` читает слово. Сначала адрес IDCODE `first`.
pub fn detect(first: BoardId, mut read: impl FnMut(u32) -> Option<u32>) -> Option<(BoardId, u32)> {
    let order = [first, if first == BoardId::H743 { BoardId::F767 } else { BoardId::H743 }];
    order.into_iter().find_map(|b| {
        let p = b.profile();
        read(p.idcode_addr).filter(|v| v & 0xfff == p.dev_id).map(|v| (b, v))
    })
}

const H7_RESET: &[(u32, &str)] = &[
    (30, "LPWR — низкое энергопотребление"),
    (28, "WWDG1 — оконный сторож"),
    (26, "IWDG1 — независимый сторож"),
    (24, "SFT — программный сброс"),
    (23, "POR — включение питания"),
    (22, "PIN — кнопка/вывод NRST"),
    (21, "BOR — просадка питания"),
    (17, "CPU — сброс ядра"),
];

/// RCC_CSR STM32F7 (RM0410 §5.3.21).
const F7_RESET: &[(u32, &str)] = &[
    (31, "LPWR — низкое энергопотребление"),
    (30, "WWDG — оконный сторож"),
    (29, "IWDG — независимый сторож"),
    (28, "SFT — программный сброс"),
    (27, "POR/PDR — включение питания"),
    (26, "PIN — кнопка/вывод NRST"),
    (25, "BOR — просадка питания"),
];

pub static H743: Profile = Profile {
    id: BoardId::H743,
    board: "NUCLEO-H743ZI2",
    board_code: "MB1364",
    chip: "STM32H743ZIT6",
    short: "H743",
    role: "основная · проект БУ/БЗ",
    summary: "Cortex-M7 480 МГц · FPv5-D16 · MPU · L1 кэш 16+16 КБ · Flash 2 МБ · RAM 1 МБ · LQFP144 · 1.62–3.6 В",
    stlink: "ST-LINK/V3E",
    core_mhz: 480,
    dev_id: catalog::reg::DEV_ID_H743,
    idcode_addr: catalog::reg::DBGMCU_IDCODE,
    reset_reg: ("RCC_RSR", catalog::reg::RCC_RSR),
    reset_bits: H7_RESET,
    gpio_base: 0x5802_0000,
    ocd_target: "target/stm32h7x.cfg",
    fw_dirs: &["H743ZI2", "STM32H743"],
    project: true,
    mem: h743::MEM_REGIONS,
    blocks: h743::MCU_BLOCKS,
    layout: Layout {
        matrix: "AXI / AHB 240 МГц",
        left: &["FLASH", "TCM", "AXI_SRAM", "D2_SRAM", "ETH"],
        top: ("мост D2 → APB2 · 120 МГц", &["SPI1", "USART1", "USART6", "SPI_G1", "DMA"]),
        mid: ("мост D2 → APB1 · 120 МГц (TIM6 = 240 МГц)", &["SPI2", "USART2", "USART3", "TIM6", "FDCAN"]),
        bottom: ("домен D3 → AHB4 / APB4 · GPIO, EXTI, IWDG1, RTC", &["GPIO", "EXTI", "IWDG1", "RTC"]),
        bus_names: &[
            ("core", "ядро Cortex-M7"),
            ("d1", "домен D1 (AXI 240 МГц)"),
            ("d2", "домен D2 (AHB 240 МГц)"),
            ("apb2", "шина APB2 (120 МГц)"),
            ("apb1", "шина APB1 (120 МГц)"),
            ("d3", "домен D3 (AHB4 / APB4)"),
        ],
    },
    clocks: &[
        ("HSE (ST-LINK MCO / кварц)", "8 МГц", "Вход PLL1 (BYPASS на NUCLEO-H743ZI2)"),
        ("SYSCLK (D1 CPU)", "480 МГц", "Ядро Cortex-M7, ITCM, DTCM, DWT->CYCCNT (480 тактов = 1 мкс)"),
        ("HCLK (AXI / AHB1..4)", "240 МГц", "AXI SRAM, Flash, D2 SRAM, ETH MAC, GPIO"),
        ("PCLK1 / PCLK2 / PCLK3 / PCLK4", "120 МГц", "USART1/2/3/6, SPI1/2, SYSCFG, EXTI"),
        ("TIM6 (APB1 ×2)", "240 МГц", "Делитель 24000 → 1 кГц для HAL_IncTick()"),
        ("LSI", "32 кГц", "IWDG1 (Prescaler 64, Reload 1000 ≈ 2000 мс)"),
        ("LSE (PC14/PC15)", "32.768 кГц", "RTC и backup-регистр BKP0R (last_role)"),
        ("ETH RMII REF_CLK", "50 МГц", "От внешнего генератора PHY LAN8742A"),
    ],
    clock_title: "Дерево тактирования STM32H743 (целевая конфигурация 480 МГц)",
    usart_pclk: 120_000_000.0,
    pins: h743::PINS,
    pins_title: "Выводы STM32H743ZIT6 в прошивке БУ / БЗ",
    vectors: h743::VECTORS,
    vector_words: 166,
    leds: [("LD1 PB0", 'B', 0), ("LD2 PE1", 'E', 1), ("LD3 PB14", 'B', 14)],
};

pub static F767: Profile = Profile {
    id: BoardId::F767,
    board: "NUCLEO-F767ZI",
    board_code: "MB1137",
    chip: "STM32F767ZIT6",
    short: "F767",
    role: "учебная · проверка возможностей",
    summary: "Cortex-M7 216 МГц · FPv5 double · MPU · L1 кэш 16+16 КБ · Flash 2 МБ · RAM 512 КБ · LQFP144 · 1.7–3.6 В",
    stlink: "ST-LINK/V2-1",
    core_mhz: 216,
    dev_id: 0x451,
    idcode_addr: 0xE004_2000,
    reset_reg: ("RCC_CSR", 0x4002_3874),
    reset_bits: F7_RESET,
    gpio_base: 0x4002_0000,
    ocd_target: "target/stm32f7x.cfg",
    fw_dirs: &["F767ZI", "NUCLEO-F767ZI", "STM32F767"],
    project: false,
    mem: f767::MEM_REGIONS,
    blocks: f767::MCU_BLOCKS,
    layout: Layout {
        matrix: "AXI / AHB 216 МГц",
        left: &["FLASH", "TCM", "SRAM", "ETH"],
        top: ("APB2 · 108 МГц", &["SPI1", "USART1", "USART6", "ADC", "TIM1"]),
        mid: ("APB1 · 54 МГц (таймеры ×2 = 108 МГц)", &["SPI2", "USART2", "USART3", "TIM6", "CAN"]),
        bottom: ("AHB1 · GPIO, DMA, USB, RCC", &["GPIO", "DMA", "USB", "RCC"]),
        bus_names: &[
            ("core", "ядро Cortex-M7"),
            ("ahb", "матрица AXI / AHB (216 МГц)"),
            ("apb2", "шина APB2 (108 МГц)"),
            ("apb1", "шина APB1 (54 МГц)"),
            ("ahb1", "шина AHB1 (216 МГц)"),
        ],
    },
    clocks: f767::CLOCKS,
    clock_title: "Дерево тактирования STM32F767 (типовая конфигурация 216 МГц)",
    usart_pclk: 54_000_000.0,
    pins: f767::PINS,
    pins_title: "Выводы, разведённые на NUCLEO-F767ZI",
    vectors: f767::VECTORS,
    vector_words: 16 + 110,
    leds: [("LD1 PB0", 'B', 0), ("LD2 PB7", 'B', 7), ("LD3 PB14", 'B', 14)],
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_are_consistent() {
        for b in BoardId::ALL {
            let p = b.profile();
            assert_eq!(p.id, b);
            for id in p.layout.left.iter().chain(p.layout.top.1).chain(p.layout.mid.1).chain(p.layout.bottom.1) {
                assert!(p.blocks.iter().any(|x| x.id == *id), "{}: блок {id} нарисован, но не описан", p.short);
            }
            for blk in p.blocks {
                assert!(p.layout.bus_names.iter().any(|(k, _)| *k == blk.bus), "{}: шина {}", p.short, blk.bus);
            }
            assert!(p.in_memory(0x0800_0000, 2 * 1024 * 1024), "{}: Flash 2 МБ", p.short);
            assert!(p.vectors.iter().all(|v| v.offset < p.vector_words * 4));
        }
        // F767: 16 системных + 110 прерываний из SVD
        assert_eq!(F767.vectors.iter().filter(|v| v.num >= 0).count(), 110);
        assert_eq!(H743.odr('F'), catalog::reg::GPIOF_ODR);
        assert_eq!(H743.idr('G'), catalog::reg::GPIOG_IDR);
        assert_eq!(F767.odr('B'), 0x4002_0414);
        assert_eq!(H743.reset_reasons(1 << 26 | 1 << 22), catalog::rsr_reasons(1 << 26 | 1 << 22));
        assert_eq!(F767.reset_reasons(1 << 26), vec!["PIN — кнопка/вывод NRST"]);
    }

    #[test]
    fn detects_the_board_on_swd() {
        let f7 = |a| (a == 0xE004_2000).then_some(0x1000_6451);
        assert_eq!(detect(BoardId::H743, f7), Some((BoardId::F767, 0x1000_6451)));
        let h7 = |a| (a == 0x5C00_1000).then_some(0x2003_6450);
        assert_eq!(detect(BoardId::F767, h7), Some((BoardId::H743, 0x2003_6450)));
        assert_eq!(detect(BoardId::H743, |_| Some(0x413)), None);
    }

    #[test]
    fn old_and_new_keys() {
        assert_eq!(serde_json::to_string(&BoardId::F767).unwrap(), "\"f767\"");
    }
}
