//! Сообщения `device_control.proto`, нужные студии. Номера полей — как в
//! `H743ZI2/app/proto/device_control.proto` (снимок UDP_gRPC_COM_Lite).
//! Написаны вручную через `prost::Message`, чтобы сборке не нужен был `protoc`.

use std::collections::HashMap;

pub const BLOCK_BU: i32 = 2;
pub const BLOCK_BZ: i32 = 3;

pub const CMD_READ: i32 = 1;
pub const CMD_WRITE: i32 = 2;
pub const CMD_INIT: i32 = 3;
pub const CMD_PARAM: i32 = 4;

#[derive(Clone, PartialEq, prost::Message)]
pub struct SetLedStatePayload {
    #[prost(bool, tag = "1")]
    pub state: bool,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct SetAttenuatorPayload {
    #[prost(float, tag = "2")]
    pub attenuation_value_db: f32,
}

#[derive(Clone, PartialEq, prost::Oneof)]
pub enum Payload {
    #[prost(message, tag = "5")]
    SetLedState(SetLedStatePayload),
    #[prost(message, tag = "6")]
    SetAttenuator(SetAttenuatorPayload),
    #[prost(bytes, tag = "100")]
    Generic(Vec<u8>),
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct CommandRequest {
    #[prost(int32, tag = "1")]
    pub block_type: i32,
    #[prost(string, tag = "2")]
    pub device_id: String,
    #[prost(int32, tag = "3")]
    pub command_code: i32,
    #[prost(oneof = "Payload", tags = "5, 6, 100")]
    pub payload: Option<Payload>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct CommandResponse {
    #[prost(int32, tag = "1")]
    pub status: i32,
    #[prost(string, tag = "2")]
    pub message: String,
    #[prost(bytes, tag = "3")]
    pub read_data: Vec<u8>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct DeviceNode {
    #[prost(string, tag = "1")]
    pub id: String,
    #[prost(int32, tag = "2")]
    pub block: i32,
    #[prost(int32, tag = "3")]
    pub r#type: i32,
    #[prost(map = "string, string", tag = "5")]
    pub parameters: HashMap<String, String>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct GetDeviceResponse {
    #[prost(message, repeated, tag = "1")]
    pub devices: Vec<DeviceNode>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct LinkStats {
    #[prost(uint64, tag = "1")]
    pub frames_ok: u64,
    #[prost(uint64, tag = "2")]
    pub crc_errors: u64,
    #[prost(uint64, tag = "3")]
    pub frame_errors: u64,
    #[prost(uint64, tag = "4")]
    pub since_unix_ms: u64,
    #[prost(string, tag = "5")]
    pub source: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct GetBlockStatusResponse {
    #[prost(int32, tag = "1")]
    pub block_type: i32,
    #[prost(bool, tag = "2")]
    pub connected: bool,
    #[prost(string, tag = "3")]
    pub status_message: String,
    #[prost(map = "string, string", tag = "4")]
    pub parameters: HashMap<String, String>,
    #[prost(message, optional, tag = "6")]
    pub link_stats: Option<LinkStats>,
}

pub fn status_name(s: i32) -> &'static str {
    match s {
        1 => "SUCCESS",
        2 => "ERROR",
        3 => "TIMEOUT",
        4 => "NOT_SUPPORTED",
        _ => "UNKNOWN",
    }
}

pub fn cmd_name(c: i32) -> &'static str {
    match c {
        CMD_READ => "READ",
        CMD_WRITE => "WRITE",
        CMD_INIT => "INIT",
        CMD_PARAM => "PARAM",
        _ => "?",
    }
}

pub fn block_name(b: i32) -> &'static str {
    match b {
        BLOCK_BU => "БУ",
        BLOCK_BZ => "БЗ",
        1 => "ШСКМ",
        4 => "БФ",
        _ => "—",
    }
}
