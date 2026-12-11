//! Мост для UGCTL: H7 Studio сама становится gRPC-сервером `devicecontrol.DeviceControlService`
//! на тех же портах, что UGCTL Server Node (50051 — БУ, 50052 — БЗ), и передаёт запросы UGCTL
//! в своё единственное соединение с платой (настоящей или виртуальной) кадрами nanopb-TCP.
//!
//! Тела gRPC-сообщений идут **как есть**: protobuf `CommandRequest` внутри gRPC и внутри кадра
//! nanopb один и тот же (так же делает мост узла в `backend.rs`). Поэтому прото-кода здесь нет:
//! кодек сырой, маршрут выбирается по пути метода.
//!
//! Работа с платой — в потоке `worker` (через `Job::Bridge`), поэтому запросы студии и UGCTL
//! стоят в одной очереди и не мешают друг другу.

use std::convert::Infallible;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;

use bytes::{Buf, BufMut};
use tokio::sync::{broadcast, oneshot};
use tonic::codec::{Codec, DecodeBuf, Decoder, EncodeBuf, Encoder};
use tonic::codegen::{empty_body, http, Body, BoxFuture, Context, Poll, Service, StdError};
use tonic::server::NamedService;
use tonic::Status;

use super::catalog::Role;
use super::frame;

pub const SERVICE: &str = "devicecontrol.DeviceControlService";
pub const DEFAULT_PORTS: [(Role, u16); 2] = [(Role::Bu, 50051), (Role::Bz, 50052)];

/// Запрос UGCTL, переданный в поток `worker`.
pub struct Call {
    /// Блок, за который отвечает порт, на который пришёл запрос.
    pub role: Role,
    pub tag: u8,
    pub pb: Vec<u8>,
    pub trace: TraceMetadata,
    pub reply: oneshot::Sender<Result<Vec<u8>, Status>>,
}

pub struct TraceMetadata {
    pub peer: String,
    client: String,
    trace_id: String,
    origin: String,
    udp_packet: Vec<u8>,
    proxy_us: u32,
}

