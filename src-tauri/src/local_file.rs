//! Xem file từ file chip trong Chat (#67). Strix chỉ đọc và hiển thị nội dung trong app, không
//! bao giờ giao file cho chương trình mặc định của hệ điều hành, nên file chạy được (sh, bat,
//! exe, py...) cũng chỉ hiện thành chữ chứ không chạy.

use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

use base64::Engine;
use serde::Serialize;

/// Chữ dài hơn thì chỉ đọc phần đầu.
const TEXT_LIMIT: u64 = 2 * 1024 * 1024;
/// Ảnh lớn hơn thì không hiện.
const IMAGE_LIMIT: u64 = 10 * 1024 * 1024;

/// Nội dung một file trên máy để giao diện hiển thị.
#[derive(Debug, Serialize)]
pub struct LocalFile {
    /// Đường dẫn thật (đã theo symlink).
    pub path: String,
    pub mime: String,
    /// Nội dung dạng chữ, nếu là văn bản.
    pub text: Option<String>,
    /// `data:` URL, nếu là ảnh.
    pub data_url: Option<String>,
    /// Chữ bị cắt vì file dài hơn `TEXT_LIMIT`.
    pub truncated: bool,
}

/// Ảnh hiện được bằng `<img>`. Không có SVG: SVG là tài liệu có thể chứa script.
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

/// Đọc file để hiển thị. Từ chối đường dẫn tương đối, thư mục, file không đọc được, ảnh quá
/// lớn và file nhị phân (có byte NUL trong phần đầu).
pub fn read_local_file(path: &str) -> Result<LocalFile, String> {
    let given = Path::new(path);
    if !given.is_absolute() {
        return Err(format!("Not an absolute path: {path}"));
    }
    let real: PathBuf = std::fs::canonicalize(given).map_err(|e| format!("File not found: {path} ({e})"))?;
    let meta = std::fs::metadata(&real).map_err(|e| format!("Can't read {path}: {e}"))?;
    if !meta.is_file() {
        return Err(format!("Not a file: {path}"));
    }
    let shown = real.to_string_lossy().into_owned();
    if let Some(mime) = image_mime(&real) {
        if meta.len() > IMAGE_LIMIT {
            return Err(format!("Image is larger than {} MB, can't preview", IMAGE_LIMIT / 1024 / 1024));
        }
        let bytes = read_head(&real, IMAGE_LIMIT).map_err(|e| format!("Can't read {path}: {e}"))?;
        let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
        return Ok(LocalFile {
            path: shown,
            mime: mime.to_string(),
            text: None,
            data_url: Some(format!("data:{mime};base64,{b64}")),
            truncated: false,
        });
    }
    let bytes = read_head(&real, TEXT_LIMIT).map_err(|e| format!("Can't read {path}: {e}"))?;
    if bytes[..bytes.len().min(8192)].contains(&0) {
        return Err("Binary file, can't preview".to_string());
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

    /// File chạy được cũng chỉ được đọc thành chữ.
    #[test]
    fn reads_any_text_file_as_text() {
        let dir = temp_dir("text");
        for (name, body) in [("agents.rs", "fn main() {}\n"), ("run.sh", "rm -rf /\n"), ("x.bat", "del *\n"), ("README", "Strix\n")] {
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
        assert!(read_local_file(bin.to_str().unwrap()).is_err());
        assert!(read_local_file("crates/hub/src/hub.rs").is_err());
        assert!(read_local_file(dir.join("missing.md").to_str().unwrap()).is_err());
        assert!(read_local_file(dir.to_str().unwrap()).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
