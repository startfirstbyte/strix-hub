//! Serve sandboxed Canvas artboards through the strixcanvas protocol.

use tauri::http::{Response, StatusCode};

use super::call_raw;

/// The script measures the size of the artboard content: after the upload is complete sends `{strixSize: {w, h}}` to the parent window (during 150 ms and 1.2 s to capture the late build content).
/// Canvas uses it to show enough design when the agent doesn't declare `strix:size`.
/// The script also moves the pinch/Ctrl+wheel and Ctrl+/-/0 in the iframe to the parent window for canvas zoom.
const SIZE_PROBE: &str = "<script id=\"strix-probe\">(function(){function live(){var s=document.scripts,i;for(i=0;i<s.length;i++){if(s[i].id!=='strix-probe')return true;}return !!document.querySelector('[onclick],[onchange],[oninput],[onsubmit],[onkeydown],[onpointerdown],[onmousedown]');}function send(){var d=document.documentElement,b=document.body;parent.postMessage({strixSize:{live:live(),w:Math.max(d.scrollWidth,b?b.scrollWidth:0),h:Math.max(d.scrollHeight,b?b.scrollHeight:0)}},'*');}addEventListener('load',function(){setTimeout(send,150);setTimeout(send,1200);});\naddEventListener('wheel',function(e){if(!(e.ctrlKey||e.metaKey))return;e.preventDefault();\nparent.postMessage({strixWheel:{dy:e.deltaY,x:e.clientX,y:e.clientY}},'*');},{passive:false});\naddEventListener('keydown',function(e){if(e.key==='Escape'){parent.postMessage({strixKey:'Escape'},'*');return;}if(!(e.ctrlKey||e.metaKey)||e.altKey)return;var k=e.key;\nif(k==='='||k==='+'||k==='-'||k==='_'||k==='0'){e.preventDefault();parent.postMessage({strixKey:k},'*');}});})();</script>";

/// Insert the measured script before the last `</body>` (not connected to the end of the file).
fn with_size_probe(mut html: Vec<u8>) -> Vec<u8> {
    let at = html
        .windows(7)
        .rposition(|w| w.eq_ignore_ascii_case(b"</body>"))
        .unwrap_or(html.len());
    html.splice(at..at, SIZE_PROBE.bytes());
    html
}

/// Serve a canvas artboard at `strixcanvas://localhost/<room code>/<page>/<file>`.
pub(super) fn canvas_response(path: &str) -> Response<Vec<u8>> {
    let parts: Vec<&str> = path.trim_start_matches('/').splitn(3, '/').collect();
    let error = |code: StatusCode, msg: &str| {
        Response::builder()
            .status(code)
            .header("Content-Type", "text/plain; charset=utf-8")
            .body(msg.as_bytes().to_vec())
            .expect("response")
    };
    if parts.len() != 3 {
        return error(StatusCode::NOT_FOUND, "Artboard does not exist");
    }
    let api_path = format!("/rooms/{}/canvas/{}/{}", parts[0], parts[1], parts[2]);
    match call_raw("GET", &api_path, None) {
        Ok((200, ctype, bytes)) => {
            let bytes = if ctype.to_ascii_lowercase().starts_with("text/html") {
                with_size_probe(bytes)
            } else {
                bytes
            };
            Response::builder()
                .status(StatusCode::OK)
                .header("Content-Type", ctype)
                .header("Content-Security-Policy", strix::api::SANDBOX_CSP)
                .header("X-Content-Type-Options", "nosniff")
                .header("Cache-Control", "no-store")
                .body(bytes)
                .expect("response")
        }
        Ok((_, _, bytes)) => error(StatusCode::NOT_FOUND, &String::from_utf8_lossy(&bytes)),
        Err(e) => error(StatusCode::BAD_GATEWAY, &e),
    }
}

/// Decode `%xx` in the path (page or file name marked, letter marked).
pub(super) fn urlencoding_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Some(b) = std::str::from_utf8(&bytes[i + 1..i + 3])
                .ok()
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(b);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_percent_paths() {
        assert_eq!(
            urlencoding_decode("/k7q2/check%20out/M%C3%A0n.html"),
            "/k7q2/check out/Màn.html"
        );
        assert_eq!(urlencoding_decode("/a%2"), "/a%2");
    }

    #[test]
    fn probe_precedes_last_body_end_or_appends_to_fragments() {
        for (html, expected) in [
            (
                "</body>text</BODY>",
                format!("</body>text{SIZE_PROBE}</BODY>"),
            ),
            ("<main/>", format!("<main/>{SIZE_PROBE}")),
        ] {
            assert_eq!(
                with_size_probe(html.as_bytes().to_vec()),
                expected.as_bytes()
            );
        }
    }

    /// The CSP of the app must embed the artboard, otherwise the installation shows the blocked frame
    /// (`tauri dev` doesn't press this CSP so it doesn't reveal a fault).
    #[test]
    fn csp_allows_canvas_frames() {
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let csp = conf["app"]["security"]["csp"].as_str().unwrap();
        let frame_src = csp
            .split(';')
            .find_map(|d| d.trim().strip_prefix("frame-src "))
            .unwrap();
        let sources: Vec<&str> = frame_src.split_whitespace().collect();
        // Windows uses the http://<format>.localhost, macOS and Linux use the <format>:
        assert!(sources.contains(&"http://strixcanvas.localhost"));
        assert!(sources.contains(&"strixcanvas:"));
    }
}
