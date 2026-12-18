//! Подлинность прошивки. Один подход для всех студий: Pill Studio (Blue Pill F103, Black Pill F411)
//! и H7 Studio (NUCLEO-H743ZI2).
//!
//! Пакет v1 — ровно три файла: `manifest.json`, `manifest.sig` (сырые 64 байта r||s, ECDSA P-256 над
//! точными байтами JSON) и `firmware.bin` (непрерывный образ Flash от `flash_base`). Открытый ключ
//! (65 байт SEC1) берётся из отдельного доверенного источника, никогда из пакета.
//!
//! Проверка идёт цепочкой шагов [`Step::CHAIN`]; первая ошибка останавливает цепочку и даёт один из
//! однозначных итогов [`Verdict`]:
//! * **Подлинное** — подпись доверенного ключа верна, образ байт в байт тот, что подписан, пакет для этой платы;
//! * **Ошибочное** — подпись верна, но содержимое не сходится с подписанным (битый или не тот образ,
//!   ошибка упаковки) либо пакет подлинный, но для другой платы или варианта;
//! * **Не подтверждено / подделка** — подписи нет, она не сходится или ключ не доверенный.
//!
//! Последний шаг — сверка Flash платы по SWD с подписанным образом: «на плате подлинное ПО» или
//! «на плате другое ПО».
//!
//! **Файл одинаковый в Pill Studio и H7 Studio: правку переносить в обе.**
#![allow(dead_code)]

use p256::ecdsa::{signature::Verifier, Signature, VerifyingKey};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    fmt,
    fs::{self, File},
    io::Read,
    path::Path,
    sync::Arc,
};

pub const PACKAGE_FILES: [&str; 3] = ["firmware.bin", "manifest.json", "manifest.sig"];
const MANIFEST_MAX: usize = 4096;

/// Как проверить, что байты образа действительно сборка для этой платы.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Payload {
    /// C-суперцикл primGPT: MSP = вершина RAM штатного linker script и ровно одна строка
    /// «<версия> Mmm dd yyyy hh:mm:ss superloop\0», где версия совпадает с подписанной.
    Superloop { stack_top: u32 },
    /// Любая сборка: MSP внутри одной из областей RAM, подписанная строка версии есть в образе.
    Version { ram: &'static [(u32, u32)] },
}

/// Описание цели. Берётся из выбора пользователя в студии, **никогда из пакета**.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spec {
    /// Поле `target` манифеста, например `stm32f411ceu6`.
    pub id: &'static str,
    /// Короткое имя в сообщениях CLI: `F103C8`, `F411CE`, `H743ZI`.
    pub model: &'static str,
    /// Плата для человека: `Black Pill`.
    pub board: &'static str,
    pub flash_base: u32,
    pub flash_size: u32,
    /// Допустимые варианты сборки (`superloop`, `c`, `rust-async` …).
    pub variants: &'static [&'static str],
    pub payload: Payload,
}

/// Шаги цепочки доверия в порядке проверки.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Step {
    Key,
    Signature,
    Manifest,
    Target,
    Image,
    Flash,
}

impl Step {
    pub const CHAIN: [Step; 6] = [Step::Key, Step::Signature, Step::Manifest, Step::Target, Step::Image, Step::Flash];

    pub fn title(self) -> &'static str {
        match self {
            Step::Key => "Ключ",
            Step::Signature => "Подпись",
            Step::Manifest => "Манифест",
            Step::Target => "Плата",
            Step::Image => "Образ",
            Step::Flash => "Flash платы",
        }
    }

    /// Что именно подтверждает шаг.
    pub fn what(self) -> &'static str {
        match self {
            Step::Key => "Открытый ключ издателя из отдельного доверенного источника, не из пакета",
            Step::Signature => "manifest.sig — подпись ECDSA P-256 этим ключом над точными байтами manifest.json",
            Step::Manifest => "Схема v1, отпечаток ключа (key_id), версия, commit и SHA-256 образа в подписанном манифесте",
            Step::Target => "Пакет собран для выбранной платы и варианта: target, вариант, адрес и размер Flash",
            Step::Image => "firmware.bin байт в байт тот, что подписан: длина и SHA-256, векторы сброса и строка версии",
            Step::Flash => "Чтение Flash платы по SWD совпало с подписанным образом",
        }
    }
}

