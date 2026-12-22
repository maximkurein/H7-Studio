//! Запись сеанса: лог USART3 и журнал обмена с платой в файлы, чтобы после стенда
//! было что приложить к протоколу испытаний или разобрать сбой.
//! Папка: `~/Documents/H7 Studio/sessions/ГГГГ-ММ-ДД_ЧЧ-ММ-СС/` (`log.txt`, `exchange.csv`, `writes.csv`, `watch.csv`).

use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::PathBuf;

pub struct Session {
    pub dir: PathBuf,
    log: BufWriter<File>,
    txn: BufWriter<File>,
    writes: BufWriter<File>,
    watch: BufWriter<File>,
}

pub fn root() -> PathBuf {
    if cfg!(test) {
        return std::env::temp_dir().join(format!("h7studio-sessions-{}", std::process::id()));
    }
    dirs::document_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("H7 Studio")
        .join("sessions")
}

pub fn stamp() -> String {
    chrono::Local::now().format("%H:%M:%S%.3f").to_string()
}

fn csv(s: &str) -> String {
    if s.contains([',', '"', '\n']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

impl Session {
    pub fn open() -> Result<Session, String> {
        let name = chrono::Local::now().format("%Y-%m-%d_%H-%M-%S%.3f").to_string();
        let dir = root().join(name);
        fs::create_dir_all(root()).and_then(|_| fs::create_dir(&dir)).map_err(|e| format!("{}: {e}", dir.display()))?;
        let f = |n: &str| File::create(dir.join(n)).map(BufWriter::new).map_err(|e| format!("{n}: {e}"));
        let mut txn = f("exchange.csv")?;
        let mut writes = f("writes.csv")?;
        let log = f("log.txt")?;
        let _ = writeln!(txn, "time,addr,what,ms,ok,result,tx_hex,rx_hex");
        let _ = writeln!(writes, "time,device,before,requested,readback,status,ms,message");
        let mut watch = f("watch.csv")?;
        let _ = writeln!(watch, "time,device,value,ok");
        Ok(Session { dir, log, txn, writes, watch })
    }

    pub fn log(&mut self, src: &str, line: &str) {
        let _ = writeln!(self.log, "{} {src:>3} {line}", stamp());
    }

    #[allow(clippy::too_many_arguments)]
    pub fn txn(&mut self, addr: &str, what: &str, ms: f64, ok: bool, result: &str, tx: &[u8], rx: &[u8]) {
        let h = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<Vec<_>>().join(" ");
        let _ = writeln!(
            self.txn,
            "{},{},{},{ms:.2},{},{},{},{}",
            stamp(),
            csv(addr),
            csv(what),
            ok as u8,
            csv(result),
            h(tx),
            h(rx)
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn write(
        &mut self,
        device: &str,
        before: &str,
        requested: &str,
        readback: &str,
        status: &str,
        ms: f64,
        msg: &str,
    ) {
        let _ = writeln!(
            self.writes,
            "{},{},{},{},{},{},{ms:.2},{}",
            stamp(),
            csv(device),
            csv(before),
            csv(requested),
            csv(readback),
            csv(status),
            csv(msg)
        );
        let _ = self.writes.flush();
    }

    /// Показание датчика из наблюдения (или текст ошибки при `ok = false`).
    pub fn watch(&mut self, device: &str, value: &str, ok: bool) -> std::io::Result<()> {
        writeln!(self.watch, "{},{},{},{}", stamp(), csv(device), csv(value), ok as u8)
    }

    pub fn flush(&mut self) {
        let _ = self.watch.flush();
        let _ = self.log.flush();
        let _ = self.txn.flush();
        let _ = self.writes.flush();
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.flush();
    }
}

/// Открыть папку в Finder / Проводнике.
pub fn reveal(dir: &std::path::Path) -> Result<(), String> {
    let _ = fs::create_dir_all(dir);
    let prog = if cfg!(target_os = "macos") {
        "open"
    } else if cfg!(windows) {
        "explorer"
    } else {
        "xdg-open"
    };
    std::process::Command::new(prog).arg(dir).spawn().map(|_| ()).map_err(|e| format!("{prog}: {e}"))
}
