//! Resolve npm and pnpm `.cmd` and `.bat` shims when launching a background CLI on Windows.
//!
//! Read the shim to find its target and launch it directly, bypassing `cmd.exe /c`.
//! Use `node.exe <entry.js>` for JavaScript targets and launch the packaged `.exe` directly
//! when the npm package ships a native binary, as recent `@anthropic-ai/claude-code` versions do.
//! Fall back to the original `path` if the shim is unreadable or
//! its format is unrecognized.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

#[cfg(windows)]
const MAX_SHIM_BYTES: u64 = 16 * 1024;

/// The real way to open a CLI: the program plus the arguments that are in front of the Strix arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Launch {
    pub(crate) program: PathBuf,
    pub(crate) prefix: Vec<OsString>,
}

impl Launch {
    fn passthrough(path: &Path) -> Self {
        Self {
            program: path.to_path_buf(),
            prefix: Vec::new(),
        }
    }
}

#[cfg(any(windows, test))]
#[derive(Debug, Clone, PartialEq, Eq)]
struct ShimTarget {
    entry: String,
    /// Shim mentions `node.exe` with the same folder (meaning only when `native` is `false`).
    node_local: bool,
    /// The file is `.exe`: running straight, not through `node`.
    native: bool,
}

/// Windows: if `path` is the shim `.cmd`/`.bat` of npm/pnpm then return
/// `node.exe <entry.js>` (or straight `.exe` destination file); not recognized remains `path`.
pub(crate) fn resolve(path: &Path) -> Launch {
    #[cfg(not(windows))]
    {
        Launch::passthrough(path)
    }
    #[cfg(windows)]
    {
        resolve_windows(path).unwrap_or_else(|| Launch::passthrough(path))
    }
}

#[cfg(windows)]
fn resolve_windows(path: &Path) -> Option<Launch> {
    let ext = path.extension()?.to_str()?;
    if !ext.eq_ignore_ascii_case("cmd") && !ext.eq_ignore_ascii_case("bat") {
        return None;
    }

    let text = read_shim_head(path)?;
    let Some(target) = parse_shim(&text) else {
        tracing::debug!(path = %path.display(), "Unrecognized shim format. Using the original command");
        return None;
    };

    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let entry = join_relative(dir, &target.entry);
    if !entry.is_file() {
        tracing::debug!(entry = %entry.display(), "Shim target does not exist. Using the original command");
        return None;
    }

    if target.native {
        return Some(Launch {
            program: entry,
            prefix: Vec::new(),
        });
    }

    let Some(node) = find_node(dir, target.node_local) else {
        tracing::debug!(path = %path.display(), "Could not find node.exe for the shim. Using the original command");
        return None;
    };

    Some(Launch {
        program: node,
        prefix: vec![entry.into_os_string()],
    })
}

#[cfg(windows)]
fn read_shim_head(path: &Path) -> Option<String> {
    use std::io::Read;
    let file = std::fs::File::open(path).ok()?;
    let mut buf = Vec::new();
    file.take(MAX_SHIM_BYTES).read_to_end(&mut buf).ok()?;
    String::from_utf8(buf).ok()
}

#[cfg(windows)]
fn join_relative(dir: &Path, rel: &str) -> PathBuf {
    let mut out = dir.to_path_buf();
    for part in rel.split(['\\', '/']) {
        if !part.is_empty() && part != "." {
            out.push(part);
        }
    }
    out
}

