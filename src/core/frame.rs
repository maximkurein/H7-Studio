//! Кадр nanopb-TCP платы: `[длина protobuf, 4 байта LE][RPC-тег][protobuf]`.
//! Длина без байта тега — как в `app/net/proto_framing.c` и мосту `ugctl-node`.
//! Плюс разбор `read_data`: `[block_id][данные…][CRC16 LO][CRC16 HI]`.

pub const TAG_SEND_COMMAND: u8 = 0x01;
pub const TAG_GET_DEVICES: u8 = 0x02;
pub const TAG_GET_BLOCK_STATUS: u8 = 0x03;
pub const HEADER: usize = 5;
/// `UGCTL_FRAME_MAX_PAYLOAD` прошивки с запасом.
pub const MAX_PAYLOAD: usize = 16 * 1024;

pub fn tag_name(t: u8) -> &'static str {
    match t {
        TAG_SEND_COMMAND => "SendCommand",
        TAG_GET_DEVICES => "GetDevices",
        TAG_GET_BLOCK_STATUS => "GetBlockStatus",
        _ => "?",
    }
}

pub fn build(tag: u8, pb: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(HEADER + pb.len());
    v.extend_from_slice(&(pb.len() as u32).to_le_bytes());
    v.push(tag);
    v.extend_from_slice(pb);
    v
}

/// (длина protobuf, тег) или ошибка.
pub fn parse_header(h: &[u8]) -> Result<(usize, u8), String> {
    if h.len() < HEADER {
        return Err(format!("заголовок короче {HEADER} байт"));
    }
    let len = u32::from_le_bytes([h[0], h[1], h[2], h[3]]) as usize;
    if len > MAX_PAYLOAD {
        return Err(format!("длина {len} больше {MAX_PAYLOAD}"));
    }
    Ok((len, h[4]))
}

/// CRC-16/MODBUS, как `app/common/crc16.c` (младший байт первым).
pub fn crc16(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for &b in data {
        crc ^= b as u16;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xA001 } else { crc >> 1 };
        }
    }
    crc
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect::<Vec<_>>().join(" ")
}

pub fn parse_hex(s: &str) -> Result<Vec<u8>, String> {
    let clean: String = s.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if !clean.len().is_multiple_of(2) {
        return Err("нечётное число hex-цифр".into());
    }
    (0..clean.len()).step_by(2).map(|i| u8::from_str_radix(&clean[i..i + 2], 16).map_err(|e| e.to_string())).collect()
}

/// Разбор `read_data` ответа: блок, полезные байты, CRC и попытка истолковать значение.
#[derive(Clone, Debug, PartialEq)]
pub struct ReadData {
    pub block_id: u8,
    pub body: Vec<u8>,
    pub crc_ok: bool,
    pub meaning: String,
}

pub fn decode_read_data(rd: &[u8]) -> Option<ReadData> {
    if rd.len() < 3 {
        return None;
    }
    let n = rd.len() - 2;
    let crc = u16::from_le_bytes([rd[n], rd[n + 1]]);
    let crc_ok = crc16(&rd[..n]) == crc;
    let body = rd[1..n].to_vec();
    let meaning = match body.len() {
        1 => format!("{} (0x{:02x})", body[0], body[0]),
        4 => {
            let f = f32::from_be_bytes([body[0], body[1], body[2], body[3]]);
            if f.is_finite() && f.abs() < 1e6 {
                format!("{f:.3} (float BE)")
            } else {
                format!("0x{:08x}", u32::from_be_bytes([body[0], body[1], body[2], body[3]]))
            }
        }
        6 => format!("версия {}.{}.{} от {:02}.{:02}.{:02}", body[0], body[1], body[2], body[3], body[4], body[5]),
        9 if body[0] == 0x01 => {
            let ms = u64::from_be_bytes(body[1..9].try_into().unwrap_or_default());
            format!("uptime {}", crate::fmt::uptime(ms / 1000))
        }
        _ => String::new(),
    };
    Some(ReadData { block_id: rd[0], body, crc_ok, meaning })
}

/// Число из ответа конкретного устройства: процесс — float LE, ЛЗП и детектор СД — u16 BE,
/// остальное — как `value_of`.
pub fn value_for(id: &str, d: &ReadData) -> Option<f64> {
    use super::catalog::{kind_of, Kind};
    if kind_of(id) == Kind::Process && d.body.len() >= 4 {
        let f = f32::from_le_bytes([d.body[0], d.body[1], d.body[2], d.body[3]]);
        return f.is_finite().then_some(f as f64);
    }
    if (id.ends_with("_lzp") || id.ends_with("_sd_detector")) && d.body.len() >= 2 {
        return Some(u16::from_be_bytes([d.body[0], d.body[1]]) as f64);
    }
    value_of(d)
}

/// Число из `read_data`, если его можно показать на графике: 1 байт или float BE.
pub fn value_of(d: &ReadData) -> Option<f64> {
    match d.body.len() {
        1 => Some(d.body[0] as f64),
        4 => {
            let f = f32::from_be_bytes([d.body[0], d.body[1], d.body[2], d.body[3]]);
            (f.is_finite() && f.abs() < 1e6).then_some(f as f64)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uptime_body() {
        let mut rd = vec![0x01, 0x01, 0, 0, 0, 0, 0, 0, 0x0e, 0x10];
        let c = crc16(&rd);
        rd.extend(c.to_le_bytes());
        let d = decode_read_data(&rd).unwrap();
        assert!(d.crc_ok);
        assert!(d.meaning.starts_with("uptime"), "{}", d.meaning);
    }

    #[test]
    fn frame_len_excludes_tag() {
        let f = build(TAG_GET_BLOCK_STATUS, &[0x08, 0x02]);
        assert_eq!(f, vec![2, 0, 0, 0, 3, 0x08, 0x02]);
        assert_eq!(parse_header(&f).unwrap(), (2, 3));
    }

    #[test]
    fn golden_bu_version_crc() {
        // эталон host-тестов прошивки: 01 01 00 01 0b 01 1a | fa 74
        let rd = [0x01, 0x01, 0x00, 0x01, 0x0b, 0x01, 0x1a, 0xfa, 0x74];
        let d = decode_read_data(&rd).unwrap();
        assert!(d.crc_ok);
        assert_eq!(d.block_id, 1);
        assert_eq!(d.body.len(), 6);
    }

    #[test]
    fn hex_roundtrip() {
        assert_eq!(parse_hex("0a ff 10").unwrap(), vec![0x0a, 0xff, 0x10]);
        assert!(parse_hex("abc").is_err());
    }
}