impl TraceMetadata {
    fn from_request(req: &tonic::Request<Vec<u8>>) -> Self {
        let header = |key: &str| req.metadata().get(key).and_then(|v| v.to_str().ok());
        // Only the bounded trace headers are published to SubscribeTrace subscribers.
        let text = |key| header(key).unwrap_or_default().chars().take(64).collect();
        let udp_packet = header("x-ugctl-udp")
            .filter(|hex| hex.len() <= 1024 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
            .and_then(|hex| frame::parse_hex(hex).ok())
            .unwrap_or_default();
        Self {
            peer: req.remote_addr().map(|a| a.to_string()).unwrap_or_default(),
            client: text("x-ugctl-client"),
            trace_id: text("x-ugctl-trace-id"),
            origin: text("x-ugctl-origin"),
            udp_packet,
            proxy_us: header("x-ugctl-proxy-us").and_then(|s| s.trim().parse().ok()).unwrap_or_default(),
        }
    }
}

/// Трасса для `SubscribeTrace`: protobuf `TraceEvent`. `request` / `response` — сами сообщения
/// (вложенное сообщение и `bytes` на проводе неотличимы), поэтому они хранятся как байты.
#[derive(Clone, PartialEq, prost::Message)]
pub struct TraceEvent {
    #[prost(uint64, tag = "1")]
    pub seq: u64,
    #[prost(uint64, tag = "2")]
    pub timestamp_unix_ms: u64,
    #[prost(uint32, tag = "3")]
    pub duration_us: u32,
    #[prost(string, tag = "4")]
    pub server: String,
    #[prost(string, tag = "5")]
    pub peer: String,
    #[prost(string, tag = "6")]
    pub client: String,
    #[prost(string, tag = "7")]
    pub trace_id: String,
    #[prost(string, tag = "8")]
    pub origin: String,
    #[prost(bytes = "vec", tag = "9")]
    pub udp_packet: Vec<u8>,
    #[prost(uint32, tag = "10")]
    pub proxy_us: u32,
    #[prost(string, tag = "11")]
    pub handler: String,
    #[prost(bytes = "vec", tag = "12")]
    pub request: Vec<u8>,
    #[prost(bytes = "vec", tag = "13")]
    pub response: Vec<u8>,
}

#[derive(Clone, Copy, Default)]
struct RawCodec;

struct RawEnc;
struct RawDec;

impl Encoder for RawEnc {
    type Item = Vec<u8>;
    type Error = Status;
    fn encode(&mut self, item: Vec<u8>, dst: &mut EncodeBuf<'_>) -> Result<(), Status> {
        dst.put_slice(&item);
        Ok(())
    }
}

impl Decoder for RawDec {
    type Item = Vec<u8>;
    type Error = Status;
    fn decode(&mut self, src: &mut DecodeBuf<'_>) -> Result<Option<Vec<u8>>, Status> {
        Ok(Some(src.copy_to_bytes(src.remaining()).to_vec()))
    }
}

impl Codec for RawCodec {
    type Encode = Vec<u8>;
    type Decode = Vec<u8>;
    type Encoder = RawEnc;
    type Decoder = RawDec;
    fn encoder(&mut self) -> RawEnc {
        RawEnc
    }
    fn decoder(&mut self) -> RawDec {
        RawDec
    }
}

type RawStream = Pin<Box<dyn tokio_stream::Stream<Item = Result<Vec<u8>, Status>> + Send + 'static>>;

#[derive(Clone)]
struct Svc {
    role: Role,
    jobs: Arc<dyn Fn(Call) -> bool + Send + Sync>,
    trace: broadcast::Sender<(i32, Vec<u8>)>,
}

impl Svc {
    async fn call_board(&self, tag: u8, req: tonic::Request<Vec<u8>>) -> Result<tonic::Response<Vec<u8>>, Status> {
        let trace = TraceMetadata::from_request(&req);
        let (reply, rx) = oneshot::channel();
        let call = Call { role: self.role, tag, pb: req.into_inner(), trace, reply };
        if !(self.jobs)(call) {
            return Err(Status::unavailable("H7 Studio закрывается"));
        }
        match rx.await {
            Ok(r) => r.map(tonic::Response::new),
            Err(_) => Err(Status::unavailable("H7 Studio не ответила")),
        }
    }
}

struct Unary(Svc, u8);

impl tonic::server::UnaryService<Vec<u8>> for Unary {
    type Response = Vec<u8>;
    type Future = BoxFuture<tonic::Response<Vec<u8>>, Status>;
    fn call(&mut self, req: tonic::Request<Vec<u8>>) -> Self::Future {
        let (s, tag) = (self.0.clone(), self.1);
        Box::pin(async move { s.call_board(tag, req).await })
    }
}

/// `SubscribeEvents` — плата событий не шлёт: поток открыт и пуст (как у моста узла).
/// `SubscribeTrace` — команды UGCTL, прошедшие через студию.
struct Streaming(Svc, bool);

impl tonic::server::ServerStreamingService<Vec<u8>> for Streaming {
    type Response = Vec<u8>;
    type ResponseStream = RawStream;
    type Future = BoxFuture<tonic::Response<RawStream>, Status>;
    fn call(&mut self, req: tonic::Request<Vec<u8>>) -> Self::Future {
        let (s, trace) = (self.0.clone(), self.1);
        Box::pin(async move {
            if !trace {
                return Ok(tonic::Response::new(Box::pin(tokio_stream::pending()) as RawStream));
            }
            // TraceSubscribeRequest { block_type = 1 }: 0 — все блоки
            let filter = decode_varint_field1(&req.into_inner());
            let rx = s.trace.subscribe();
            let st = tokio_stream::wrappers::BroadcastStream::new(rx);
            let st = tokio_stream::StreamExt::filter_map(st, move |r| match r {
                Ok((bt, ev)) if filter == 0 || bt == filter => Some(Ok(ev)),
                _ => None,
            });
            Ok(tonic::Response::new(Box::pin(st) as RawStream))
        })
    }
}

fn decode_varint_field1(b: &[u8]) -> i32 {
    #[derive(Clone, PartialEq, prost::Message)]
    struct F1 {
        #[prost(int32, tag = "1")]
        v: i32,
    }
    <F1 as prost::Message>::decode(b).map(|f| f.v).unwrap_or(0)
}

impl<B> Service<http::Request<B>> for Svc
where
    B: Body + Send + 'static,
    B::Error: Into<StdError> + Send + 'static,
{
    type Response = http::Response<tonic::body::BoxBody>;
    type Error = Infallible;
    type Future = BoxFuture<Self::Response, Self::Error>;

    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, req: http::Request<B>) -> Self::Future {
        let s = self.clone();
        let method = req.uri().path().rsplit('/').next().unwrap_or("").to_string();
        let tag = match method.as_str() {
            "SendCommand" => Some(frame::TAG_SEND_COMMAND),
            "GetDevices" => Some(frame::TAG_GET_DEVICES),
            "GetBlockStatus" => Some(frame::TAG_GET_BLOCK_STATUS),
            _ => None,
        };
        let known_path = req.uri().path().starts_with(&format!("/{SERVICE}/"));
        Box::pin(async move {
            let mut grpc = tonic::server::Grpc::new(RawCodec);
            Ok(match (known_path, tag, method.as_str()) {
                (true, Some(tag), _) => grpc.unary(Unary(s, tag), req).await,
                (true, None, "SubscribeEvents") => grpc.server_streaming(Streaming(s, false), req).await,
                (true, None, "SubscribeTrace") => grpc.server_streaming(Streaming(s, true), req).await,
                _ => {
                    let mut r = http::Response::new(empty_body());
                    let h = r.headers_mut();
                    h.insert("grpc-status", http::HeaderValue::from(tonic::Code::Unimplemented as i32));
                    h.insert(http::header::CONTENT_TYPE, http::HeaderValue::from_static("application/grpc"));
                    r
                }
            })
        })
    }
}

