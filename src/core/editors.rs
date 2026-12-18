//! (shared with Pill Studio) The text editor the studio opens a source line in: Zed, VS Code, Cursor,
//! the system's plain editor (TextEdit / Notepad) or a command of your own.
//! An app started from the Dock or Explorer does not inherit the shell PATH,
//! so each editor's install locations are checked before PATH.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Default, Debug)]
#[serde(rename_all = "lowercase")]
pub enum EditorKind {
    /// The first installed of Zed, Cursor, VS Code; else the plain editor.
    #[default]
    Auto,
    Zed,
    VsCode,
    Cursor,
    /// TextEdit on macOS, Notepad on Windows, xdg-open elsewhere. No line jump.
    System,
    /// `editor_cmd`, with `{file}` and `{line}` placeholders.
    Custom,
}

impl EditorKind {
    pub const ALL: [EditorKind; 6] = [Self::Auto, Self::Zed, Self::VsCode, Self::Cursor, Self::System, Self::Custom];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Автоматически",
            Self::Zed => "Zed",
            Self::VsCode => "VS Code",
            Self::Cursor => "Cursor",
            Self::System => {
                if cfg!(windows) {
                    "Блокнот"
                } else if cfg!(target_os = "macos") {
                    "TextEdit"
                } else {
                    "Системный редактор"
                }
            }
            Self::Custom => "Своя команда",
        }
    }
}

/// A resolved editor: which one and the program to start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Editor {
    pub kind: EditorKind,
    pub exe: String,
    /// Only for `Custom`: the whole command line with placeholders.
    pub template: String,
}

impl Editor {
    /// Program and arguments that open `file` at `line`.
    pub fn command(&self, file: &str, line: u32) -> (String, Vec<String>) {
        let at = format!("{file}:{line}");
        match self.kind {
            EditorKind::Zed => (self.exe.clone(), vec![at]),
            EditorKind::VsCode | EditorKind::Cursor | EditorKind::Auto => (self.exe.clone(), vec!["-g".into(), at]),
            EditorKind::System => {
                if cfg!(target_os = "macos") {
                    ("open".into(), vec!["-a".into(), "TextEdit".into(), file.into()])
                } else {
                    (self.exe.clone(), vec![file.into()])
                }
            }
            EditorKind::Custom => custom(&self.template, file, line),
        }
    }

    pub fn jumps_to_line(&self) -> bool {
        self.kind != EditorKind::System && !(self.kind == EditorKind::Custom && self.template.contains("{file}") && !self.template.contains("{line}"))
    }
}

