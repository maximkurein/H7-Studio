//! Пошаговая трасса обработки кадра в прошивке STM32H743:
//! от приёма TCP-кадра `[len LE 4][tag][protobuf]` до обработчика устройства,
//! драйвера нижней шины и формирования ответа с CRC-16.

use crate::core::editor;
use crate::core::firmware::Kind;
use crate::core::frame;
use crate::core::pb;
use crate::worker::Txn;
use prost::Message;
use std::path::Path;

#[derive(Clone, Debug)]
pub struct CodeRef {
    pub label: String,
    /// Относительный путь внутри репозитория прошивки (`app/dispatch/dispatch.c`).
    pub rel_path: String,
    /// Подстрока для динамического поиска номера строки в актуальном файле на диске.
    pub anchor: String,
}

impl CodeRef {
    pub fn new(label: impl Into<String>, rel_path: impl Into<String>, anchor: impl Into<String>) -> Self {
        Self { label: label.into(), rel_path: rel_path.into(), anchor: anchor.into() }
    }

    pub fn resolve_line(&self, fw_dir: Option<&Path>) -> Option<usize> {
        let root = fw_dir?;
        editor::find_line(&root.join(&self.rel_path), &self.anchor)
    }
}

#[derive(Clone, Debug)]
pub struct TraceStep {
    pub num: u8,
    pub title: String,
    pub summary: String,
    pub details: Vec<(String, String)>,
    pub refs: Vec<CodeRef>,
}

/// Этапы обработки кадра и где они в коде каждого вида прошивки: `(этап, C, Rust)`.
/// `None` у Rust — этапа в Rust-прошивке ещё нет (обмен nanopb-TCP не реализован).
/// Файл и якорь (подстрока строки) в исходниках прошивки.
pub type Anchor = (&'static str, &'static str);

pub const STAGES: &[(&str, Anchor, Option<Anchor>)] = &[
    ("Приём TCP-кадра [len LE 4][tag][pb]", ("app/net/tcp_server.c", "ugctl_tcp_process_frame"), None),
    ("Разбор protobuf (nanopb / pb_wire)", ("app/proto/pb_wire.c", "pb_"), None),
    ("Диспетчер блока и команды", ("app/dispatch/dispatch.c", "static bool accepts_block_type("), None),
    ("Роль по PG14 (кому отвечать)", ("app/board/board_role.c", "board_role_detect"), Some(("rust/ugctl-core/src/lib.rs", "pub fn from_high_count"))),
    ("Шаг 10 мс", ("app/app_main.c", "app_step_10ms("), Some(("rust/ugctl-core/src/lib.rs", "pub fn step_10ms"))),
    ("Строка лога", ("app/diag/uart_log.c", "void ugctl_log("), Some(("rust/ugctl-core/src/lib.rs", "pub fn log_line"))),
    ("CRC-16 MODBUS ответа", ("app/common/crc16.c", "ugctl_crc16_modbus"), Some(("rust/superloop/src/crc16.rs", "pub fn modbus"))),
];

/// Якорь этапа для выбранного вида прошивки.
pub fn stage_ref(stage: usize, kind: Kind) -> Option<CodeRef> {
    let (label, c, rust) = STAGES.get(stage)?;
    let (path, anchor) = if kind.is_rust() { (*rust)? } else { *c };
    Some(CodeRef::new(*label, path, anchor))
}

/// Трасса с учётом вида прошивки. У Rust-прошивки обмена nanopb ещё нет: вместо цепочки C
/// один шаг с честным объяснением и якорями на то, что в Rust уже есть.
pub fn build_trace_for(t: &Txn, kind: Kind) -> Vec<TraceStep> {
    if !kind.is_rust() {
        return build_trace(t);
    }
    let missing: Vec<String> =
        STAGES.iter().filter(|s| s.2.is_none()).map(|s| s.0.to_string()).collect();
    vec![TraceStep {
        num: 1,
        title: format!("{}: обмен nanopb-TCP не реализован", kind.label()),
        summary: "Кадр не обрабатывается прошивкой: в Rust-версии пока нет Ethernet/TCP и кодека protobuf. Трасса C-прошивки к ней не относится.".into(),
        details: vec![
            ("Нет в Rust".into(), missing.join("; ")),
            ("Путь к обмену".into(), "embassy-net на ETH H743 + FFI к app/dispatch и pb_wire.c, затем micropb (см. ROADMAP 1.7.0)".into()),
        ],
        refs: (0..STAGES.len()).filter_map(|i| stage_ref(i, kind)).collect(),
    }]
}