/// Итог проверки пакета. Только [`Verdict::Genuine`] разрешает прошивку.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Подпись верна, образ цел, пакет для этой платы.
    Genuine,
    /// Подлинный пакет издателя, но для другой платы или варианта. Ошибка выбора, не подделка.
    WrongTarget,
    /// Подпись верна, но содержимое не сходится с подписанным: повреждение, не та сборка, ошибка упаковки.
    Faulty,
    /// Подлинность не доказана: подписи нет, она не сходится, ключ не доверенный.
    Forged,
    /// Проверка не состоялась: путь не найден или выбран не тот файл ключа.
    Input,
}

/// Крупная группа итога для инфографики: зелёная, жёлтая, красная, серая.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    Genuine,
    Faulty,
    Forged,
    Unknown,
}

impl Verdict {
    pub fn class(self) -> Class {
        match self {
            Verdict::Genuine => Class::Genuine,
            Verdict::WrongTarget | Verdict::Faulty => Class::Faulty,
            Verdict::Forged => Class::Forged,
            Verdict::Input => Class::Unknown,
        }
    }

    pub fn icon(self) -> &'static str {
        match self.class() {
            Class::Genuine => "✔",
            Class::Faulty => "⚠",
            Class::Forged => "✖",
            Class::Unknown => "?",
        }
    }

    /// Заголовок: однозначно и крупно.
    pub fn headline(self) -> &'static str {
        match self {
            Verdict::Genuine => "ПОДЛИННОЕ ПО — подпись верна, образ цел",
            Verdict::WrongTarget => "ОШИБОЧНОЕ ПО — подлинное, но для другой платы или варианта",
            Verdict::Faulty => "ОШИБОЧНОЕ ПО — содержимое не совпадает с подписанным",
            Verdict::Forged => "НЕ ПОДТВЕРЖДЕНО — возможная подделка",
            Verdict::Input => "ПРОВЕРКА НЕ СОСТОЯЛАСЬ",
        }
    }

    /// Что это значит и что делать.
    pub fn meaning(self) -> &'static str {
        match self {
            Verdict::Genuine => {
                "Издатель подписал именно эти байты своим ключом, и пакет собран для выбранной платы. Можно прошивать."
            }
            Verdict::WrongTarget => {
                "Подпись доверенного ключа верна: это настоящий пакет издателя. Но он собран для другой платы или \
                 варианта. Это ошибка выбора, а не подделка. На эту плату не прошивать."
            }
            Verdict::Faulty => {
                "Подпись доверенного ключа верна, но файлы пакета не сходятся с подписанным: образ повреждён при \
                 копировании, взят не тот или пакет собран с ошибкой. Издатель эти байты не подписывал. Не прошивать: \
                 получите пакет заново."
            }
            Verdict::Forged => {
                "Нет доказательства, что пакет выпустил владелец доверенного ключа: подписи нет, она не сходится или \
                 ключ чужой. Так выглядят и подделка, и чужой неподписанный пакет. Не прошивать."
            }
            Verdict::Input => "Пакет не проверен: проверьте пути к каталогу пакета и к файлу открытого ключа.",
        }
    }

    /// Строка для CLI и журналов.
    pub fn code(self) -> &'static str {
        match self {
            Verdict::Genuine => "GENUINE",
            Verdict::WrongTarget => "WRONG-TARGET",
            Verdict::Faulty => "FAULTY",
            Verdict::Forged => "UNVERIFIED",
            Verdict::Input => "NOT-CHECKED",
        }
    }
}

/// Почему цепочка остановилась.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub step: Step,
    pub verdict: Verdict,
    /// Английский текст для CLI и автотестов (стабильные фрагменты).
    pub detail: String,
    /// Пояснение для человека.
    pub ru: String,
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.detail)
    }
}

fn fail(step: Step, verdict: Verdict, detail: impl Into<String>, ru: impl Into<String>) -> Failure {
    Failure { step, verdict, detail: detail.into(), ru: ru.into() }
}

/// Отметка шага на схеме.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Ok,
    Fail,
    /// Не проверялся: цепочка остановилась раньше или шаг недоступен.
    Skip,
}