impl NamedService for Svc {
    const NAME: &'static str = SERVICE;
}

/// Запущенный мост: по серверу на порт. Остановка — при `drop`.
pub struct Bridge {
    rt: Option<tokio::runtime::Runtime>,
    stops: Vec<oneshot::Sender<()>>,
    pub addrs: Vec<(Role, SocketAddr)>,
    trace: broadcast::Sender<(i32, Vec<u8>)>,
    seq: u64,
}

impl Bridge {
    /// Открыть порты. Ошибка привязки любого порта — мост не запускается вовсе.
    pub fn start(
        ip: &str,
        ports: &[(Role, u16)],
        jobs: impl Fn(Call) -> bool + Send + Sync + 'static,
    ) -> Result<Bridge, String> {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("ugctl-bridge")
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        let mut listeners = vec![];
        for (role, port) in ports {
            let a = format!("{ip}:{port}");
            let l = std::net::TcpListener::bind(&a).map_err(|e| {
                if e.kind() == std::io::ErrorKind::AddrInUse {
                    format!("порт {port} занят")
                } else {
                    format!("{a}: {e}")
                }
            })?;
            l.set_nonblocking(true).map_err(|e| e.to_string())?;
            listeners.push((*role, l));
        }
        let jobs: Arc<dyn Fn(Call) -> bool + Send + Sync> = Arc::new(jobs);
        let (trace, _) = broadcast::channel(256);
        let mut stops = vec![];
        let mut addrs = vec![];
        for (role, l) in listeners {
            addrs.push((role, l.local_addr().map_err(|e| e.to_string())?));
            let svc = Svc { role, jobs: jobs.clone(), trace: trace.clone() };
            let (stop, stopped) = oneshot::channel::<()>();
            stops.push(stop);
            rt.spawn(async move {
                let Ok(l) = tokio::net::TcpListener::from_std(l) else { return };
                let incoming = tokio_stream::wrappers::TcpListenerStream::new(l);
                let _ = tonic::transport::Server::builder()
                    .add_service(svc)
                    .serve_with_incoming_shutdown(incoming, async {
                        let _ = stopped.await;
                    })
                    .await;
            });
        }
        Ok(Bridge { rt: Some(rt), stops, addrs, trace, seq: 0 })
    }

