//! Разбор `device_control.proto` и `device_control.options` (nanopb) для удобного
//! справочника прямо внутри H7 Studio.
//!
//! Источник: живые файлы из папки прошивки (`app/proto/device_control.{proto,options}`),
//! а если прошивка недоступна на диске — встроенный снимок, сохранённый при сборке.

use std::collections::HashMap;
use std::path::Path;

pub const EMBEDDED_PROTO: &str = include_str!(concat!(env!("OUT_DIR"), "/embedded_device_control.proto"));
pub const EMBEDDED_OPTIONS: &str = include_str!(concat!(env!("OUT_DIR"), "/embedded_device_control.options"));

pub const PROTO_REL: &str = "app/proto/device_control.proto";
pub const OPTIONS_REL: &str = "app/proto/device_control.options";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SourceKind {
    LiveDisk(String),
    Embedded,
    Missing,
}

#[derive(Clone, Debug)]
pub struct EnumVal {
    pub name: String,
    pub number: i32,
    pub comment: String,
    pub line: usize,
}

#[derive(Clone, Debug)]
pub struct EnumDef {
    pub name: String,
    pub comment: String,
    pub line: usize,
    pub values: Vec<EnumVal>,
}

#[derive(Clone, Debug)]
pub struct FieldDef {
    pub name: String,
    pub ty: String,
    pub tag: u32,
    pub repeated: bool,
    pub is_map: bool,
    pub oneof: Option<String>,
    pub comment: String,
    pub line: usize,
    /// Ограничения nanopb из `device_control.options` (например `max_size:48`).
    pub nanopb_limits: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct MsgDef {
    pub name: String,
    pub comment: String,
    pub line: usize,
    pub fields: Vec<FieldDef>,
    pub nested_enums: Vec<EnumDef>,
}

#[derive(Clone, Debug)]
pub struct RpcDef {
    pub name: String,
    pub req: String,
    pub req_stream: bool,
    pub resp: String,
    pub resp_stream: bool,
    pub comment: String,
    pub line: usize,
    /// Тег в nanopb-TCP прошивке STM32H743 (если реализован на плате).
    pub tcp_tag: Option<u8>,
}

#[derive(Clone, Debug)]
pub struct ServiceDef {
    pub name: String,
    pub comment: String,
    pub line: usize,
    pub rpcs: Vec<RpcDef>,
}

#[derive(Clone, Debug)]
pub struct OptionRule {
    pub target: String,
    pub constraint: String,
    pub line: usize,
}

#[derive(Clone, Debug)]
pub struct ProtoDoc {
    pub source: SourceKind,
    pub raw_proto: String,
    pub raw_options: String,
    pub syntax: String,
    pub package: String,
    pub services: Vec<ServiceDef>,
    pub messages: Vec<MsgDef>,
    pub enums: Vec<EnumDef>,
    pub options: Vec<OptionRule>,
}

impl ProtoDoc {
    /// Загрузить `.proto` и `.options` с диска (если есть папка прошивки) или из встроенного снимка.
    pub fn load(fw_dir: Option<&Path>) -> Self {
        if let Some(root) = fw_dir {
            let p = root.join(PROTO_REL);
            if let Ok(raw_proto) = std::fs::read_to_string(&p) {
                let o = root.join(OPTIONS_REL);
                let raw_options = std::fs::read_to_string(&o).unwrap_or_else(|_| EMBEDDED_OPTIONS.to_string());
                return Self::parse(
                    raw_proto,
                    raw_options,
                    SourceKind::LiveDisk(p.display().to_string()),
                );
            }
        }
        if !EMBEDDED_PROTO.trim().is_empty() {
            return Self::parse(
                EMBEDDED_PROTO.to_string(),
                EMBEDDED_OPTIONS.to_string(),
                SourceKind::Embedded,
            );
        }
        Self::parse(String::new(), String::new(), SourceKind::Missing)
    }

