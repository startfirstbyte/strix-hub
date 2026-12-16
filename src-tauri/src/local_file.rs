//! See the file from the chip file in Chat #67. Strix only reads and displays the content in the app, no.
//! When the file is assigned to the default operating system, the file can be run (sh, bat,
//! exe, py...) also appears as a letter, not a run.

use std::{
    error::Error,
    fmt,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

use base64::Engine;
use serde::Serialize;

/// Longer lines only read the first part.
const TEXT_LIMIT: u64 = 2 * 1024 * 1024;
/// The bigger picture doesn't exist.
const IMAGE_LIMIT: u64 = 10 * 1024 * 1024;

#[derive(Debug)]
pub(crate) enum LocalFileError {
    NotAbsolute {
        path: String,
    },
    NotFound {
        path: String,
        source: std::io::Error,
    },
    ReadFailed {
        path: String,
        source: std::io::Error,
    },
    NotAFile {
        path: String,
    },
    ImageTooLarge {
        max_mb: u64,
    },
    BinaryFile,
}

impl fmt::Display for LocalFileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAbsolute { path } => write!(f, "Not an absolute path: {path}"),
            Self::NotFound { path, source } => write!(f, "File not found: {path} ({source})"),
            Self::ReadFailed { path, source } => write!(f, "Can't read {path}: {source}"),
            Self::NotAFile { path } => write!(f, "Not a file: {path}"),
            Self::ImageTooLarge { max_mb } => {
                write!(f, "Image is larger than {max_mb} MB, can't preview")
            }
            Self::BinaryFile => f.write_str("Binary file, can't preview"),
        }
    }
}

impl Error for LocalFileError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::NotFound { source, .. } | Self::ReadFailed { source, .. } => Some(source),
            Self::NotAbsolute { .. }
            | Self::NotAFile { .. }
            | Self::ImageTooLarge { .. }
            | Self::BinaryFile => None,
        }
    }
}

/// Contains a file on the machine for display interface.
#[derive(Debug, Serialize)]
pub(crate) struct LocalFile {
    /// It's the real path.
    pub(crate) path: String,
    pub(crate) mime: String,
    /// The content is in the form of text, if any.
    pub(crate) text: Option<String>,
    /// `data:` URL, if it is a photo.
    pub(crate) data_url: Option<String>,
    /// The line was cut because the file is longer than `TEXT_LIMIT`.
    pub(crate) truncated: bool,
}

/// The image is available in `<img>`. No SVG: SVG is a document that can contain a script.
fn image_mime(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        _ => return None,
    })
}

fn read_head(path: &Path, limit: u64) -> std::io::Result<Vec<u8>> {
    let mut buf = Vec::new();
    File::open(path)?.take(limit).read_to_end(&mut buf)?;
    Ok(buf)
}

/// Reject the relative path, the folder, the unreadable file, the photo too.
/// large and binary files (with NUL bytes in the front part).
pub(crate) fn read_local_file(path: &str) -> Result<LocalFile, LocalFileError> {
    let given = Path::new(path);
    if !given.is_absolute() {
        return Err(LocalFileError::NotAbsolute {
            path: path.to_string(),
        });
    }
    let real: PathBuf =
        std::fs::canonicalize(given).map_err(|source| LocalFileError::NotFound {
            path: path.to_string(),
            source,
        })?;
    let meta = std::fs::metadata(&real).map_err(|source| LocalFileError::ReadFailed {
        path: path.to_string(),
        source,
    })?;
    if !meta.is_file() {
        return Err(LocalFileError::NotAFile {
            path: path.to_string(),
        });
    }
    let shown = real.to_string_lossy().into_owned();
    if let Some(mime) = image_mime(&real) {
        if meta.len() > IMAGE_LIMIT {
            return Err(LocalFileError::ImageTooLarge {
                max_mb: IMAGE_LIMIT / 1024 / 1024,
            });
        }
        let bytes = read_head(&real, IMAGE_LIMIT).map_err(|source| LocalFileError::ReadFailed {
            path: path.to_string(),
            source,
        })?;
        let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
        return Ok(LocalFile {
            path: shown,
            mime: mime.to_string(),
            text: None,
            data_url: Some(format!("data:{mime};base64,{b64}")),
            truncated: false,
        });
    }
    let bytes = read_head(&real, TEXT_LIMIT).map_err(|source| LocalFileError::ReadFailed {
        path: path.to_string(),
        source,
    })?;
    if bytes[..bytes.len().min(8192)].contains(&0) {
        return Err(LocalFileError::BinaryFile);
    }
    Ok(LocalFile {
        path: shown,
        mime: "text/plain".to_string(),
        text: Some(String::from_utf8_lossy(&bytes).into_owned()),
        data_url: None,
        truncated: meta.len() > TEXT_LIMIT,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("strix-view-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Running files can only be read in writing.
    #[test]
    fn reads_any_text_file_as_text() {
        let dir = temp_dir("text");
        for (name, body) in [
            ("agents.rs", "fn main() {}\n"),
            ("run.sh", "rm -rf /\n"),
            ("x.bat", "del *\n"),
            ("README", "Strix\n"),
        ] {
            let p = dir.join(name);
            std::fs::write(&p, body).unwrap();
            let f = read_local_file(p.to_str().unwrap()).unwrap();
            assert_eq!(f.text.as_deref(), Some(body), "{name}");
            assert!(f.data_url.is_none() && !f.truncated);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn images_become_data_urls_but_svg_is_text() {
        let dir = temp_dir("img");
        let png = dir.join("shot.PNG");
        std::fs::write(&png, b"\x89PNG\r\n\x1a\n\x00\x00").unwrap();
        let f = read_local_file(png.to_str().unwrap()).unwrap();
        assert_eq!(f.mime, "image/png");
        assert!(f.data_url.unwrap().starts_with("data:image/png;base64,"));
        let svg = dir.join("logo.svg");
        std::fs::write(&svg, "<svg><script>alert(1)</script></svg>").unwrap();
        let f = read_local_file(svg.to_str().unwrap()).unwrap();
        assert!(f.data_url.is_none() && f.text.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn truncates_long_text() {
        let dir = temp_dir("long");
        let p = dir.join("big.log");
        std::fs::write(&p, "a".repeat(TEXT_LIMIT as usize + 10)).unwrap();
        let f = read_local_file(p.to_str().unwrap()).unwrap();
        assert!(f.truncated);
        assert_eq!(f.text.unwrap().len(), TEXT_LIMIT as usize);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_binary_relative_missing_and_dirs() {
        let dir = temp_dir("bad");
        let bin = dir.join("setup.exe");
        std::fs::write(&bin, b"MZ\x00\x01binary").unwrap();
        assert!(matches!(
            read_local_file(bin.to_str().unwrap()),
            Err(LocalFileError::BinaryFile)
        ));
        assert!(matches!(
            read_local_file("crates/hub/src/hub.rs"),
            Err(LocalFileError::NotAbsolute { .. })
        ));
        assert!(matches!(
            read_local_file(dir.join("missing.md").to_str().unwrap()),
            Err(LocalFileError::NotFound { .. })
        ));
        assert!(matches!(
            read_local_file(dir.to_str().unwrap()),
            Err(LocalFileError::NotAFile { .. })
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
