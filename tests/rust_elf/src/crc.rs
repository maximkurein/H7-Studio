//! CRC-16 MODBUS, как app/common/crc16.c и rust/superloop/src/crc16.rs прошивки.

#[inline(never)]
pub fn modbus(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for &b in data {
        crc ^= b as u16;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xA001 } else { crc >> 1 };
        }
    }
    crc
}