    pub fn parse(raw_proto: String, raw_options: String, source: SourceKind) -> Self {
        let options = parse_options(&raw_options);
        let mut opt_map: HashMap<String, Vec<String>> = HashMap::new();
        for o in &options {
            // Сопоставляем и по полному имени (`devicecontrol.CommandRequest.device_id`),
            // и по короткому (`CommandRequest.device_id`).
            opt_map.entry(o.target.clone()).or_default().push(o.constraint.clone());
            if let Some((_, rest)) = o.target.split_once('.') {
                opt_map.entry(rest.to_string()).or_default().push(o.constraint.clone());
            }
        }

        let mut syntax = String::new();
        let mut package = String::new();
        let mut services = Vec::new();
        let mut messages = Vec::new();
        let mut enums = Vec::new();

        #[derive(Clone, Debug)]
        enum Scope {
            Msg(usize),
            EnumTop(usize),
            EnumNested(usize, usize),
            Oneof(usize, String),
            Service(usize),
        }

        let mut stack: Vec<Scope> = Vec::new();
        let mut pending_comments: Vec<String> = Vec::new();

        for (idx, raw_line) in raw_proto.lines().enumerate() {
            let line_no = idx + 1;
            let (code_part, inline_comment) = split_comment(raw_line);
            let code = code_part.trim();

            if code.is_empty() {
                if let Some(c) = inline_comment {
                    let t = c.trim();
                    if !t.is_empty() && !t.chars().all(|ch| ch == '-' || ch == '=' || ch == '+') {
                        pending_comments.push(t.to_string());
                    }
                } else {
                    pending_comments.clear();
                }
                continue;
            }

            let leading = join_comments(&mut pending_comments);

            // Закрытие блока `}`
            if code == "}" || code.starts_with("}") {
                stack.pop();
                continue;
            }

            // Верхний уровень: syntax / package
            if stack.is_empty() {
                if let Some(rest) = code.strip_prefix("syntax") {
                    if let Some(v) = extract_quoted(rest) {
                        syntax = v;
                    }
                    continue;
                }
                if let Some(rest) = code.strip_prefix("package") {
                    package = rest.trim().trim_end_matches(';').trim().to_string();
                    continue;
                }
            }

            // Начало `service Name {`
            if let Some(name) = parse_block_head(code, "service") {
                services.push(ServiceDef {
                    name,
                    comment: leading,
                    line: line_no,
                    rpcs: Vec::new(),
                });
                let si = services.len() - 1;
                if !code.contains('}') {
                    stack.push(Scope::Service(si));
                }
                continue;
            }

            // Начало `message Name {`
            if let Some(name) = parse_block_head(code, "message") {
                messages.push(MsgDef {
                    name,
                    comment: leading,
                    line: line_no,
                    fields: Vec::new(),
                    nested_enums: Vec::new(),
                });
                let mi = messages.len() - 1;
                if !code.contains('}') {
                    stack.push(Scope::Msg(mi));
                }
                continue;
            }

            // Начало `enum Name {`
            if let Some(name) = parse_block_head(code, "enum") {
                match stack.last().cloned() {
                    Some(Scope::Msg(mi)) => {
                        messages[mi].nested_enums.push(EnumDef {
                            name,
                            comment: leading,
                            line: line_no,
                            values: Vec::new(),
                        });
                        let ei = messages[mi].nested_enums.len() - 1;
                        if !code.contains('}') {
                            stack.push(Scope::EnumNested(mi, ei));
                        }
                    }
                    _ => {
                        enums.push(EnumDef {
                            name,
                            comment: leading,
                            line: line_no,
                            values: Vec::new(),
                        });
                        let ei = enums.len() - 1;
                        if !code.contains('}') {
                            stack.push(Scope::EnumTop(ei));
                        }
                    }
                }
                continue;
            }

            // Начало `oneof name {` внутри message
            if let Some(name) = parse_block_head(code, "oneof") {
                if let Some(Scope::Msg(mi)) = stack.last().cloned() {
                    if !code.contains('}') {
                        stack.push(Scope::Oneof(mi, name));
                    }
                }
                continue;
            }

            // Содержимое активного блока
            let comment = inline_comment
                .map(|c| c.trim().to_string())
                .filter(|c| !c.is_empty())
                .unwrap_or(leading);

            match stack.last().cloned() {
                Some(Scope::EnumTop(ei)) => {
                    if let Some(v) = parse_enum_val(code, line_no, comment) {
                        enums[ei].values.push(v);
                    }
                }
                Some(Scope::EnumNested(mi, ei)) => {
                    if let Some(v) = parse_enum_val(code, line_no, comment) {
                        messages[mi].nested_enums[ei].values.push(v);
                    }
                }
                Some(Scope::Service(si)) => {
                    if let Some(rpc) = parse_rpc(code, line_no, comment) {
                        services[si].rpcs.push(rpc);
                    }
                }
                Some(Scope::Msg(mi)) => {
                    if let Some(mut f) = parse_field(code, line_no, None, comment) {
                        attach_limits(&messages[mi].name, &mut f, &opt_map);
                        messages[mi].fields.push(f);
                    }
                }
                Some(Scope::Oneof(mi, oneof_name)) => {
                    if let Some(mut f) = parse_field(code, line_no, Some(oneof_name), comment) {
                        attach_limits(&messages[mi].name, &mut f, &opt_map);
                        messages[mi].fields.push(f);
                    }
                }
                None => {}
            }
        }

        ProtoDoc {
            source,
            raw_proto,
            raw_options,
            syntax,
            package,
            services,
            messages,
            enums,
            options,
        }
    }