/// Построить подробную цепочку прохождения транзакции `t` внутри прошивки.
pub fn build_trace(t: &Txn) -> Vec<TraceStep> {
    let mut steps = Vec::new();
    let req_pb = if t.tx.len() >= frame::HEADER { &t.tx[frame::HEADER..] } else { &[] };
    let resp_pb = if t.rx.len() >= frame::HEADER { &t.rx[frame::HEADER..] } else { &[] };

    // 1. Приём TCP-кадра и разбор заголовка
    let mut s1_details = vec![
        ("Источник".into(), if t.external { "Внешний клиент (ugctl-node / UGCTL)".into() } else { "H7 Studio".into() }),
        (
            "Заголовок (5 Б)".into(),
            if t.tx.len() >= frame::HEADER {
                frame::hex(&t.tx[..frame::HEADER])
            } else {
                "короткий кадр".into()
            },
        ),
        ("RPC-тег".into(), format!("0x{:02x} ({})", t.tag, frame::tag_name(t.tag))),
        ("Длина protobuf".into(), format!("{} байт (всего кадр {} байт)", req_pb.len(), t.tx.len())),
    ];
    if !req_pb.is_empty() {
        s1_details.push(("Protobuf RX (hex)".into(), frame::hex(req_pb)));
    }
    steps.push(TraceStep {
        num: 1,
        title: "Приём TCP-кадра и проверка заголовка".into(),
        summary: format!(
            "ugctl_tcp_process_frame() читает [len LE 4 = {}][tag = 0x{:02x}] и проверяет границы буфера.",
            req_pb.len(),
            t.tag
        ),
        details: s1_details,
        refs: vec![
            CodeRef::new("ugctl_tcp_process_frame", "app/net/tcp_server.c", "ugctl_tcp_process_frame("),
            CodeRef::new("ugctl_frame_parse_header", "app/net/proto_framing.c", "ugctl_frame_parse_header("),
        ],
    });

    // 2–4. Ветвление по RPC-тегу
    match t.tag {
        frame::TAG_SEND_COMMAND => {
            match pb::CommandRequest::decode(req_pb) {
                Ok(req) => {
                    let payload_desc = match &req.payload {
                        Some(pb::Payload::SetLedState(p)) => format!("SetLedState (field 5): state = {}", p.state),
                        Some(pb::Payload::SetAttenuator(p)) => {
                            format!("SetAttenuator (field 6): {:.2} дБ", p.attenuation_value_db)
                        }
                        Some(pb::Payload::Generic(b)) => {
                            format!("generic_payload (field 100): {} Б [{}]", b.len(), frame::hex(b))
                        }
                        None => "нет (пустой payload)".into(),
                    };
                    steps.push(TraceStep {
                        num: 2,
                        title: "Декодирование Protobuf (CommandRequest)".into(),
                        summary: format!(
                            "pb_decode_command_request() разобрал {} {} (block_type={}).",
                            pb::cmd_name(req.command_code),
                            req.device_id,
                            pb::block_name(req.block_type)
                        ),
                        details: vec![
                            (
                                "block_type (field 1)".into(),
                                format!("{} ({})", req.block_type, pb::block_name(req.block_type)),
                            ),
                            ("device_id (field 2)".into(), req.device_id.clone()),
                            (
                                "command_code (field 3)".into(),
                                format!("{} ({})", req.command_code, pb::cmd_name(req.command_code)),
                            ),
                            ("payload".into(), payload_desc),
                        ],
                        refs: vec![
                            CodeRef::new(
                                "pb_decode_command_request",
                                "app/proto/pb_wire.c",
                                "pb_decode_command_request(",
                            ),
                            CodeRef::new(
                                "device_control.proto",
                                "app/proto/device_control.proto",
                                "message CommandRequest",
                            ),
                        ],
                    });

                    steps.push(TraceStep {
                        num: 3,
                        title: "Диспетчер команд и проверка роли".into(),
                        summary: "ugctl_dispatch_command() проверяет роль платы (BU/BZ/UNDEFINED) и выбирает обработчик.".into(),
                        details: vec![
                            ("Проверка роли".into(), "accepts_block_type(req->block_type) · в UNDEFINED только READ firmware/uptime/event_log".into()),
                            ("Маршрутизация".into(), "handle_common_device() → bu_devices_handle() / bz_devices_handle()".into()),
                        ],
                        refs: vec![
                            CodeRef::new("ugctl_dispatch_command", "app/dispatch/dispatch.c", "void ugctl_dispatch_command("),
                            CodeRef::new("accepts_block_type", "app/dispatch/dispatch.c", "static bool accepts_block_type("),
                        ],
                    });

                    let (h_summary, h_details, h_refs) = map_device_handler(&req.device_id, req.command_code);
                    steps.push(TraceStep {
                        num: 4,
                        title: format!("Обработчик устройства «{}» и драйвер шины", req.device_id),
                        summary: h_summary,
                        details: h_details,
                        refs: h_refs,
                    });
                }
                Err(e) => {
                    steps.push(TraceStep {
                        num: 2,
                        title: "Ошибка декодирования Protobuf".into(),
                        summary: format!("pb_decode_command_request() вернул ошибку: {e}"),
                        details: vec![("Сырые байты".into(), frame::hex(req_pb))],
                        refs: vec![CodeRef::new(
                            "pb_decode_command_request",
                            "app/proto/pb_wire.c",
                            "pb_decode_command_request(",
                        )],
                    });
                }
            }

            // 5. Формирование ответа и CRC-16
            let mut s5_details = Vec::new();
            let s5_summary = match pb::CommandResponse::decode(resp_pb) {
                Ok(resp) => {
                    s5_details.push((
                        "status (field 1)".into(),
                        format!("{} ({})", resp.status, pb::status_name(resp.status)),
                    ));
                    s5_details.push(("message (field 2)".into(), resp.message.clone()));
                    if !resp.read_data.is_empty() {
                        s5_details.push((
                            "read_data (field 3)".into(),
                            format!("{} Б: {}", resp.read_data.len(), frame::hex(&resp.read_data)),
                        ));
                        if let Some(rd) = frame::decode_read_data(&resp.read_data) {
                            s5_details.push((
                                "Разбор read_data".into(),
                                format!(
                                    "block_id=0x{:02x} · тело [{}] · CRC-16 {}{}",
                                    rd.block_id,
                                    frame::hex(&rd.body),
                                    if rd.crc_ok { "OK" } else { "ОШИБКА" },
                                    if rd.meaning.is_empty() { String::new() } else { format!(" · {}", rd.meaning) }
                                ),
                            ));
                        }
                    }
                    s5_details.push(("Ответный кадр TX (hex)".into(), frame::hex(&t.rx)));
                    format!(
                        "pb_encode_command_response() + ugctl_frame_build(): {} ({} Б, {:.1} мс).",
                        pb::status_name(resp.status),
                        t.rx.len(),
                        t.ms
                    )
                }
                Err(e) => {
                    s5_details.push(("Ошибка декодирования ответа".into(), e.to_string()));
                    s5_details.push(("Сырой ответ (hex)".into(), frame::hex(&t.rx)));
                    "Ответ не декодирован или соединение закрыто.".into()
                }
            };
            steps.push(TraceStep {
                num: 5,
                title: "Формирование ответа, CRC-16 и отправка кадра".into(),
                summary: s5_summary,
                details: s5_details,
                refs: vec![
                    CodeRef::new("ugctl_crc16_append", "app/common/crc16.c", "ugctl_crc16_append("),
                    CodeRef::new("pb_encode_command_response", "app/proto/pb_wire.c", "pb_encode_command_response("),
                    CodeRef::new("ugctl_frame_build", "app/net/proto_framing.c", "ugctl_frame_build("),
                ],
            });
        }
        frame::TAG_GET_BLOCK_STATUS => {
            steps.push(TraceStep {
                num: 2,
                title: "Сборка статуса блока (GetBlockStatus)".into(),
                summary: "ugctl_dispatch_block_status() заполняет роль PG14, версию прошивки и счётчики LinkStats."
                    .into(),
                details: match pb::GetBlockStatusResponse::decode(resp_pb) {
                    Ok(s) => {
                        let mut d = vec![
                            ("block_type".into(), format!("{} ({})", s.block_type, pb::block_name(s.block_type))),
                            ("connected".into(), s.connected.to_string()),
                            ("status_message".into(), s.status_message),
                        ];
                        for k in ["board_role", "board_jumper", "board_jumper_state", "board_role_last", "board_kind"] {
                            if let Some(v) = s.parameters.get(k) {
                                d.push((k.into(), v.clone()));
                            }
                        }
                        if let Some(l) = s.link_stats {
                            d.push((
                                "link_stats".into(),
                                format!(
                                    "ok={} crc_err={} frame_err={} src={}",
                                    l.frames_ok, l.crc_errors, l.frame_errors, l.source
                                ),
                            ));
                        }
                        d
                    }
                    Err(e) => vec![("Ошибка".into(), e.to_string())],
                },
                refs: vec![
                    CodeRef::new(
                        "ugctl_dispatch_block_status",
                        "app/dispatch/dispatch.c",
                        "void ugctl_dispatch_block_status(",
                    ),
                    CodeRef::new(
                        "pb_encode_block_status_response",
                        "app/proto/pb_wire.c",
                        "pb_encode_block_status_response(",
                    ),
                    CodeRef::new("board_role.c", "app/board/board_role.c", "board_role_detect("),
                ],
            });
        }
        frame::TAG_GET_DEVICES => {
            let count = pb::GetDeviceResponse::decode(resp_pb).map(|d| d.devices.len()).unwrap_or(0);
            steps.push(TraceStep {
                num: 2,
                title: "Выдача списка устройств роли (GetDevices)".into(),
                summary: format!("ugctl_dispatch_rpc() перебирает карту шин текущей роли и отдаёт {count} устройств."),
                details: vec![
                    ("Карты шин".into(), "UGCTL_BU_BUS_MAP (50) или UGCTL_BZ_BUS_MAP (37)".into()),
                    ("Размер ответа".into(), format!("{} байт ({:.1} мс)", t.rx.len(), t.ms)),
                ],
                refs: vec![
                    CodeRef::new("UGCTL_RPC_GET_DEVICES", "app/dispatch/dispatch.c", "UGCTL_RPC_GET_DEVICES"),
                    CodeRef::new("ugctl_bus_map_bu.h", "app/gen/ugctl_bus_map_bu.h", "UGCTL_BU_BUS_MAP"),
                    CodeRef::new("ugctl_bus_map_bz.h", "app/gen/ugctl_bus_map_bz.h", "UGCTL_BZ_BUS_MAP"),
                ],
            });
        }
        _ => {
            steps.push(TraceStep {
                num: 2,
                title: "Неизвестный RPC-тег".into(),
                summary: "ugctl_dispatch_rpc() вернул 0 байт — tcp_server.c фиксирует ошибку кадра и закрывает сокет."
                    .into(),
                details: vec![("Тег".into(), format!("0x{:02x}", t.tag))],
                refs: vec![
                    CodeRef::new("ugctl_dispatch_rpc", "app/dispatch/dispatch.c", "ugctl_dispatch_rpc("),
                    CodeRef::new("ugctl_tcp_process_frame", "app/net/tcp_server.c", "ugctl_tcp_process_frame("),
                ],
            });
        }
    }

    steps
}

