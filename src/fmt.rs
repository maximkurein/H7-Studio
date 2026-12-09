//! Display formatting only.

pub fn clock(t: f64) -> String {
    let ms = (t * 1000.0) as u64;
    format!("{:02}:{:02}.{:03}", ms / 60000 % 60, ms / 1000 % 60, ms % 1000)
}

pub fn bin_groups(v: u32, bits: u32) -> String {
    let mut s = String::new();
    for i in (0..bits).rev() {
        s.push(if v >> i & 1 == 1 { '1' } else { '0' });
        if i % 4 == 0 && i != 0 {
            s.push(' ');
        }
    }
    s
}

pub fn uptime(s: u64) -> String {
    let (d, h, m, s) = (s / 86400, s / 3600 % 24, s / 60 % 60, s % 60);
    if d > 0 {
        format!("{d} д {h:02}:{m:02}:{s:02}")
    } else {
        format!("{h:02}:{m:02}:{s:02}")
    }
}