    pub fn has_message(&self, name: &str) -> bool {
        self.messages.iter().any(|m| m.name == name)
    }

    pub fn has_enum(&self, name: &str) -> bool {
        self.enums.iter().any(|e| e.name == name)
    }
}

/// Вычислить байты wire-ключа protobuf `(field_number << 3) | wire_type` в hex (например `08`, `12`, `a2 06`).
pub fn wire_tag_hex(tag: u32, ty: &str, repeated: bool, is_map: bool, is_enum: bool) -> String {
    let wt: u32 = if is_map {
        2
    } else if repeated && matches!(ty, "int32" | "int64" | "uint32" | "uint64" | "bool" | "float" | "double") {
        // В proto3 repeated скаляры по умолчанию packed → wire type 2 (LEN).
        2
    } else if is_enum {
        0
    } else {
        match ty {
            "int32" | "int64" | "uint32" | "uint64" | "sint32" | "sint64" | "bool" => 0,
            "fixed64" | "sfixed64" | "double" => 1,
            "fixed32" | "sfixed32" | "float" => 5,
            _ => 2, // string, bytes, embedded message
        }
    };
    let mut v = (tag << 3) | wt;
    let mut bytes = Vec::new();
    loop {
        let mut b = (v & 0x7F) as u8;
        v >>= 7;
        if v != 0 {
            b |= 0x80;
        }
        bytes.push(b);
        if v == 0 {
            break;
        }
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ")
}

/// Пояснение к wire type для подсказки.
pub fn wire_type_label(ty: &str, is_map: bool, is_enum: bool) -> &'static str {
    if is_map {
        return "LEN (map entry)";
    }
    if is_enum {
        return "VARINT (enum)";
    }
    match ty {
        "int32" | "int64" | "uint32" | "uint64" | "sint32" | "sint64" | "bool" => "VARINT (0)",
        "fixed64" | "sfixed64" | "double" => "I64 (1)",
        "fixed32" | "sfixed32" | "float" => "I32 (5)",
        "string" | "bytes" => "LEN (2)",
        _ => "LEN (message)",
    }
}

fn attach_limits(msg_name: &str, f: &mut FieldDef, opt_map: &HashMap<String, Vec<String>>) {
    let key = format!("{msg_name}.{}", f.name);
    if let Some(lim) = opt_map.get(&key) {
        for x in lim {
            if !f.nanopb_limits.contains(x) {
                f.nanopb_limits.push(x.clone());
            }
        }
    }
    // Для map<string, string> nanopb хранит ограничения на ParametersEntry.key / .value.
    if f.is_map {
        let cap = capitalize(&f.name);
        for suffix in ["key", "value"] {
            let entry_key = format!("{msg_name}.{cap}Entry.{suffix}");
            if let Some(lim) = opt_map.get(&entry_key) {
                for x in lim {
                    let tag = format!("{suffix}:{x}");
                    if !f.nanopb_limits.contains(&tag) {
                        f.nanopb_limits.push(tag);
                    }
                }
            }
        }
    }
}

fn capitalize(s: &str) -> String {
    let mut ch = s.chars();
    match ch.next() {
        Some(first) => first.to_uppercase().collect::<String>() + ch.as_str(),
        None => String::new(),
    }
}

fn parse_options(raw: &str) -> Vec<OptionRule> {
    let mut out = Vec::new();
    for (i, line) in raw.lines().enumerate() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') || t.starts_with("//") {
            continue;
        }
        let mut parts = t.split_whitespace();
        let Some(target) = parts.next() else { continue };
        let rest: Vec<&str> = parts.collect();
        if rest.is_empty() {
            continue;
        }
        out.push(OptionRule {
            target: target.to_string(),
            constraint: rest.join(" "),
            line: i + 1,
        });
    }
    out
}

fn split_comment(line: &str) -> (&str, Option<&str>) {
    let mut in_str = false;
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'"' {
            in_str = !in_str;
        } else if !in_str && i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            return (&line[..i], Some(&line[i + 2..]));
        }
        i += 1;
    }
    (line, None)
}

fn join_comments(buf: &mut Vec<String>) -> String {
    let joined = buf.join(" ");
    buf.clear();
    joined
}

fn extract_quoted(s: &str) -> Option<String> {
    let a = s.find('"')?;
    let rest = &s[a + 1..];
    let b = rest.find('"')?;
    Some(rest[..b].to_string())
}

fn parse_block_head(code: &str, kw: &str) -> Option<String> {
    let rest = code.strip_prefix(kw)?;
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let name = rest.trim().split(|c: char| c.is_whitespace() || c == '{').next()?;
    if name.is_empty() {
        return None;
    }
    Some(name.to_string())
}