#[cfg(windows)]
fn find_node(dir: &Path, check_local_first: bool) -> Option<PathBuf> {
    if check_local_first {
        let local = dir.join("node.exe");
        if local.is_file() {
            return Some(local);
        }
    }
    let path_var = std::env::var_os("PATH")?;
    for p in std::env::split_paths(&path_var) {
        let candidate = p.join("node.exe");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Just read the shim content (no files or operating systems) to run the test on any background.
#[cfg(any(windows, test))]
fn parse_shim(text: &str) -> Option<ShimTarget> {
    let mut entry: Option<String> = None;
    for line in text.lines() {
        if let Some(rel) = extract_quoted_entry(line) {
            entry = Some(rel);
        }
    }
    let entry = entry?;
    let lower = text.to_ascii_lowercase();
    let node_local = lower.contains("node.exe");
    let native = entry.to_ascii_lowercase().ends_with(".exe");
    Some(ShimTarget {
        entry,
        node_local,
        native,
    })
}

#[cfg(any(windows, test))]
fn extract_quoted_entry(line: &str) -> Option<String> {
    let mut rest = line;
    while let Some(start) = rest.find('"') {
        let after_open = &rest[start + 1..];
        let Some(end) = after_open.find('"') else {
            break;
        };
        let quoted = &after_open[..end];
        if let Some(rel) = strip_dp0_prefix(quoted)
            && (has_js_ext(rel) || is_native_target(rel))
            && !rel.contains('%')
        {
            return Some(rel.to_string());
        }
        rest = &after_open[end + 1..];
    }
    None
}

#[cfg(any(windows, test))]
fn strip_dp0_prefix(s: &str) -> Option<&str> {
    for prefix in ["%dp0%\\", "%~dp0\\", "%dp0%/", "%~dp0/"] {
        if s.len() >= prefix.len() && s[..prefix.len()].eq_ignore_ascii_case(prefix) {
            return Some(&s[prefix.len()..]);
        }
    }
    None
}

/// File `.exe` The purpose of the native package. `node.exe` It's the runner that Shim himself refers to.
/// `node` next to shim), not the destination.
#[cfg(any(windows, test))]
fn is_native_target(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    let name = lower.rsplit(['\\', '/']).next().unwrap_or("");
    lower.ends_with(".exe") && name != "node.exe"
}

#[cfg(any(windows, test))]
fn has_js_ext(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    lower.ends_with(".js") || lower.ends_with(".mjs") || lower.ends_with(".cjs")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_npm_shim() {
        let shim = r#"@ECHO off
GOTO start
:find_dp0
SET dp0=%~dp0
EXIT /b
:start
SETLOCAL
CALL :find_dp0

IF EXIST "%dp0%\node.exe" (
  SET "_prog=%dp0%\node.exe"
) ELSE (
  SET "_prog=node"
  SET PATHEXT=%PATHEXT:;.JS;=;%
)

endLocal & goto #_undefined_# 2>NUL || title %COMSPEC% & "%_prog%"  "%dp0%\node_modules\@anthropic-ai\claude-code\cli.js" %*
"#;
        assert_eq!(
            parse_shim(shim),
            Some(ShimTarget {
                entry: r"node_modules\@anthropic-ai\claude-code\cli.js".into(),
                node_local: true,
                native: false,
            })
        );
    }

    #[test]
    fn parse_pnpm_shim() {
        let shim = r#"@SETLOCAL
@IF EXIST "%~dp0\node.exe" (
  "%~dp0\node.exe"  "%~dp0\..\@google\antigravity\bin\agy.mjs" %*
) ELSE (
  @SET PATHEXT=%PATHEXT:;.JS;=;%
  node  "%~dp0\..\@google\antigravity\bin\agy.mjs" %*
)
"#;
        assert_eq!(
            parse_shim(shim),
            Some(ShimTarget {
                entry: r"..\@google\antigravity\bin\agy.mjs".into(),
                node_local: true,
                native: false,
            })
        );
    }

    #[test]
    fn parse_native_exe_shim() {
        // The npm packet releases native binary: shim runs straight `.exe`, without `node`.
        let shim = r#"@ECHO off
GOTO start
:find_dp0
SET dp0=%~dp0
EXIT /b
:start
SETLOCAL
CALL :find_dp0
endLocal & goto #_undefined_# 2>NUL || title %COMSPEC% & "%dp0%\node_modules\@anthropic-ai\claude-code\bin\claude.exe"   %*
"#;
        assert_eq!(
            parse_shim(shim),
            Some(ShimTarget {
                entry: r"node_modules\@anthropic-ai\claude-code\bin\claude.exe".into(),
                node_local: false,
                native: true,
            })
        );
    }

    #[test]
    fn node_exe_is_not_the_target() {
        // `node.exe` is just a runner; not misidentified as a target.
        assert_eq!(
            parse_shim(r#"IF EXIST "%dp0%\node.exe" (SET "_prog=1")"#),
            None
        );
    }

    #[test]
    fn parse_unknown_and_broken_shims() {
        assert_eq!(parse_shim("@echo off\necho hello %*\n"), None);
        assert_eq!(parse_shim(""), None);
        assert_eq!(
            parse_shim(r#""%dp0%\bin\tool.dll" %*"#),
            None,
            "expected a non-JavaScript, non-executable target to be rejected"
        );
        assert_eq!(
            parse_shim(r#""%dp0%\%SUB%\cli.js" %*"#),
            None,
            "skip a target with unexpanded environment variables"
        );
    }

    #[cfg(windows)]
    #[test]
    fn resolve_falls_back_when_entry_missing() {
        let dir = tempfile::tempdir().unwrap();
        let shim = dir.path().join("claude.cmd");
        std::fs::write(
            &shim,
            r#"@ECHO off
"%dp0%\node.exe" "%dp0%\node_modules\missing\cli.js" %*
"#,
        )
        .unwrap();
        assert_eq!(resolve(&shim), Launch::passthrough(&shim));
    }

    #[cfg(windows)]
    #[test]
    fn resolve_runs_native_exe_directly() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("node_modules").join("demo").join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let exe = bin.join("demo.exe");
        std::fs::write(&exe, b"MZ").unwrap();
        let shim = dir.path().join("demo.cmd");
        std::fs::write(
            &shim,
            "@ECHO off\r\n\"%dp0%\\node_modules\\demo\\bin\\demo.exe\"   %*\r\n",
        )
        .unwrap();
        assert_eq!(
            resolve(&shim),
            Launch {
                program: exe,
                prefix: Vec::new(),
            }
        );
    }

    #[cfg(windows)]
    #[test]
    fn resolve_runs_node_directly_with_special_args() {
        let Some(node) = find_node(Path::new("."), false) else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let entry_dir = dir.path().join("node_modules").join("demo");
        std::fs::create_dir_all(&entry_dir).unwrap();
        let entry = entry_dir.join("echo.js");
        std::fs::write(
            &entry,
            "process.stdout.write(JSON.stringify(process.argv.slice(2)));",
        )
        .unwrap();
        let shim = dir.path().join("demo.cmd");
        std::fs::write(
            &shim,
            format!(
                "@ECHO off\r\n\"{}\" \"%dp0%\\node_modules\\demo\\echo.js\" %*\r\n",
                node.display()
            ),
        )
        .unwrap();

        let launch = resolve(&shim);
        assert_eq!(launch.program, node);
        assert_eq!(launch.prefix, vec![entry.into_os_string()]);

        let out = std::process::Command::new(&launch.program)
            .args(&launch.prefix)
            .args(["line1\nline2", "100%PATH%", r#"quote "here""#])
            .output()
            .unwrap();
        assert!(out.status.success());
        let got: Vec<String> = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(got, vec!["line1\nline2", "100%PATH%", r#"quote "here""#]);
    }
}
