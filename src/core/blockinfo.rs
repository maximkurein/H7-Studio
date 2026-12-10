//! Разбор служебных ответов блока: BLOCK_STATE (0x10), EVENT_LOG (0x23), TIME_SYNC (0x21).
//! Раскладки — из `block_state.c`, `event_log.c`, `time_sync.c` прошивки (те же, что в UGCTL).

use super::catalog::Role;

pub struct BlockState {
    pub status: u8,
    pub err: u8,
    pub fault: [u8; 6],
    pub warn: [u8; 6],
    pub severity: u8,
    pub meta: u8,
}

/// `body` — после block_id, без CRC: 16 байт слова состояния.
pub fn block_state(body: &[u8]) -> Option<BlockState> {
    if body.len() < 16 {
        return None;
    }
    let mut fault = [0u8; 6];
    let mut warn = [0u8; 6];
    fault.copy_from_slice(&body[2..8]);
    warn.copy_from_slice(&body[8..14]);
    Some(BlockState { status: body[0], err: body[1], fault, warn, severity: body[14], meta: body[15] })
}

pub const STATUS_BITS: [(u8, &str); 6] =
    [(7, "READY"), (6, "INIT_DONE"), (5, "ERROR"), (4, "BUSY — процесс идёт"), (2, "MODE_NORMAL"), (0, "SELF_TEST_OK")];

pub fn err_name(e: u8) -> &'static str {
    match e {
        0x00 => "нет",
        0x07 => "перегрев (порог температуры)",
        0x08 => "напряжение вне порога",
        0x09 => "перемычка роли изменилась на ходу",
        _ => "неизвестный код",
    }
}

pub fn severity_name(s: u8) -> &'static str {
    match s {
        0 => "норма",
        1 => "предупреждение",
        2 => "авария",
        _ => "?",
    }
}

/// Канал 0..10 (температуры 1–4, напряжения 1–7) → (байт, бит) маски. Как `channel_bit_pos`.
fn bit_pos(role: Role, ch: u8) -> Option<(usize, u8)> {
    match role {
        Role::Bu => match ch {
            0..=3 => Some((3, 2 + ch)),
            4 => Some((3, 6)),
            5 => Some((3, 7)),
            6..=10 => Some((4, ch - 6)),
            _ => None,
        },
        Role::Bz => match ch {
            0..=2 => Some((1, 5 + ch)),
            3 => Some((2, 0)),
            4..=10 => Some((2, ch - 3)),
            _ => None,
        },
        Role::Undefined => None,
    }
}

pub fn channel_name(ch: u8) -> String {
    if ch < 4 {
        format!("температура {}", ch + 1)
    } else {
        format!("напряжение {}", ch - 3)
    }
}

/// Каналы, отмеченные в маске (аварии или предупреждения).
pub fn channels(role: Role, mask: &[u8; 6]) -> Vec<u8> {
    (0..11).filter(|&ch| bit_pos(role, ch).is_some_and(|(b, i)| mask[b] & (1 << i) != 0)).collect()
}

pub struct Event {
    pub t_ms: u64,
    pub seq: u16,
    pub code: u8,
    pub severity: u8,
    pub detail: u32,
}

/// `body` — после block_id: [COUNT_BE16][N] затем N × 16 байт.
pub fn event_log(body: &[u8]) -> Option<(u16, Vec<Event>)> {
    if body.len() < 3 {
        return None;
    }
    let total = u16::from_be_bytes([body[0], body[1]]);
    let n = body[2] as usize;
    let mut v = vec![];
    for i in 0..n {
        let e = body.get(3 + i * 16..3 + (i + 1) * 16)?;
        v.push(Event {
            t_ms: u64::from_be_bytes(e[0..8].try_into().ok()?),
            seq: u16::from_be_bytes([e[8], e[9]]),
            code: e[10],
            severity: e[11],
            detail: u32::from_be_bytes([e[12], e[13], e[14], e[15]]),
        });
    }
    Some((total, v))
}

pub fn event_name(code: u8) -> &'static str {
    match code {
        0x01 => "загрузка",
        0x02 => "роль / перемычка",
        0x03 => "сбой устранён",
        0x10 => "процесс дошёл до предела",
        0x11 => "ручной стоп",
        0x12 => "стоп по ошибке",
        0x13 => "внешнее прерывание",
        0xF0 => "журнал очищен",
        _ => "?",
    }
}

/// `body` — после block_id: [VER][FLAGS][UNIX_MS_BE].
pub fn time_sync(body: &[u8]) -> Option<(u8, u8, u64)> {
    if body.len() < 10 {
        return None;
    }
    Some((body[0], body[1], u64::from_be_bytes(body[2..10].try_into().ok()?)))
}

/// Payload PARAM для TIME_SYNC: версия 1, источник «система» (FLAGS=0x01), время ПК.
pub fn time_sync_payload(unix_ms: u64) -> Vec<u8> {
    let mut v = vec![1u8, 0x01];
    v.extend(unix_ms.to_be_bytes());
    v
}

/// Время в мс от эпохи → «ДД.ММ.ГГГГ ЧЧ:ММ:СС» по местному времени (0 — «не задано»).
pub fn wall(ms: u64) -> String {
    use chrono::TimeZone;
    if ms < 1_000_000_000_000 {
        return format!("{} с от старта", ms / 1000);
    }
    chrono::Local
        .timestamp_millis_opt(ms as i64)
        .single()
        .map(|t| t.format("%d.%m.%Y %H:%M:%S").to_string())
        .unwrap_or_else(|| ms.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bu_masks() {
        let mut m = [0u8; 6];
        m[3] = 1 << 2 | 1 << 7; // температура 1, напряжение 2
        m[4] = 1 << 4; // напряжение 7
        assert_eq!(channels(Role::Bu, &m), vec![0, 5, 10]);
        let mut z = [0u8; 6];
        z[2] = 1; // БЗ температура 4
        assert_eq!(channels(Role::Bz, &z), vec![3]);
    }

    #[test]
    fn event_entry() {
        let mut b = vec![0, 1, 1];
        b.extend(1234u64.to_be_bytes());
        b.extend([0, 7, 0x11, 1, 0, 0, 0, 2]);
        let (tot, ev) = event_log(&b).unwrap();
        assert_eq!((tot, ev.len(), ev[0].seq, ev[0].code, ev[0].detail), (1, 1, 7, 0x11, 2));
        assert_eq!(time_sync_payload(1).len(), 10);
    }
}