/// Отметки всех шагов до Flash по результату проверки пакета.
pub fn marks(result: Option<&Result<VerifiedPackage, Failure>>) -> [Mark; 5] {
    let mut m = [Mark::Skip; 5];
    match result {
        Some(Ok(_)) => m = [Mark::Ok; 5],
        Some(Err(f)) => {
            for (i, step) in Step::CHAIN[..5].iter().enumerate() {
                m[i] = match step.cmp(&f.step) {
                    std::cmp::Ordering::Less => Mark::Ok,
                    std::cmp::Ordering::Equal => Mark::Fail,
                    std::cmp::Ordering::Greater => Mark::Skip,
                };
            }
            if f.verdict == Verdict::Input && f.step == Step::Key {
                m[0] = Mark::Skip;
            }
        }
        None => {}
    }
    m
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestV1 {
    pub schema: u32,
    pub target: String,
    pub variant: String,
    pub version: String,
    pub git_commit: String,
    pub security_counter: u32,
    pub key_id: String,
    pub flash_base: u32,
    pub flash_size: u32,
    pub image_size: u32,
    pub image_sha256: String,
}

/// Пакет, прошедший всю цепочку до Flash. Создаётся только [`verify_package`].
#[derive(Clone)]
pub struct VerifiedPackage {
    manifest: ManifestV1,
    image: Arc<[u8]>,
    evidence: [u8; 32],
}

impl fmt::Debug for VerifiedPackage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "VerifiedPackage({} {} {})", self.manifest.target, self.manifest.variant, self.manifest.version)
    }
}

impl VerifiedPackage {
    pub fn manifest(&self) -> &ManifestV1 {
        &self.manifest
    }
    pub fn target(&self) -> &str {
        &self.manifest.target
    }
    pub fn variant(&self) -> &str {
        &self.manifest.variant
    }
    pub fn version(&self) -> &str {
        &self.manifest.version
    }
    pub fn image_sha256(&self) -> &str {
        &self.manifest.image_sha256
    }
    /// Короткий отпечаток ключа: первые 16 hex SHA-256 открытого ключа.
    pub fn key_short(&self) -> &str {
        &self.manifest.key_id[..16]
    }
    pub fn base(&self) -> u32 {
        self.manifest.flash_base
    }
    /// Проверенные байты образа. Только их можно писать в плату.
    pub fn image(&self) -> Arc<[u8]> {
        self.image.clone()
    }
    /// Отпечаток всего проверенного: ключ, подпись, манифест.
    pub fn evidence(&self) -> [u8; 32] {
        self.evidence
    }
    /// Те же ключ, подпись, манифест и байты образа.
    pub fn same_artifact(&self, fresh: &Self) -> bool {
        self.evidence == fresh.evidence && self.image == fresh.image
    }
}

