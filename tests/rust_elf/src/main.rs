//! Только для разбора DWARF в H7 Studio. Периферия не настраивается, не прошивать.
#![no_std]
#![no_main]

mod crc;

#[no_mangle]
static mut COUNTER: u32 = 7;
#[no_mangle]
static mut RESULT: u16 = 0;

#[no_mangle]
pub extern "C" fn Reset() -> ! {
    let r = crc::modbus(b"123456789");
    unsafe {
        core::ptr::write_volatile(&raw mut RESULT, r);
        let c = core::ptr::read_volatile(&raw const COUNTER);
        core::ptr::write_volatile(&raw mut COUNTER, c + 1);
    }
    loop {
        core::hint::spin_loop();
    }
}

#[repr(C)]
pub struct Vectors {
    sp: u32,
    reset: extern "C" fn() -> !,
}

#[link_section = ".vector_table"]
#[no_mangle]
#[used]
pub static VECTORS: Vectors = Vectors { sp: 0x2002_0000, reset: Reset };

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {}
}
