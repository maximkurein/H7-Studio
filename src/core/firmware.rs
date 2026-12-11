//! Поиск исходников прошивки для сборки студии и горячей пересборки платы.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub struct Source {
    pub path: PathBuf,
    pub version: Option<[u32; 3]>,
    version_mtime: Option<SystemTime>,
}

impl Source {
    pub fn open(path: PathBuf) -> Option<Self> {
        let app = path.join("app");
        if !app.join("app_main.c").is_file() {
            return None;
        }
        let header = app.join("common/version.h");
        let version = fs::read_to_string(&header).ok().and_then(|s| {
            let value = s.lines().find_map(|line| {
                let mut words = line.split_whitespace();
                (words.next()? == "#define" && words.next()? == "UGCTL_FW_VERSION_STR").then(|| words.next()).flatten()
            })?;
            let mut parts = value.trim_matches('"').split('.');
            let version = [parts.next()?.parse().ok()?, parts.next()?.parse().ok()?, parts.next()?.parse().ok()?];
            parts.next().is_none().then_some(version)
        });
        let version_mtime =
            fs::metadata(&header).or_else(|_| fs::metadata(app.join("app_main.c"))).and_then(|m| m.modified()).ok();
        Some(Self { path, version, version_mtime })
    }
}

pub fn discover(mut paths: Vec<PathBuf>, anchors: impl IntoIterator<Item = PathBuf>) -> Vec<Source> {
    let mut roots: Vec<PathBuf> =
        anchors.into_iter().flat_map(|p| p.ancestors().take(4).map(Path::to_path_buf).collect::<Vec<_>>()).collect();
    if let Some(home) = std::env::home_dir() {
        roots.push(home.join("Project"));
    }
    if cfg!(windows) {
        roots.push(PathBuf::from(r"C:\Project"));
    }
    for root in roots {
        paths.push(root.join("target/h7-firmware"));
        for parent in [&root, &root.join("ProjectSTM"), &root.join("ProjectSTM32")] {
            for name in ["H743ZI2", "STM32H743"] {
                paths.push(parent.join(name));
            }
        }
    }
    let mut seen = std::collections::HashSet::new();
    let mut resolved = std::collections::HashSet::new();
    let mut sources: Vec<_> = paths
        .into_iter()
        .filter(|p| seen.insert(p.clone()))
        .filter_map(Source::open)
        .filter(|s| resolved.insert(s.path.canonicalize().unwrap_or_else(|_| s.path.clone())))
        .collect();
    sources.sort_by_key(|s| std::cmp::Reverse((s.version, s.version_mtime)));
    sources
}

pub fn latest_app_mtime(fw_dir: &Path) -> Option<u64> {
    fn walk(dir: &Path) -> Option<SystemTime> {
        fs::read_dir(dir)
            .ok()?
            .flatten()
            .filter_map(|entry| {
                let kind = entry.file_type().ok()?;
                if kind.is_dir() {
                    walk(&entry.path())
                } else if entry.path().extension().and_then(|s| s.to_str()).is_some_and(|e| matches!(e, "c" | "h")) {
                    entry.metadata().ok()?.modified().ok()
                } else {
                    None
                }
            })
            .max()
    }
    let micros = walk(&fw_dir.join("app"))?.duration_since(UNIX_EPOCH).ok()?.as_micros();
    u64::try_from(micros).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_both_project_layouts_and_sorts_firmware_versions_numerically() {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("h7-firmware-discovery-{}-{stamp}", std::process::id()));
        let older = root.join("ProjectSTM32/H743ZI2");
        let newer = root.join("ProjectSTM/H743ZI2");
        for (path, version) in [(&newer, "1.10.0"), (&older, "1.2.9")] {
            fs::create_dir_all(path.join("app/common")).unwrap();
            fs::write(path.join("app/app_main.c"), "").unwrap();
            fs::write(path.join("app/common/version.h"), format!("#define UGCTL_FW_VERSION_STR \"{version}\"\n"))
                .unwrap();
        }
        let found = discover(vec![older.clone()], [root.clone()])
            .into_iter()
            .map(|s| s.path)
            .filter(|p| p.starts_with(&root))
            .collect::<Vec<_>>();
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(found, vec![newer, older]);
    }
}
