//! TCP-клиент платы (настоящей или виртуальной): одно соединение, запрос — ответ.

use super::frame::{self, HEADER};
use super::pb;
use prost::Message;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

pub struct Client {
    sock: TcpStream,
    pub addr: String,
}

/// Один обмен: что ушло, что пришло, сколько заняло.
#[derive(Clone, Debug)]
pub struct Exchange {
    pub tag: u8,
    pub tx: Vec<u8>,
    pub rx: Vec<u8>,
    pub ms: f64,
    pub err: Option<String>,
}

impl Client {
    pub fn connect(addr: &str, timeout: Duration) -> Result<Client, String> {
        let sa = addr
            .to_socket_addrs()
            .map_err(|e| format!("{addr}: {e}"))?
            .next()
            .ok_or_else(|| format!("{addr}: адрес не разобран"))?;
        let sock = TcpStream::connect_timeout(&sa, timeout).map_err(|e| format!("{addr}: {e}"))?;
        sock.set_read_timeout(Some(timeout)).ok();
        sock.set_write_timeout(Some(timeout)).ok();
        sock.set_nodelay(true).ok();
        Ok(Client { sock, addr: addr.to_string() })
    }

    pub fn local_addr(&self) -> Option<SocketAddr> {
        self.sock.local_addr().ok()
    }

    /// Сырой обмен кадром; ошибка связи кладётся в `Exchange::err`.
    pub fn rpc(&mut self, tag: u8, pb_req: &[u8]) -> Exchange {
        let tx = frame::build(tag, pb_req);
        let t0 = Instant::now();
        let mut ex = Exchange { tag, tx: tx.clone(), rx: vec![], ms: 0.0, err: None };
        let res = (|| -> Result<(), String> {
            self.sock.write_all(&tx).map_err(|e| format!("отправка: {e}"))?;
            let mut hdr = [0u8; HEADER];
            self.sock.read_exact(&mut hdr).map_err(|e| format!("заголовок ответа: {e}"))?;
            ex.rx.extend_from_slice(&hdr);
            let (len, rtag) = frame::parse_header(&hdr)?;
            let mut body = vec![0u8; len];
            self.sock.read_exact(&mut body).map_err(|e| format!("тело ответа: {e}"))?;
            ex.rx.extend_from_slice(&body);
            if rtag != tag {
                return Err(format!("тег ответа 0x{rtag:02x}, ожидался 0x{tag:02x}"));
            }
            Ok(())
        })();
        ex.ms = t0.elapsed().as_secs_f64() * 1000.0;
        ex.err = res.err();
        ex
    }
}

pub fn body(ex: &Exchange) -> Result<&[u8], String> {
    if let Some(e) = &ex.err {
        return Err(e.clone());
    }
    Ok(&ex.rx[HEADER..])
}

pub fn decode_status(ex: &Exchange) -> Result<pb::GetBlockStatusResponse, String> {
    pb::GetBlockStatusResponse::decode(body(ex)?).map_err(|e| format!("protobuf: {e}"))
}

pub fn decode_devices(ex: &Exchange) -> Result<pb::GetDeviceResponse, String> {
    pb::GetDeviceResponse::decode(body(ex)?).map_err(|e| format!("protobuf: {e}"))
}

pub fn decode_command(ex: &Exchange) -> Result<pb::CommandResponse, String> {
    pb::CommandResponse::decode(body(ex)?).map_err(|e| format!("protobuf: {e}"))
}
