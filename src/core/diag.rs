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

#[derive(Clone, Debug)]
pub struct Report(pub [u32; 56]);
impl Report {
    pub fn decode(words: &[u32], seq: u32) -> Option<Self> {
        let a: [u32; 56] = words.try_into().ok()?;
        (a[0] == 0x48374431 && a[1] == seq && seq & 1 == 0 && a[2] <= 1).then_some(Self(a))
    }
    pub fn read(img: &super::elf::Image, o: &mut super::openocd::OpenOcd) -> Option<Self> {
        let s = img.symbols.iter().find(|s| s.name == "g_h7_diag" && s.size == 224 && !s.code)?;
        let a = s.addr;
        if a & 3 != 0
            || !super::h743::MEM_REGIONS
                .iter()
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
