use std::collections::VecDeque;
use std::time::Instant;

#[derive(Default, Debug)]
pub struct Timing {
    previous: Option<Instant>,
    pub points: VecDeque<(u32, u32)>,
}
impl Timing {
    pub fn record(&mut self, start: Instant, elapsed: u32) {
        if let Some(prev) = self.previous.replace(start) {
            self.points.push_back((start.duration_since(prev).as_micros().min(u32::MAX as u128) as u32, elapsed));
            if self.points.len() > 240 {
                self.points.pop_front();
            }
        }
    }
}

/// Режим ядра в `g_h7_diag.mode` (`app/diag/h7_diag.h`, `rust/h7-diag`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// C, суперцикл (`tools/main_template_superloop.c`).
    CSuperloop = 0,
    /// C, FreeRTOS (`UGCTL_USE_RTOS`): задачи, очереди, мьютексы, куча heap_4.
    CRtos = 1,
    /// Rust, суперцикл (`rust/superloop`).
    RustSuperloop = 2,
    /// Rust, Embassy (`rust/async`): задачи исполнителя, `net_us` — опоздание шага 10 мс.
    Embassy = 3,
}

impl Mode {
    pub fn from_u32(v: u32) -> Option<Self> {
        [Mode::CSuperloop, Mode::CRtos, Mode::RustSuperloop, Mode::Embassy].into_iter().find(|m| *m as u32 == v)
    }
    pub fn title(self) -> &'static str {
        match self {
            Mode::CSuperloop => "SWD · суперцикл (C)",
            Mode::CRtos => "SWD · FreeRTOS (C)",
            Mode::RustSuperloop => "SWD · суперцикл (Rust)",
            Mode::Embassy => "SWD · Embassy (Rust)",
        }
    }
    /// Есть ли таблица задач `task[]`.
    pub fn has_tasks(self) -> bool {
        matches!(self, Mode::CRtos | Mode::Embassy)
    }
    /// Подписи состояний задачи.
    pub fn state_name(self, state: u32) -> &'static str {
        let names: &[&str] = if self == Mode::Embassy {
            &["выполняется", "готова, в очереди", "ждёт события"]
        } else {
            &["выполняется", "готова", "ожидает", "приостановлена", "удалена"]
        };
        names.get(state as usize).copied().unwrap_or("—")
    }
}

