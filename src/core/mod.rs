//! Логика без UI: протокол платы, клиент TCP, виртуальная плата, лог, SWD, настройки,
//! трасса команд в исходниках и справочная модель STM32H743.

pub mod blockinfo;
pub mod boards;
pub mod bridge;
pub mod catalog;
pub mod client;
pub mod config;
pub mod editor;
pub mod editors;
pub mod f767;
pub mod firmware;
pub mod frame;
pub mod fwlog;
pub mod h743;
pub mod node;
pub mod openocd;
pub mod pb;
pub mod proto_doc;
pub mod serial;
pub mod session;
pub mod trace;
pub mod vboard;
pub mod elf;
pub mod diag;
pub mod scope;
