use super::session;
use std::{
    fs::File,
    io::{BufRead, Write},
    path::{Path, PathBuf},
};
pub const RTT: &str = "TCP · мс";
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Point {
    pub t: f64,
    pub id: String,
    pub value: Option<f64>,
    pub event: String,
    pub error: bool,
}
impl Point {
    pub fn rtt(t: f64, ms: f64, event: String, error: bool) -> Self {
        Self { t, id: RTT.into(), value: ms.is_finite().then_some(ms), event, error }
    }
}
pub fn sessions() -> Vec<PathBuf> {
    let mut list: Vec<_> = std::fs::read_dir(session::root())
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path().join("scope.jsonl"))
        .filter(|p| p.is_file())
        .collect();
    list.sort();
    list.reverse();
    list
}
pub fn load(path: &Path) -> Result<Vec<Point>, String> {
    let f = File::open(path).map_err(|e| e.to_string())?;
    if f.metadata().map_err(|e| e.to_string())?.len() > 64 * 1024 * 1024 {
        return Err("Сеанс больше 64 МБ".into());
    }
    let mut out = Vec::new();
    for row in std::io::BufReader::new(f).lines() {
        let p: Point = serde_json::from_str(&row.map_err(|e| e.to_string())?)
            .map_err(|e| format!("Строка {}: {e}", out.len() + 1))?;
        if p.t < 0. || p.t > 1e10 || p.value.is_some_and(|v| v.abs() > 1e30) {
            return Err("Замер вне диапазона".into());
        }
        if p.id.len() > 256 || p.event.len() > 8192 {
            return Err("Слишком длинное имя или событие".into());
        }

        out.push(p);
    }
    out.sort_by(|a, b| a.t.total_cmp(&b.t));
    if out.is_empty() {
        return Err("Сеанс пока пуст".into());
    }
    Ok(out)
}
pub fn export(file: &Path, rows: &[(&str, &Point, f64)]) -> std::io::Result<()> {
    let mut out = std::io::BufWriter::new(File::create_new(file)?);
    let quote = |s: &str| {
        let prefix = if s.trim_start().starts_with(['=', '+', '-', '@']) { "'" } else { "" };
        format!("\"{prefix}{}\"", s.replace('"', "\"\""))
    };
    writeln!(out, "run,time_s,channel,value,error,event")?;
    for (run, p, t) in rows {
        writeln!(
            out,
            "{run},{t:.6},{},{},{},{}",
            quote(&p.id),
            p.value.map(|x| x.to_string()).unwrap_or_default(),
            p.error,
            quote(&p.event)
        )?;
    }
    out.flush()
}
pub fn trigger(row: &Point, kind: usize, channel: &str, level: f64) -> bool {
    match kind {
        0 => row.error,
        1 => row.event.starts_with("UGCTL"),
        2 => !row.error && row.id == channel && row.value.is_some_and(|v| v >= level),
        _ => !row.error && row.id == channel && row.value.is_some_and(|v| v <= level),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn replay_and_export() {
        let path = std::env::temp_dir().join(format!("h7scope-{}", std::process::id()));
        let mut row = Point::rtt(2., 4.2, "UGCTL, \"A\"".into(), false);
        assert!(trigger(&row, 1, RTT, 0.));
        assert!(trigger(&row, 2, RTT, 4.));
        assert!(!trigger(&row, 3, RTT, 4.));
        let mut file = File::create_new(&path).unwrap();
        writeln!(file, "{}", serde_json::to_string(&row).unwrap()).unwrap();
        row.t = 1.;
        row.error = true;
        writeln!(file, "{}", serde_json::to_string(&row).unwrap()).unwrap();
        drop(file);
        let trace = load(&path).unwrap();
        assert_eq!(trace[0].t, 1.);
        assert!(trigger(&trace[0], 0, RTT, 0.));
        let csv = path.with_extension("csv");
        export(&csv, &[("A", &trace[1], 1.)]).unwrap();
        assert!(std::fs::read_to_string(&csv).unwrap().contains("\"UGCTL, \"\"A\"\"\""));
        assert!(export(&csv, &[]).is_err());
        std::fs::remove_file(csv).unwrap();
        std::fs::remove_file(path).unwrap();
    }
}
