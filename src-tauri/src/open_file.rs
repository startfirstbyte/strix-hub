//! Mở file từ file chip trong Chat (#67). Chỉ mở file chữ đọc được bằng chương trình mặc định;
//! file chạy được không bao giờ được mở. Kiểm tra ở đây chứ không chỉ ở giao diện, vì giao diện
//! hiện nội dung do agent viết. Danh sách đuôi giữ khớp với `src/lib/reply.ts`.

use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

/// Đuôi file chữ được mở thẳng. Không có đuôi mà trình mở mặc định sẽ chạy hoặc hiển thị như
/// trang web (js, py, sh, ps1, bat, php, html, svg...).
const TEXT_EXTENSIONS: &[&str] = &[
    "txt", "text", "md", "markdown", "mdx", "rst", "adoc", "org", "log", "csv", "tsv", "json",
    "jsonc", "json5", "jsonl", "ndjson", "yaml", "yml", "toml", "ini", "cfg", "conf", "properties",
    "env", "lock", "xml", "sql", "graphql", "gql", "proto", "rs", "ts", "tsx", "jsx", "mts", "cts",
    "go", "java", "kt", "kts", "swift", "c", "h", "cc", "cpp", "cxx", "hpp", "hh", "cs", "fs",
    "m", "mm", "scala", "dart", "lua", "r", "ex", "exs", "erl", "hs", "ml", "zig", "nim", "css",
    "scss", "sass", "less", "vue", "svelte", "astro", "gradle", "cmake", "dockerfile", "diff",
    "patch", "tex", "bib", "gitignore", "gitattributes", "editorconfig", "prisma", "tf", "hcl",
];

/// Tên file không đuôi vẫn là file chữ.
const TEXT_NAMES: &[&str] = &["makefile", "dockerfile", "license", "readme", "changelog", "notice"];

/// Số byte đầu đọc để nhận ra file nhị phân.
const SNIFF_BYTES: usize = 8192;

fn is_text_name(path: &Path) -> bool {
    match path.extension().and_then(|e| e.to_str()) {
        Some(ext) => TEXT_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()),
        None => path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| TEXT_NAMES.contains(&n.to_ascii_lowercase().as_str())),
    }
}

/// Kiểm tra `path` có được mở thẳng không; trả về đường dẫn thật (đã theo symlink) để mở.
/// Từ chối khi: không phải đường dẫn tuyệt đối, không phải file thường, đuôi (của file thật,
/// nên symlink `a.txt` trỏ tới `x.exe` vẫn bị chặn) không nằm trong danh sách chữ, hoặc nội
/// dung có byte NUL (file nhị phân đội tên).
pub fn text_file_to_open(path: &str) -> Result<PathBuf, String> {
    let given = Path::new(path);
    if !given.is_absolute() {
        return Err(format!("Đường dẫn không tuyệt đối: {path}"));
    }
    let real = std::fs::canonicalize(given).map_err(|e| format!("Không tìm thấy file {path}: {e}"))?;
    if !real.is_file() {
        return Err(format!("Không phải file: {path}"));
    }
    if !is_text_name(&real) {
        return Err(format!("Chỉ mở file chữ: {path}"));
    }
    let mut head = Vec::with_capacity(SNIFF_BYTES);
    File::open(&real)
        .and_then(|f| f.take(SNIFF_BYTES as u64).read_to_end(&mut head))
        .map_err(|e| format!("Không đọc được {path}: {e}"))?;
    if head.contains(&0) {
        return Err(format!("File nhị phân, không mở: {path}"));
    }
    Ok(real)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("strix-open-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn opens_text_files_only() {
        let dir = temp_dir("text");
        let ok = dir.join("agents.rs");
        std::fs::write(&ok, "fn main() {}\n").unwrap();
        let readme = dir.join("README");
        std::fs::write(&readme, "Strix\n").unwrap();
        assert!(text_file_to_open(ok.to_str().unwrap()).is_ok());
        assert!(text_file_to_open(readme.to_str().unwrap()).is_ok());

        for name in ["run.sh", "setup.exe", "tool.py", "app.js", "page.html", "x.bat", "noext"] {
            let p = dir.join(name);
            std::fs::write(&p, "echo hi\n").unwrap();
            assert!(text_file_to_open(p.to_str().unwrap()).is_err(), "{name}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_binary_relative_missing_and_dirs() {
        let dir = temp_dir("bin");
        let bin = dir.join("data.txt");
        std::fs::write(&bin, b"MZ\x00\x01binary").unwrap();
        assert!(text_file_to_open(bin.to_str().unwrap()).is_err());
        assert!(text_file_to_open("crates/hub/src/hub.rs").is_err());
        assert!(text_file_to_open(dir.join("missing.md").to_str().unwrap()).is_err());
        let sub = dir.join("folder.md");
        std::fs::create_dir_all(&sub).unwrap();
        assert!(text_file_to_open(sub.to_str().unwrap()).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn symlink_to_executable_is_rejected() {
        let dir = temp_dir("link");
        let target = dir.join("evil.sh");
        std::fs::write(&target, "rm -rf /\n").unwrap();
        let link = dir.join("notes.txt");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(text_file_to_open(link.to_str().unwrap()).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