fn parse_enum_val(code: &str, line: usize, comment: String) -> Option<EnumVal> {
    let clean = code.trim_end_matches(';').trim();
    let (lhs, rhs) = clean.split_once('=')?;
    let name = lhs.trim().to_string();
    let num_str = rhs.trim().split(|c: char| c.is_whitespace() || c == '[').next()?;
    let number = num_str.parse::<i32>().ok()?;
    Some(EnumVal { name, number, comment, line })
}

fn parse_field(code: &str, line: usize, oneof: Option<String>, comment: String) -> Option<FieldDef> {
    let clean = code.trim_end_matches(';').trim();
    let (lhs, rhs) = clean.split_once('=')?;
    let tag_str = rhs.trim().split(|c: char| c.is_whitespace() || c == '[').next()?;
    let tag = tag_str.parse::<u32>().ok()?;

    let mut lhs = lhs.trim();
    let mut repeated = false;
    if let Some(rest) = lhs.strip_prefix("repeated ") {
        repeated = true;
        lhs = rest.trim();
    } else if let Some(rest) = lhs.strip_prefix("optional ") {
        lhs = rest.trim();
    }

    if lhs.starts_with("map<") {
        let close = lhs.find('>')?;
        let ty = lhs[..=close].replace(' ', "");
        let name = lhs[close + 1..].trim().to_string();
        if name.is_empty() {
            return None;
        }
        return Some(FieldDef {
            name,
            ty,
            tag,
            repeated: true,
            is_map: true,
            oneof,
            comment,
            line,
            nanopb_limits: Vec::new(),
        });
    }

    let mut parts = lhs.split_whitespace();
    let ty = parts.next()?.to_string();
    let name = parts.next()?.to_string();
    Some(FieldDef {
        name,
        ty,
        tag,
        repeated,
        is_map: false,
        oneof,
        comment,
        line,
        nanopb_limits: Vec::new(),
    })
}

fn parse_rpc(code: &str, line: usize, comment: String) -> Option<RpcDef> {
    let rest = code.strip_prefix("rpc")?.trim();
    let open_req = rest.find('(')?;
    let name = rest[..open_req].trim().to_string();
    let after_req = &rest[open_req + 1..];
    let close_req = after_req.find(')')?;
    let req_raw = after_req[..close_req].trim();
    let (req_stream, req) = if let Some(r) = req_raw.strip_prefix("stream ") {
        (true, r.trim().to_string())
    } else {
        (false, req_raw.to_string())
    };

    let after_returns = after_req[close_req + 1..].split("returns").nth(1)?;
    let open_resp = after_returns.find('(')?;
    let after_open = &after_returns[open_resp + 1..];
    let close_resp = after_open.find(')')?;
    let resp_raw = after_open[..close_resp].trim();
    let (resp_stream, resp) = if let Some(r) = resp_raw.strip_prefix("stream ") {
        (true, r.trim().to_string())
    } else {
        (false, resp_raw.to_string())
    };

    let tcp_tag = match name.as_str() {
        "SendCommand" => Some(crate::core::frame::TAG_SEND_COMMAND),
        "GetDevices" => Some(crate::core::frame::TAG_GET_DEVICES),
        "GetBlockStatus" => Some(crate::core::frame::TAG_GET_BLOCK_STATUS),
        _ => None,
    };

    Some(RpcDef {
        name,
        req,
        req_stream,
        resp,
        resp_stream,
        comment,
        line,
        tcp_tag,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_embedded_proto_and_options() {
        if EMBEDDED_PROTO.is_empty() {
            return;
        }
        let doc = ProtoDoc::parse(
            EMBEDDED_PROTO.to_string(),
            EMBEDDED_OPTIONS.to_string(),
            SourceKind::Embedded,
        );
        assert_eq!(doc.syntax, "proto3");
        assert_eq!(doc.package, "devicecontrol");
        assert!(doc.services.iter().any(|s| s.name == "DeviceControlService"));
        assert!(doc.enums.iter().any(|e| e.name == "BlockType"));
        let req = doc.messages.iter().find(|m| m.name == "CommandRequest").expect("CommandRequest");
        let dev_id = req.fields.iter().find(|f| f.name == "device_id").expect("device_id");
        assert_eq!(dev_id.tag, 2);
        assert!(dev_id.nanopb_limits.iter().any(|l| l.contains("max_size:48")));
        let gp = req.fields.iter().find(|f| f.name == "generic_payload").expect("generic_payload");
        assert_eq!(gp.tag, 100);
        assert_eq!(gp.oneof.as_deref(), Some("command_specific_payload"));
        assert_eq!(wire_tag_hex(100, "bytes", false, false, false), "a2 06");
        assert_eq!(wire_tag_hex(1, "BlockType", false, false, true), "08");
    }
}