fn map_device_handler(id: &str, cmd: i32) -> (String, Vec<(String, String)>, Vec<CodeRef>) {
    let mut details = vec![("Устройство".into(), id.to_string()), ("Команда".into(), pb::cmd_name(cmd).to_string())];

    if id.ends_with("_controller_firmware") {
        details.push((
            "Формат ответа".into(),
            "[block_id][major][minor][patch][day][month][year][CRC16_LO][CRC16_HI]".into(),
        ));
        return (
            "Общий обработчик версии прошивки: читает макросы из version.h (синхронизируется из version.json).".into(),
            details,
            vec![
                CodeRef::new("dispatch.c (_controller_firmware)", "app/dispatch/dispatch.c", "_controller_firmware"),
                CodeRef::new("ugctl_version_encode", "app/common/version.c", "ugctl_version_encode("),
                CodeRef::new("version.h (макросы версии)", "app/common/version.h", "UGCTL_FW_MAJOR"),
            ],
        );
    }
    if id.ends_with("_server_uptime") {
        details.push(("Формат ответа".into(), "[block_id][0x01][uptime_ms BE 8 Б][CRC16]".into()));
        return (
            "Общий обработчик аптайма (64-битный монотонный счётчик мс от HAL tick).".into(),
            details,
            vec![
                CodeRef::new("dispatch.c (_server_uptime)", "app/dispatch/dispatch.c", "_server_uptime"),
                CodeRef::new("uptime.c", "app/common/uptime.c", "ugctl_uptime_ms("),
            ],
        );
    }
    if id.ends_with("_time_sync") {
        return (
            "Синхронизация Unix-времени (PARAM/WRITE задаёт смещение, READ возвращает 13 Б с CRC16).".into(),
            details,
            vec![
                CodeRef::new("dispatch.c (_time_sync)", "app/dispatch/dispatch.c", "_time_sync"),
                CodeRef::new("time_sync.c", "app/common/time_sync.c", "ugctl_time_sync"),
            ],
        );
    }
    if id.ends_with("_block_state") {
        return (
            "Формирование 16-байтного слова BLOCK_STATE по датчикам, порогам THR1, состоянию процесса и перемычки PG14.".into(),
            details,
            vec![
                CodeRef::new("dispatch.c (_block_state)", "app/dispatch/dispatch.c", "_block_state"),
                CodeRef::new("block_state.c", "app/common/block_state.c", "ugctl_block_state_build("),
                CodeRef::new("thresholds.c", "app/common/thresholds.c", "ugctl_thresholds_eval"),
            ],
        );
    }
    if id.ends_with("_event_log") {
        return (
            "Кольцевой журнал событий (64 записи: BOOT, ROLE_CHANGED, LIMIT_REACHED, FAULT).".into(),
            details,
            vec![
                CodeRef::new("dispatch.c (_event_log)", "app/dispatch/dispatch.c", "_event_log"),
                CodeRef::new("event_log.c", "app/common/event_log.c", "ugctl_event_log"),
            ],
        );
    }
    if id.ends_with("_serial") || id.ends_with("_controller_serial") {
        return (
            "Чтение/запись серийного номера блока или контроллера.".into(),
            details,
            vec![
                CodeRef::new("dispatch.c (serial)", "app/dispatch/dispatch.c", "_serial"),
                CodeRef::new("serial.c", "app/common/serial.c", "ugctl_serial"),
            ],
        );
    }
    if id.contains("_memory_") || id.ends_with("_ram") || id.ends_with("_rom") {
        return (
            "Протокол памяти (INIT / ADDR_SIZE / чтение-запись окон RAM/ROM/EXT_RAM/EXT_ROM и таблицы THR1).".into(),
            details,
            vec![
                CodeRef::new("dispatch.c (memory)", "app/dispatch/dispatch.c", "_memory_addr_size"),
                CodeRef::new("memory_proto.c", "app/common/memory_proto.c", "ugctl_mem_"),
                CodeRef::new("thresholds.c (THR1)", "app/common/thresholds.c", "ugctl_thresholds_decode_blob"),
            ],
        );
    }
    if id == "system_controller"
        || id.contains("_block_attenuation")
        || id.contains("_block_delay")
        || id.contains("_block_speed_direction")
    {
        return (
            "Движок процесса (START/STOP, INIT пределов и дискрета, скорость изменения; шаг 50 мс БУ / 10 мс БЗ)."
                .into(),
            details,
            vec![
                CodeRef::new("dispatch.c (process)", "app/dispatch/dispatch.c", "system_controller"),
                CodeRef::new("process.c", "app/common/process.c", "ugctl_process_"),
            ],
        );
    }

    // Роль БУ
    if id.starts_with("bu_") {
        if id == "bu_attenuator_output" {
            details.push((
                "Нижняя шина".into(),
                "UART_B (USART2 PD5/PD6) → RS-232 5559ИН1Т → RUDAT-4000-120 (SCPI)".into(),
            ));
            return (
                "Выходной аттенюатор RUDAT-4000-120 (0..120 дБ, шаг 0.25 дБ).".into(),
                details,
                vec![
                    CodeRef::new(
                        "bu_devices.c (attenuator_output)",
                        "app/role_bu/bu_devices.c",
                        "bu_attenuator_output",
                    ),
                    CodeRef::new("rudat_uart.c", "app/drivers/rudat_uart.c", "rudat_"),
                ],
            );
        }
        if id == "bu_attenuator_pom" {
            details.push(("Нижняя шина".into(), "SPI2 (PB10/PB15 + LE PB12) → ZX76-31R5A-SPS+ (6 бит, 0.5 дБ)".into()));
            return (
                "Аттенюатор ПОМ ZX76 по 3-проводному SPI.".into(),
                details,
                vec![
                    CodeRef::new("bu_devices.c (attenuator_pom)", "app/role_bu/bu_devices.c", "bu_attenuator_pom"),
                    CodeRef::new("spi3w_zx76.c", "app/drivers/spi3w_zx76.c", "zx76_"),
                ],
            );
        }
        if id.starts_with("bu_attenuator_")
            || id.starts_with("bu_rfswitch_")
            || id.starts_with("bu_rf_amp_")
            || id == "bu_mkvc_a1"
        {
            details.push((
                "Нижняя шина".into(),
                "16-бит шина PF0..PF15 (DIR PG15) + защёлки 1564ИР23 (стробы PG0..PG6)".into(),
            ));
            return (
                "Управление трактом БУ через банки параллельных защёлок 1564ИР23.".into(),
                details,
                vec![
                    CodeRef::new("bu_devices.c", "app/role_bu/bu_devices.c", id),
                    CodeRef::new("par_1564ir23.c", "app/drivers/par_1564ir23.c", "par1564_"),
                ],
            );
        }
        if id.starts_with("bu_temperature_sensor_") {
            let is_adc = id.ends_with("_4");
            details.push((
                "Нижняя шина".into(),
                if is_adc {
                    "SPI1 (SPI_A PB3/4/5) → АЦП 5115НВ015, канал TEMP детектора ZX47".into()
                } else {
                    "1-Wire (PC10 TX / PC11 RX, VT1.1/VT1.2) → DS18B20".into()
                },
            ));
            return (
                "Чтение датчика температуры БУ.".into(),
                details,
                vec![
                    CodeRef::new("bu_devices.c (temperature)", "app/role_bu/bu_devices.c", "bu_temperature_sensor_"),
                    if is_adc {
                        CodeRef::new("adc_5115nv015.c", "app/drivers/adc_5115nv015.c", "adc5115_")
                    } else {
                        CodeRef::new("ds18b20_1wire.c", "app/drivers/ds18b20_1wire.c", "ds18b20_")
                    },
                ],
            );
        }
        if id.starts_with("bu_voltage_indicator_") || id == "bu_sd_detector" {
            details.push((
                "Нижняя шина".into(),
                "SPI1 (SPI_A PB3/PB4/PB5, CSTART PC0/PC2, EOC PC8/PC12) → АЦП 5115НВ015".into(),
            ));
            return (
                "Чтение канала 12-битного АЦП 5115НВ015 (DD22/DD23).".into(),
                details,
                vec![
                    CodeRef::new(
                        "bu_devices.c",
                        "app/role_bu/bu_devices.c",
                        if id == "bu_sd_detector" { "bu_sd_detector" } else { "bu_voltage_indicator_" },
                    ),
                    CodeRef::new("adc_5115nv015.c", "app/drivers/adc_5115nv015.c", "adc5115_"),
                ],
            );
        }
        return (
            "Обработчик устройства роли БУ.".into(),
            details,
            vec![
                CodeRef::new("bu_devices.c", "app/role_bu/bu_devices.c", id),
                CodeRef::new("bu_devices_handle", "app/role_bu/bu_devices.c", "bu_devices_handle("),
            ],
        );
    }

    // Роль БЗ
    if id.starts_with("bz_") {
        if id.starts_with("bz_pom_") || id.starts_with("bz_prom_") {
            details.push((
                "Нижняя шина".into(),
                "UART_B (USART2 PD5/PD6 + DE PG10) → RS-485 DD28 5559ИН2Т → MP2320TX/RX".into(),
            ));
            return (
                "Обмен с оптическими модулями MP2320 по полудуплексному RS-485.".into(),
                details,
                vec![
                    CodeRef::new("bz_devices.c (pom/prom)", "app/role_bz/bz_devices.c", "bz_pom_"),
                    CodeRef::new("rs485_mp2320.c", "app/drivers/rs485_mp2320.c", "mp2320_"),
                ],
            );
        }
        if id == "bz_afc_corrector" {
            details.push(("Нижняя шина".into(), "SPI2 (PB10/PB15 + RST_R PD4) → ЦАП 1272ПН3Т (0–5 В)".into()));
            return (
                "Управление корректором АЧХ через SPI-ЦАП 1272ПН3Т.".into(),
                details,
                vec![
                    CodeRef::new("bz_devices.c (afc_corrector)", "app/role_bz/bz_devices.c", "bz_afc_corrector"),
                    CodeRef::new("dac_1272pn3.c", "app/drivers/dac_1272pn3.c", "dac1272_"),
                ],
            );
        }
        if id == "bz_lzp" || id.starts_with("bz_mvok_") || id == "bz_attenuator_correcting" {
            details
                .push(("Нижняя шина".into(), "16-бит шина PF0..PF15 + защёлки 1564ИР23 (PG0/PG1/PG8 LE_ЛМЗ)".into()));
            return (
                "Управление ЛЗП PADL3-20 / МВОК / аттенюатором БЗ через параллельные защёлки.".into(),
                details,
                vec![
                    CodeRef::new("bz_devices.c", "app/role_bz/bz_devices.c", id),
                    CodeRef::new("par_1564ir23.c", "app/drivers/par_1564ir23.c", "par1564_"),
                ],
            );
        }
        if id.starts_with("bz_temperature_sensor_") {
            details.push(("Нижняя шина".into(), "1-Wire (PC10 TX / PC11 RX) → DS18B20".into()));
            return (
                "Чтение датчика температуры БЗ по 1-Wire.".into(),
                details,
                vec![
                    CodeRef::new("bz_devices.c (temperature)", "app/role_bz/bz_devices.c", "bz_temperature_sensor_"),
                    CodeRef::new("ds18b20_1wire.c", "app/drivers/ds18b20_1wire.c", "ds18b20_"),
                ],
            );
        }
        if id.starts_with("bz_voltage_indicator_") {
            details.push(("Нижняя шина".into(), "SPI1 (SPI_A PB3/PB4/PB5) → АЦП 5115НВ015".into()));
            return (
                "Чтение канала АЦП 5115НВ015 в БЗ.".into(),
                details,
                vec![
                    CodeRef::new("bz_devices.c (voltage)", "app/role_bz/bz_devices.c", "bz_voltage_indicator_"),
                    CodeRef::new("adc_5115nv015.c", "app/drivers/adc_5115nv015.c", "adc5115_"),
                ],
            );
        }
        return (
            "Обработчик устройства роли БЗ.".into(),
            details,
            vec![
                CodeRef::new("bz_devices.c", "app/role_bz/bz_devices.c", id),
                CodeRef::new("bz_devices_handle", "app/role_bz/bz_devices.c", "bz_devices_handle("),
            ],
        );
    }

    (
        "Устройство маршрутизируется через общий диспетчер.".into(),
        details,
        vec![CodeRef::new("dispatch.c", "app/dispatch/dispatch.c", "ugctl_dispatch_command(")],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trace_maps_bu_firmware_and_attenuator() {
        let req = pb::CommandRequest {
            block_type: pb::BLOCK_BU,
            device_id: "bu_controller_firmware".into(),
            command_code: pb::CMD_READ,
            payload: None,
        };
        let resp = pb::CommandResponse {
            status: 1,
            message: "Firmware v1.0.1".into(),
            read_data: vec![0x01, 0x01, 0x00, 0x01, 0x0b, 0x01, 0x1a, 0xfa, 0x74],
        };
        let txn = Txn {
            t: 1.0,
            tag: frame::TAG_SEND_COMMAND,
            what: "READ bu_controller_firmware".into(),
            tx: frame::build(frame::TAG_SEND_COMMAND, &req.encode_to_vec()),
            rx: frame::build(frame::TAG_SEND_COMMAND, &resp.encode_to_vec()),
            ms: 0.4,
            result: "SUCCESS".into(),
            ok: true,
            external: true,
            diff: None,
        };
        let steps = build_trace(&txn);
        assert_eq!(steps.len(), 5);
        assert!(steps[3].refs.iter().any(|r| r.rel_path == "app/common/version.c"));
        assert!(steps[4].details.iter().any(|(_, v)| v.contains("CRC-16 OK")));

        let (_, _, refs) = map_device_handler("bu_attenuator_output", pb::CMD_WRITE);
        assert!(refs.iter().any(|r| r.rel_path == "app/drivers/rudat_uart.c"));

        assert_eq!(build_trace_for(&txn, Kind::C).len(), 5);
        let rust = build_trace_for(&txn, Kind::RustAsync);
        assert_eq!(rust.len(), 1);
        assert!(rust[0].title.contains("не реализован"));
        assert!(rust[0].refs.iter().all(|r| r.rel_path.starts_with("rust/")));
        assert!(rust[0].refs.iter().any(|r| r.rel_path == "rust/ugctl-core/src/lib.rs"));
        assert_eq!(stage_ref(0, Kind::RustSuperloop).map(|r| r.rel_path), None);
        assert_eq!(stage_ref(0, Kind::C).unwrap().rel_path, "app/net/tcp_server.c");
    }

    /// Якоря C находят строки в настоящих файлах прошивки, якоря Rust — в rust/ (если рядом есть).
    #[test]
    fn stage_anchors_resolve() {
        let fw = std::env::var_os("H7_FW_DIR").map(std::path::PathBuf::from).unwrap_or_else(|| "../H743ZI2".into());
        for kind in Kind::ALL {
            for i in 0..STAGES.len() {
                let Some(r) = stage_ref(i, kind) else { continue };
                if fw.join(&r.rel_path).is_file() {
                    assert!(r.resolve_line(Some(&fw)).is_some(), "{kind:?}: {} → {}", r.rel_path, r.anchor);
                }
            }
        }
    }
}