#[derive(Clone, Debug)]
pub struct Report(pub [u32; 56]);
impl Report {
    pub fn decode(words: &[u32], seq: u32) -> Option<Self> {
        let a: [u32; 56] = words.try_into().ok()?;
        (a[0] == 0x48374431 && a[1] == seq && seq & 1 == 0 && Mode::from_u32(a[2]).is_some()).then_some(Self(a))
    }
    pub fn mode(&self) -> Mode {
        Mode::from_u32(self.0[2]).unwrap_or(Mode::CSuperloop)
    }
    /// Задачи: имя, состояние, доля CPU ‰, минимум стека (`u32::MAX` — нет данных).
    pub fn tasks(&self) -> Vec<(String, u32, u32, u32)> {
        self.0[20..]
            .chunks_exact(6)
            .filter(|t| t[0] != u32::MAX)
            .map(|t| {
                let name: Vec<u8> = t[..3].iter().flat_map(|v| v.to_le_bytes()).take_while(|v| *v != 0).collect();
                (String::from_utf8_lossy(&name).into_owned(), t[3], t[4], t[5])
            })
            .collect()
    }
    pub fn read(img: &super::elf::Image, o: &mut super::openocd::OpenOcd) -> Option<Self> {
        let s = img.symbols.iter().find(|s| s.name == "g_h7_diag" && s.size == 224 && !s.code)?;
        let a = s.addr;
        if a & 3 != 0
            || !super::boards::BoardId::ALL
                .iter()
                .flat_map(|b| b.profile().mem)
                .any(|r| r.start >= 0x20000000 && a >= r.start && a.saturating_add(224) <= r.start + r.size_kb * 1024)
        {
            return None;
        }
        let data = o.read_words(a, 56).ok()?;
        Self::decode(&data, *o.read_words(a + 4, 1).ok()?.first()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_torn_samples() {
        let mut a = [0; 56];
        a[0] = 0x48374431;
        assert!(Report::decode(&a, 0).is_some());
        assert!(Report::decode(&a, 2).is_none());
        a[1] = 1;
        assert!(Report::decode(&a, 1).is_none());
        assert!(Report::decode(&a[..55], 0).is_none());
        a[1] = 0;
        a[2] = 3;
        assert_eq!(Report::decode(&a, 0).unwrap().mode(), Mode::Embassy);
        a[2] = 4;
        assert!(Report::decode(&a, 0).is_none(), "неизвестный режим");
    }

    /// Зеркало `rust/h7-diag::H7Diag` и `app/diag/h7_diag.h`: 224 байта, те же смещения.
    #[test]
    fn layout_matches_firmware() {
        #[allow(dead_code)]
        #[repr(C)]
        struct Task {
            name: [u32; 3],
            state: u32,
            cpu_permille: u32,
            stack_min: u32,
        }
        #[allow(dead_code)]
        #[repr(C)]
        struct H7Diag {
            magic: u32,
            seq: u32,
            mode: u32,
            period_us: u32,
            work_us: u32,
            net_us: u32,
            msp_min: u32,
            heap_free: u32,
            heap_min: u32,
            queue_used: u32,
            mutex_waiters: u32,
            pvd_count: u32,
            irq: [u32; 8],
            task: [Task; 6],
        }
        use std::mem::{offset_of, size_of};
        assert_eq!(size_of::<H7Diag>(), 224);
        // Индексы слов, которые читает студия (rtos.rs): d[2] mode, d[5] net_us, d[6] msp_min,
        // d[7..9] куча, d[9] очередь, d[10] мьютекс, d[11] PVD, d[12..20] IRQ, d[20..] задачи.
        for (off, word) in [
            (offset_of!(H7Diag, mode), 2),
            (offset_of!(H7Diag, net_us), 5),
            (offset_of!(H7Diag, msp_min), 6),
            (offset_of!(H7Diag, heap_free), 7),
            (offset_of!(H7Diag, queue_used), 9),
            (offset_of!(H7Diag, pvd_count), 11),
            (offset_of!(H7Diag, irq), 12),
            (offset_of!(H7Diag, task), 20),
        ] {
            assert_eq!(off, word * 4);
        }
        assert_eq!(size_of::<Task>(), 24);

        // Если рядом лежит прошивка с rust/h7-diag — сверить и её исходник.
        let fw = std::env::var_os("H7_FW_DIR").map(std::path::PathBuf::from).unwrap_or_else(|| "../H743ZI2".into());
        if let Ok(src) = std::fs::read_to_string(fw.join("rust/h7-diag/src/lib.rs")) {
            for f in ["magic", "seq", "mode", "period_us", "work_us", "net_us", "msp_min", "heap_free", "heap_min", "queue_used", "mutex_waiters", "pvd_count"] {
                assert!(src.contains(&format!("pub {f}: u32")), "rust/h7-diag: нет поля {f}");
            }
            assert!(src.contains("pub irq: [u32; 8]") && src.contains("pub task: [Task; 6]"));
            assert!(src.contains("56 * 4"));
        }
    }

    #[test]
    fn embassy_tasks_from_words() {
        let mut a = [u32::MAX; 56];
        a[0] = 0x48374431;
        a[1] = 0;
        a[2] = 3;
        let name = *b"step_10ms\0\0\0";
        for j in 0..3 {
            a[20 + j] = u32::from_le_bytes(name[4 * j..4 * j + 4].try_into().unwrap());
        }
        a[23] = 2;
        a[24] = 15;
        let r = Report::decode(&a, 0).unwrap();
        assert_eq!(r.tasks(), vec![("step_10ms".to_string(), 2, 15, u32::MAX)]);
        assert_eq!(r.mode().state_name(2), "ждёт события");
        assert!(r.mode().has_tasks() && !Mode::RustSuperloop.has_tasks());
    }
    #[test]
    fn timing_window() {
        let mut t = Timing::default();
        let start = Instant::now();
        for n in 0..300 {
            t.record(start + std::time::Duration::from_millis(n * 10), 30)
        }
        assert_eq!(t.points.len(), 240);
        assert_eq!(t.points[0], (10000, 30));
    }
}