/// Split a command line on spaces outside quotes.
fn split(cmd: &str) -> Vec<String> {
    let (mut out, mut cur, mut quote) = (vec![], String::new(), None);
    for c in cmd.chars() {
        match (c, quote) {
            ('"' | '\'', None) => quote = Some(c),
            (q, Some(open)) if q == open => quote = None,
            (' ', None) => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            _ => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// `code -g {file}:{line}` style template. A bare program (old setting "cursor",
/// "code" or a path) keeps the old `-g file:line` call.
fn custom(template: &str, file: &str, line: u32) -> (String, Vec<String>) {
    if !template.contains("{file}") {
        let exe = template.trim().trim_matches('"').to_string();
        return (exe, vec!["-g".into(), format!("{file}:{line}")]);
    }
    let mut words = split(template).into_iter().map(|w| w.replace("{file}", file).replace("{line}", &line.to_string()));
    let exe = words.next().unwrap_or_default();
    (exe, words.collect())
}

fn first_file(cands: Vec<PathBuf>, on_path: &str) -> Option<String> {
    cands
        .into_iter()
        .find(|p| p.is_file())
        .map(|p| p.to_string_lossy().into_owned())
        .or_else(|| {
            let p = super::config::find_tool(on_path);
            p.is_absolute().then(|| p.to_string_lossy().into_owned())
        })
}

/// Where this editor's command-line launcher is installed.
pub fn find(kind: EditorKind) -> Option<String> {
    let home = dirs::home_dir().unwrap_or_default();
    let local = dirs::data_local_dir().unwrap_or_default();
    match kind {
        EditorKind::Zed => first_file(
            vec![
                "/Applications/Zed.app/Contents/MacOS/cli".into(),
                home.join("Applications/Zed.app/Contents/MacOS/cli"),
                "/usr/local/bin/zed".into(),
                home.join(".local/bin/zed"),
                local.join(r"Programs\Zed\bin\zed.exe"),
            ],
            "zed",
        ),
        EditorKind::VsCode => first_file(
            vec![
                "/Applications/Visual Studio Code.app/Contents/Resources/app/bin/code".into(),
                home.join("Applications/Visual Studio Code.app/Contents/Resources/app/bin/code"),
                "/usr/local/bin/code".into(),
                "/opt/homebrew/bin/code".into(),
                local.join(r"Programs\Microsoft VS Code\bin\code.cmd"),
                "/usr/bin/code".into(),
            ],
            "code",
        ),
        EditorKind::Cursor => first_file(
            vec![
                "/Applications/Cursor.app/Contents/Resources/app/bin/cursor".into(),
                home.join("Applications/Cursor.app/Contents/Resources/app/bin/cursor"),
                local.join(r"Programs\cursor\resources\app\bin\cursor.cmd"),
                local.join(r"Programs\cursor\Cursor.exe"),
            ],
            "cursor",
        ),
        EditorKind::System => Some(if cfg!(windows) {
            "notepad.exe".into()
        } else if cfg!(target_os = "macos") {
            "open".into()
        } else {
            "xdg-open".into()
        }),
        EditorKind::Auto | EditorKind::Custom => None,
    }
}

/// The editor to use for `kind` (and the custom command, if any).
pub fn resolve(kind: EditorKind, cmd: &str) -> Option<Editor> {
    let cmd = cmd.trim();
    let make = |kind, exe: String| Editor { kind, exe, template: String::new() };
    match kind {
        // an older config has only `editor_cmd`: keep using it
        EditorKind::Auto if !cmd.is_empty() => Some(Editor { kind: EditorKind::Custom, exe: String::new(), template: cmd.into() }),
        EditorKind::Auto => [EditorKind::Zed, EditorKind::Cursor, EditorKind::VsCode, EditorKind::System]
            .into_iter()
            .find_map(|k| find(k).map(|exe| make(k, exe))),
        EditorKind::Custom => (!cmd.is_empty()).then(|| Editor { kind, exe: String::new(), template: cmd.into() }),
        k => find(k).map(|exe| make(k, exe)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ed(kind: EditorKind, exe: &str, template: &str) -> Editor {
        Editor { kind, exe: exe.into(), template: template.into() }
    }

    #[test]
    fn command_lines() {
        assert_eq!(ed(EditorKind::Zed, "zed", "").command("/a/b.c", 7), ("zed".into(), vec!["/a/b.c:7".into()]));
        assert_eq!(ed(EditorKind::VsCode, "code", "").command("/a/b.c", 7), ("code".into(), vec!["-g".into(), "/a/b.c:7".into()]));
        assert_eq!(
            ed(EditorKind::Custom, "", r#""/Apps/My Ed/ed" --line {line} {file}"#).command("/a/b c.c", 3),
            ("/Apps/My Ed/ed".into(), vec!["--line".into(), "3".into(), "/a/b c.c".into()])
        );
        // old setting: just the program
        assert_eq!(ed(EditorKind::Custom, "", "cursor").command("/x.c", 1), ("cursor".into(), vec!["-g".into(), "/x.c:1".into()]));
    }

    #[test]
    fn old_editor_cmd_is_kept() {
        let e = resolve(EditorKind::Auto, "code").unwrap();
        assert_eq!(e.kind, EditorKind::Custom);
        assert!(resolve(EditorKind::Custom, "  ").is_none());
    }

    #[test]
    fn line_jump_flag() {
        assert!(!ed(EditorKind::System, "notepad.exe", "").jumps_to_line());
        assert!(ed(EditorKind::Zed, "zed", "").jumps_to_line());
        assert!(!ed(EditorKind::Custom, "", "nano {file}").jumps_to_line());
    }
}