fn read_file(path: &Path, max: usize) -> Result<Vec<u8>, String> {
    let stat = fs::symlink_metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if !stat.is_file() || stat.len() > max as u64 {
        return Err(format!("not a regular file of at most {max} bytes: {}", path.display()));
    }
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(|e| format!("{}: {e}", path.display()))?
        .take((max + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if bytes.len() > max {
        return Err(format!("file exceeds size limit: {}", path.display()));
    }
    Ok(bytes)
}

pub fn hex_sha256(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

fn fixed_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn version_ok(v: &str) -> bool {
    !v.is_empty() && v.len() <= 80 && v.bytes().all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
}

/// Векторы сброса и строка версии: образ действительно сборка для этой цели.
fn validate_payload(spec: &Spec, image: &[u8], version: &str) -> Result<(), Failure> {
    let bad_vectors = || {
        fail(
            Step::Image,
            Verdict::Faulty,
            "reset vectors do not match selected target or signed extent",
            "Векторы сброса не подходят этой плате: образ собран для другого чипа или linker script.",
        )
    };
    let vectors = image.get(..8).ok_or_else(bad_vectors)?;
    let sp = u32::from_le_bytes(vectors[..4].try_into().unwrap());
    let reset = u32::from_le_bytes(vectors[4..].try_into().unwrap());
    let pc = reset & !1;
    let end = spec.flash_base + image.len() as u32;
    if reset & 1 == 0 || pc < spec.flash_base + 8 || pc + 2 > end {
        return Err(bad_vectors());
    }
    match spec.payload {
        Payload::Superloop { stack_top } => {
            if sp != stack_top {
                return Err(bad_vectors());
            }
            if superloop_banners(image).next() != Some(version.as_bytes()) || superloop_banners(image).nth(1).is_some() {
                return Err(fail(
                    Step::Image,
                    Verdict::Faulty,
                    "signed version does not match a unique Superloop banner",
                    "Строка версии внутри образа не совпадает с подписанной: в пакете другая сборка.",
                ));
            }
        }
        Payload::Version { ram } => {
            if sp % 8 != 0 || !ram.iter().any(|&(a, b)| a < sp && sp <= b) {
                return Err(bad_vectors());
            }
            if !image.windows(version.len()).any(|w| w == version.as_bytes()) {
                return Err(fail(
                    Step::Image,
                    Verdict::Faulty,
                    "signed version string not found in the image",
                    "Подписанной строки версии нет внутри образа: в пакете другая сборка.",
                ));
            }
        }
    }
    Ok(())
}

/// Строки «<версия> Mmm dd yyyy hh:mm:ss superloop\0» суперцикла primGPT (все, включая конфликтующие).
fn superloop_banners(image: &[u8]) -> impl Iterator<Item = &[u8]> {
    image.windows(11).enumerate().filter_map(move |(i, s)| {
        if s != b" superloop\0" || i < 21 {
            return None;
        }
        let start = i - 21;
        let stamp = &image[start..i];
        let pattern = b" Aaa dd dddd dd:dd:dd";
        if !stamp.iter().zip(pattern).enumerate().all(|(j, (&v, &p))| match p {
            b'A' => v.is_ascii_uppercase(),
            b'a' => v.is_ascii_lowercase(),
            b'd' => v.is_ascii_digit() || (j == 5 && v == b' '),
            _ => v == p,
        }) {
            return None;
        }
        let prefix = &image[..start];
        let name = &prefix[prefix.iter().rposition(|b| !(0x20..=0x7e).contains(b)).map_or(0, |j| j + 1)..];
        if name.is_empty()
            || name.len() > 80
            || !name[0].is_ascii_alphanumeric()
            || !name.iter().all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(b))
        {
            return None;
        }
        Some(name)
    })
}

/// Вся цепочка от ключа до образа. `variant`: `Some` — ровно этот вариант, `None` — любой из `spec.variants`.
pub fn verify_package(
    package: &Path,
    trusted_key: &Path,
    spec: &Spec,
    variant: Option<&str>,
) -> Result<VerifiedPackage, Failure> {
    // 1. Ключ
    let pkg = package
        .canonicalize()
        .map_err(|e| fail(Step::Key, Verdict::Input, format!("package: {e}"), format!("Каталог пакета не открывается: {e}")))?;
    let key_path = trusted_key
        .canonicalize()
        .map_err(|e| fail(Step::Key, Verdict::Input, format!("trusted key: {e}"), format!("Файл ключа не открывается: {e}")))?;
    if key_path.starts_with(&pkg) {
        return Err(fail(
            Step::Key,
            Verdict::Forged,
            "trusted key must come from outside the package directory",
            "Ключ взят из самого пакета: так «подтверждается» что угодно. Нужен ключ из отдельного доверенного источника.",
        ));
    }
    let key = read_file(&key_path, 65).map_err(|e| {
        fail(Step::Key, Verdict::Input, e, "Файл ключа не подходит: нужен открытый ключ P-256 SEC1 ровно 65 байт (.sec1).")
    })?;
    if key.len() != 65 || key[0] != 0x04 {
        return Err(fail(
            Step::Key,
            Verdict::Input,
            "trusted key must be a 65-byte uncompressed SEC1 P-256 point",
            "Файл ключа не подходит: нужен открытый ключ P-256 SEC1 ровно 65 байт (.sec1).",
        ));
    }
    let public = VerifyingKey::from_sec1_bytes(&key)
        .map_err(|_| fail(Step::Key, Verdict::Input, "invalid trusted P-256 key", "Файл ключа повреждён: это не точка кривой P-256."))?;

    // 2. Подпись
    let mut names = vec![];
    for e in fs::read_dir(&pkg).map_err(|e| fail(Step::Key, Verdict::Input, format!("package: {e}"), format!("Каталог пакета не читается: {e}")))? {
        let e = e.map_err(|e| fail(Step::Key, Verdict::Input, format!("package: {e}"), format!("Каталог пакета не читается: {e}")))?;
        names.push(e.file_name());
    }
    let has = |n: &str| names.iter().any(|x| x == n);
    if !has("manifest.sig") {
        return Err(fail(
            Step::Signature,
            Verdict::Forged,
            "missing package files: manifest.sig (the package is not signed)",
            "В пакете нет файла подписи manifest.sig: ПО не подписано, его происхождение ничем не подтверждено.",
        ));
    }
    if !has("manifest.json") {
        return Err(fail(
            Step::Signature,
            Verdict::Forged,
            "missing package files: manifest.json",
            "В пакете нет manifest.json: подписывать нечего, происхождение не подтверждено.",
        ));
    }
    let manifest_bytes = read_file(&pkg.join("manifest.json"), MANIFEST_MAX)
        .map_err(|e| fail(Step::Signature, Verdict::Forged, e, "manifest.json не читается или слишком велик."))?;
    let sig_bytes = read_file(&pkg.join("manifest.sig"), 64)
        .map_err(|_| fail(Step::Signature, Verdict::Forged, "expected valid raw P-256 r||s signature (64 bytes)", "Файл подписи испорчен: нужно ровно 64 байта r||s."))?;
    let signature = Signature::from_slice(&sig_bytes).map_err(|_| {
        fail(Step::Signature, Verdict::Forged, "expected valid raw P-256 r||s signature (64 bytes)", "Файл подписи испорчен: нужно ровно 64 байта r||s.")
    })?;
    public.verify(&manifest_bytes, &signature).map_err(|_| {
        fail(
            Step::Signature,
            Verdict::Forged,
            "manifest signature invalid for trusted key",
            "Подпись не сходится с доверенным ключом: манифест изменён после подписи или подписан чужим ключом.",
        )
    })?;

    // 3. Манифест (уже подлинный: дальше любые несоответствия — ошибка, а не подделка)
    if names.len() != PACKAGE_FILES.len() || !has("firmware.bin") {
        let detail = if has("firmware.bin") {
            "unexpected package entry (exactly three files are required)"
        } else {
            "missing package files: firmware.bin"
        };
        return Err(fail(
            Step::Manifest,
            Verdict::Faulty,
            detail,
            "Состав пакета неверный: нужны ровно три файла manifest.json, manifest.sig, firmware.bin.",
        ));
    }
    let m: ManifestV1 = serde_json::from_slice(&manifest_bytes).map_err(|e| {
        fail(Step::Manifest, Verdict::Faulty, format!("manifest format: {e}"), format!("Подписанный манифест не по формату v1: {e}"))
    })?;
    let unsupported = format!("unsupported schema, target or firmware variant: expected {} {}", spec.id, spec.variants.join("/"));
    if m.schema != 1 {
        return Err(fail(Step::Manifest, Verdict::Faulty, unsupported, format!("Схема манифеста {} не поддерживается (нужна 1).", m.schema)));
    }
    if m.key_id != hex_sha256(&key) {
        return Err(fail(
            Step::Manifest,
            Verdict::Faulty,
            "signed key_id does not match the trusted key",
            "Отпечаток ключа в манифесте не совпадает с доверенным ключом: ошибка упаковки.",
        ));
    }
    if !fixed_hex(&m.git_commit, 40) || !fixed_hex(&m.image_sha256, 64) || !version_ok(&m.version) {
        return Err(fail(
            Step::Manifest,
            Verdict::Faulty,
            "invalid version, Git commit or image SHA-256",
            "В манифесте неверная версия, commit или SHA-256.",
        ));
    }

    // 4. Плата и вариант
    if m.target != spec.id {
        return Err(fail(
            Step::Target,
            Verdict::WrongTarget,
            unsupported,
            format!("Пакет собран для {}, а выбрана плата {} ({}).", m.target, spec.board, spec.id),
        ));
    }
    let variant_ok = spec.variants.contains(&m.variant.as_str()) && variant.is_none_or(|v| v == m.variant);
    if !variant_ok {
        let want = variant.map_or_else(|| spec.variants.join(" / "), str::to_string);
        return Err(fail(
            Step::Target,
            Verdict::WrongTarget,
            unsupported,
            format!("Пакет — вариант «{}», а нужен «{want}».", m.variant),
        ));
    }
    if m.flash_base != spec.flash_base || m.flash_size != spec.flash_size || !(8..=spec.flash_size).contains(&m.image_size) {
        return Err(fail(
            Step::Target,
            Verdict::Faulty,
            format!("invalid {} flash address, length or capacity", spec.model),
            format!(
                "Адрес или размер Flash в манифесте не подходят {} (0x{:08X}, {} КиБ).",
                spec.model,
                spec.flash_base,
                spec.flash_size / 1024
            ),
        ));
    }

    // 5. Образ
    let differs = || {
        fail(
            Step::Image,
            Verdict::Faulty,
            "firmware image length or SHA-256 differs from signed manifest",
            "firmware.bin не совпадает с подписанным (длина или SHA-256): файл повреждён или заменён после подписи.",
        )
    };
    let image = read_file(&pkg.join("firmware.bin"), m.image_size as usize).map_err(|_| differs())?;
    if image.len() != m.image_size as usize || hex_sha256(&image) != m.image_sha256 {
        return Err(differs());
    }
    validate_payload(spec, &image, &m.version)?;

    let mut context = Sha256::new();
    context.update(&key);
    context.update(&sig_bytes);
    context.update(&manifest_bytes);
    Ok(VerifiedPackage { manifest: m, image: image.into(), evidence: context.finalize().into() })
}

/// Что лежит во Flash платы относительно подписанного образа.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OnBoard {
    /// Байт в байт подписанный образ.
    Genuine { bytes: usize },
    /// Первое отличие — по этому адресу.
    Other { at: u32 },
    /// Flash не прочиталась.
    Unread(String),
}

impl OnBoard {
    pub fn headline(&self) -> String {
        match self {
            OnBoard::Genuine { .. } => "НА ПЛАТЕ ПОДЛИННОЕ ПО — Flash совпадает с подписанным образом".into(),
            OnBoard::Other { at } => format!("НА ПЛАТЕ ДРУГОЕ ПО — отличие с 0x{at:08X}"),
            OnBoard::Unread(_) => "FLASH ПЛАТЫ НЕ ПРОЧИТАНА".into(),
        }
    }
    pub fn meaning(&self) -> String {
        match self {
            OnBoard::Genuine { bytes } => format!(
                "Прочитано по SWD {bytes} Б: ровно те байты, что подписал издатель. Остаток Flash за образом не сверяется."
            ),
            OnBoard::Other { .. } => "В плате не тот образ, что подписан: сборка разработчика, старая версия, сбой записи \
                 или подмена. Чтобы на плате было подлинное ПО — «Прошить проверенный пакет»."
                .into(),
            OnBoard::Unread(e) => format!("Сверка не состоялась: {e}"),
        }
    }
    pub fn class(&self) -> Class {
        match self {
            OnBoard::Genuine { .. } => Class::Genuine,
            OnBoard::Other { .. } => Class::Forged,
            OnBoard::Unread(_) => Class::Unknown,
        }
    }
}

/// Сверить Flash с образом блоками по 1 КиБ. `read(addr, len)` возвращает ровно `len` байт.
pub fn compare_flash(image: &[u8], base: u32, mut read: impl FnMut(u32, usize) -> Result<Vec<u8>, String>) -> OnBoard {
    for (i, block) in image.chunks(1024).enumerate() {
        let addr = base + (i * 1024) as u32;
        let got = match read(addr, block.len()) {
            Ok(g) => g,
            Err(e) => return OnBoard::Unread(e),
        };
        if got.len() < block.len() {
            return OnBoard::Unread(format!("прочитано {} Б вместо {} с 0x{addr:08X}", got.len(), block.len()));
        }
        if let Some(k) = block.iter().zip(&got).position(|(a, b)| a != b) {
            return OnBoard::Other { at: addr + k as u32 };
        }
    }
    OnBoard::Genuine { bytes: image.len() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use p256::ecdsa::{signature::Signer, SigningKey};
    use std::path::PathBuf;

    const SPEC: Spec = Spec {
        id: "stm32test",
        model: "TEST",
        board: "Test board",
        flash_base: 0x0800_0000,
        flash_size: 4096,
        variants: &["superloop"],
        payload: Payload::Superloop { stack_top: 0x2000_5000 },
    };

    fn image() -> Vec<u8> {
        let mut v = 0x2000_5000u32.to_le_bytes().to_vec();
        v.extend_from_slice(&(0x0800_0009u32).to_le_bytes());
        v.extend_from_slice(b"\x00\x00v1.2 Dec  1 2026 10:11:12 superloop\0");
        v
    }

    struct Fixture {
        dir: PathBuf,
        key: PathBuf,
        signer: SigningKey,
    }

    impl Fixture {
        fn new(name: &str) -> Fixture {
            let dir = std::env::temp_dir().join(format!("fwtrust-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(dir.join("pkg")).unwrap();
            let signer = SigningKey::from_slice(&[7u8; 32]).unwrap();
            let public = signer.verifying_key().to_encoded_point(false);
            let key = dir.join("trusted.sec1");
            fs::write(&key, public.as_bytes()).unwrap();
            let f = Fixture { dir, key, signer };
            f.write(&image(), |_| {});
            f
        }
        fn pkg(&self) -> PathBuf {
            self.dir.join("pkg")
        }
        fn write(&self, img: &[u8], edit: impl FnOnce(&mut serde_json::Value)) {
            let public = fs::read(&self.key).unwrap();
            let mut m = serde_json::json!({
                "schema": 1, "target": "stm32test", "variant": "superloop", "version": "v1.2",
                "git_commit": "a".repeat(40), "security_counter": 1, "key_id": hex_sha256(&public),
                "flash_base": 0x0800_0000u32, "flash_size": 4096, "image_size": img.len(), "image_sha256": hex_sha256(img),
            });
            edit(&mut m);
            let raw = serde_json::to_vec(&m).unwrap();
            let sig: Signature = self.signer.sign(&raw);
            fs::write(self.pkg().join("manifest.json"), &raw).unwrap();
            fs::write(self.pkg().join("manifest.sig"), sig.to_bytes()).unwrap();
            fs::write(self.pkg().join("firmware.bin"), img).unwrap();
        }
        fn check(&self) -> Result<VerifiedPackage, Failure> {
            verify_package(&self.pkg(), &self.key, &SPEC, Some("superloop"))
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    fn verdict(r: Result<VerifiedPackage, Failure>) -> (Step, Verdict) {
        let f = r.unwrap_err();
        (f.step, f.verdict)
    }

    #[test]
    fn genuine_package_passes_every_step() {
        let f = Fixture::new("ok");
        let v = f.check().unwrap();
        assert_eq!(v.version(), "v1.2");
        assert_eq!(marks(Some(&Ok(v))), [Mark::Ok; 5]);
    }

    #[test]
    fn corrupted_image_is_faulty_not_forged() {
        let f = Fixture::new("bad-image");
        let mut img = image();
        *img.last_mut().unwrap() ^= 1;
        fs::write(f.pkg().join("firmware.bin"), &img).unwrap();
        assert_eq!(verdict(f.check()), (Step::Image, Verdict::Faulty));
        fs::write(f.pkg().join("firmware.bin"), &image()[..20]).unwrap();
        assert_eq!(verdict(f.check()), (Step::Image, Verdict::Faulty));
    }

    #[test]
    fn edited_manifest_or_missing_signature_is_forged() {
        let f = Fixture::new("forged");
        let path = f.pkg().join("manifest.json");
        let raw = fs::read(&path).unwrap();
        fs::write(&path, String::from_utf8(raw).unwrap().replace("v1.2", "v1.3")).unwrap();
        let r = f.check();
        assert_eq!(verdict(r.clone()), (Step::Signature, Verdict::Forged));
        assert_eq!(marks(Some(&r)), [Mark::Ok, Mark::Fail, Mark::Skip, Mark::Skip, Mark::Skip]);
        fs::remove_file(f.pkg().join("manifest.sig")).unwrap();
        assert_eq!(verdict(f.check()), (Step::Signature, Verdict::Forged));
    }

    #[test]
    fn other_key_or_key_from_package_is_forged() {
        let f = Fixture::new("other-key");
        let other = SigningKey::from_slice(&[9u8; 32]).unwrap().verifying_key().to_encoded_point(false);
        let other_path = f.dir.join("other.sec1");
        fs::write(&other_path, other.as_bytes()).unwrap();
        assert_eq!(verdict(verify_package(&f.pkg(), &other_path, &SPEC, None)), (Step::Signature, Verdict::Forged));
        let inside = f.pkg().join("key.sec1");
        fs::copy(&f.key, &inside).unwrap();
        assert_eq!(verdict(verify_package(&f.pkg(), &inside, &SPEC, None)), (Step::Key, Verdict::Forged));
    }

    #[test]
    fn genuine_package_for_another_board_or_variant_is_wrong_target() {
        let f = Fixture::new("wrong-target");
        f.write(&image(), |m| m["target"] = "stm32other".into());
        assert_eq!(verdict(f.check()), (Step::Target, Verdict::WrongTarget));
        f.write(&image(), |m| m["variant"] = "rtos".into());
        assert_eq!(verdict(f.check()), (Step::Target, Verdict::WrongTarget));
        f.write(&image(), |m| m["flash_size"] = 8192.into());
        assert_eq!(verdict(f.check()), (Step::Target, Verdict::Faulty));
    }

    #[test]
    fn signed_but_inconsistent_build_is_faulty() {
        let f = Fixture::new("inconsistent");
        f.write(&image(), |m| m["version"] = "v9".into());
        assert_eq!(verdict(f.check()), (Step::Image, Verdict::Faulty));
        f.write(&image(), |m| m["key_id"] = "0".repeat(64).into());
        assert_eq!(verdict(f.check()), (Step::Manifest, Verdict::Faulty));
        f.write(&image(), |m| m["extra"] = true.into());
        assert_eq!(verdict(f.check()), (Step::Manifest, Verdict::Faulty));
        let mut wrong_sp = image();
        wrong_sp[..4].copy_from_slice(&0x2002_0000u32.to_le_bytes());
        f.write(&wrong_sp, |_| {});
        assert_eq!(verdict(f.check()), (Step::Image, Verdict::Faulty));
    }

    #[test]
    fn bad_paths_are_input_errors() {
        let f = Fixture::new("input");
        assert_eq!(verdict(verify_package(&f.dir.join("nope"), &f.key, &SPEC, None)).1, Verdict::Input);
        fs::write(f.dir.join("short.sec1"), [4u8; 10]).unwrap();
        assert_eq!(verdict(verify_package(&f.pkg(), &f.dir.join("short.sec1"), &SPEC, None)).1, Verdict::Input);
    }

    #[test]
    fn version_payload_checks_ram_and_string() {
        const RAM: &[(u32, u32)] = &[(0x2000_0000, 0x2002_0000), (0x2400_0000, 0x2408_0000)];
        let spec = Spec { payload: Payload::Version { ram: RAM }, variants: &["c", "rust-async"], ..SPEC };
        let mut img = 0x2408_0000u32.to_le_bytes().to_vec();
        img.extend_from_slice(&0x0800_0009u32.to_le_bytes());
        img.extend_from_slice(b"..1.1.1..");
        assert!(validate_payload(&spec, &img, "1.1.1").is_ok());
        assert!(validate_payload(&spec, &img, "1.1.2").is_err());
        img[..4].copy_from_slice(&0x3000_0000u32.to_le_bytes());
        assert!(validate_payload(&spec, &img, "1.1.1").is_err());
    }

    #[test]
    fn flash_compare_reports_genuine_other_and_unread() {
        let img: Vec<u8> = (0..3000u32).map(|i| i as u8).collect();
        let flash = img.clone();
        let read = |a: u32, n: usize| Ok(flash[(a - 0x0800_0000) as usize..][..n].to_vec());
        assert_eq!(compare_flash(&img, 0x0800_0000, read), OnBoard::Genuine { bytes: 3000 });
        let mut other = img.clone();
        other[2050] ^= 0xff;
        let read = |a: u32, n: usize| Ok(other[(a - 0x0800_0000) as usize..][..n].to_vec());
        assert_eq!(compare_flash(&img, 0x0800_0000, read), OnBoard::Other { at: 0x0800_0802 });
        assert!(matches!(compare_flash(&img, 0x0800_0000, |_, _| Err("обрыв".into())), OnBoard::Unread(_)));
        assert!(matches!(compare_flash(&img, 0x0800_0000, |_, n| Ok(vec![0; n - 1])), OnBoard::Unread(_)));
    }
}