    /// Отдать подписчикам `SubscribeTrace` команду UGCTL, прошедшую через студию.
    #[allow(clippy::too_many_arguments)]
    pub fn trace(
        &mut self,
        role: Role,
        block_type: i32,
        meta: TraceMetadata,
        us: u32,
        req: &[u8],
        resp: &[u8],
        handler: &str,
    ) {
        if self.trace.receiver_count() == 0 {
            return;
        }
        self.seq += 1;
        let ev = TraceEvent {
            seq: self.seq,
            timestamp_unix_ms: chrono::Utc::now().timestamp_millis().max(0) as u64,
            duration_us: us,
            server: role.key().into(),
            peer: meta.peer,
            client: meta.client,
            trace_id: meta.trace_id,
            origin: meta.origin,
            udp_packet: meta.udp_packet,
            proxy_us: meta.proxy_us,
            handler: handler.into(),
            request: req.to_vec(),
            response: resp.to_vec(),
        };
        let _ = self.trace.send((block_type, prost::Message::encode_to_vec(&ev)));
    }

    pub fn describe(&self) -> String {
        self.addrs.iter().map(|(r, a)| format!("{} {a}", r.name())).collect::<Vec<_>>().join(" · ")
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        for s in self.stops.drain(..) {
            let _ = s.send(());
        }
        if let Some(rt) = self.rt.take() {
            rt.shutdown_timeout(std::time::Duration::from_millis(500));
        }
    }
}

#[cfg(test)]
pub fn test_codec() -> impl Codec<Encode = Vec<u8>, Decode = Vec<u8>> {
    RawCodec
}

#[cfg(test)]
mod tests {
    use super::*;
    use prost::Message;
    use std::time::Duration;
    use tonic::client::Grpc;
    use tonic::transport::Endpoint;

    #[test]
    fn command_trace_retains_client_metadata() {
        let (jobs, mut calls) = tokio::sync::mpsc::unbounded_channel();
        let mut bridge = Bridge::start("127.0.0.1", &[(Role::Bu, 0)], move |call| jobs.send(call).is_ok()).unwrap();
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            tokio::time::timeout(Duration::from_secs(5), async {
                let channel =
                    Endpoint::from_shared(format!("http://{}", bridge.addrs[0].1)).unwrap().connect().await.unwrap();
                let mut client = Grpc::new(channel);
                client.ready().await.unwrap();
                let path = format!("/{SERVICE}/SubscribeTrace").parse().unwrap();
                let mut events = client
                    .server_streaming(tonic::Request::new(Vec::new()), path, RawCodec)
                    .await
                    .unwrap()
                    .into_inner();

                for (name, id) in [("ugctl-gui", "gui-42"), ("ugctl-gui-poll", ""), ("udp-proxy", ""), ("", "")] {
                    let mut req = tonic::Request::new(vec![8, 2]);
                    if !name.is_empty() {
                        req.metadata_mut().insert("x-ugctl-client", name.parse().unwrap());
                    }
                    if !id.is_empty() {
                        req.metadata_mut().insert("x-ugctl-trace-id", id.parse().unwrap());
                    }
                    if name == "udp-proxy" {
                        req.metadata_mut().insert("x-ugctl-origin", "127.0.0.1:54321".parse().unwrap());
                        req.metadata_mut().insert("x-ugctl-udp", "0aff".parse().unwrap());
                        req.metadata_mut().insert("x-ugctl-proxy-us", "123".parse().unwrap());
                    }
                    client.ready().await.unwrap();
                    let path = format!("/{SERVICE}/SendCommand").parse().unwrap();
                    let (reply, ()) = tokio::join!(client.unary(req, path, RawCodec), async {
                        let call = calls.recv().await.unwrap();
                        let resp = vec![8, 1];
                        bridge.trace(call.role, 2, call.trace, 10, &call.pb, &resp, "test");
                        call.reply.send(Ok(resp)).unwrap();
                    });
                    assert_eq!(reply.unwrap().into_inner(), vec![8, 1]);
                    let bytes = events.message().await.unwrap().unwrap();
                    let ev = TraceEvent::decode(bytes.as_slice()).unwrap();
                    assert_eq!(ev.client, name);
                    assert_eq!(ev.trace_id, id);
                    if name == "udp-proxy" {
                        assert_eq!(ev.origin, "127.0.0.1:54321");
                        assert_eq!(ev.udp_packet, [0x0a, 0xff]);
                        assert_eq!(ev.proxy_us, 123);
                    }
                }
            })
            .await
            .unwrap();
        });
    }
}
