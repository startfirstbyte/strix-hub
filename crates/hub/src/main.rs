//! Lệnh `strix`: chạy Hub và điều khiển phòng từ terminal khi chưa có giao diện.

use std::{thread, time::Duration};

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};
use strix::{auth, data_dir, port};
use tokio_util::sync::CancellationToken;

const HELP: &str = "strix: phòng họp cho các agent, chạy trên máy bạn

  strix serve                       chạy Hub (mặc định khi không có lệnh)
  strix setup                       in cách nối Claude Code và Antigravity với Hub
  strix room new <việc cần làm> [--folder ...] [--name ...] [--auto]
  strix rooms                       danh sách phòng đang mở
  strix show <mã>                   thành viên và đề xuất giao việc
  strix log <mã> [--follow]         xem biên bản
  strix say <mã> <nội dung>         nhắn thư ký; có @vai thì nhắn thẳng vào phòng
  strix role <id thành viên> <vai>  gán vai; vai = quan-sat để chỉ quan sát
  strix ask <mã> <câu hỏi>          hỏi thư ký (chỉ bạn thấy câu trả lời)
  strix replace <id thành viên>     in lời mời thay phiên: phiên mới nhận vai, phiên cũ rời phòng
  strix remove <id thành viên>      cho thành viên rời phòng
  strix writer <mã> <id|none>       chọn người duy nhất được ghi file (none = ai cũng ghi)
  strix approve|decline <id>        duyệt đề xuất giao việc
  strix perms <mã>                  yêu cầu cấp quyền của agent đang chờ duyệt
  strix allow <id> [once|always|role] [--rule <quy tắc>]  cho phép (mặc định once; role = luôn, chỉ vai đó)
  strix deny <id> [lý do]           từ chối yêu cầu cấp quyền
  strix memory <id> accept|reject   duyệt đề xuất trí nhớ dự án
  strix digest <mã>                 xem bản tin và câu trả lời của thư ký
  strix env <mã> [--refresh]        thư mục, nhánh git, agent, PR của phòng
  strix pr <mã> <số hoặc link PR>   gắn một PR vào phòng
  strix secretary <mã> on|off       bật hoặc tắt thư ký của phòng
  strix files <mã>                  file agent đã gửi vào phòng
  strix canvas <mã>                 page và artboard trong .strix/canvas/

Biến môi trường: STRIX_HOME (thư mục dữ liệu), STRIX_PORT (mặc định 7777).";

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    match a.as_slice() {
        [] | ["serve"] => serve(),
        ["help" | "-h" | "--help"] => {
            println!("{HELP}");
            Ok(())
        }
        ["setup"] => setup(),
        ["room", "new", goal, rest @ ..] => {
            let name = flag(rest, "--name").unwrap_or_default();
            let folder = flag(rest, "--folder");
            let mode = if rest.contains(&"--auto") {
                "auto"
            } else {
                "review"
            };
            let r = call(
                "POST",
                "/rooms",
                Some(json!({"name": name, "goal": goal, "folder": folder, "mode": mode})),
            )?;
            println!(
                "Đã tạo phòng {} ({}).\n\nLời mời, dán vào mỗi phiên agent:\n{}",
                r["code"].as_str().unwrap_or("?"),
                r["name"].as_str().unwrap_or(""),
                r["invite_text"].as_str().unwrap_or("")
            );
            Ok(())
        }
        ["rooms"] => {
            for r in call("GET", "/rooms", None)?
                .as_array()
                .cloned()
                .unwrap_or_default()
            {
                println!(
                    "{}  {}  {}",
                    r["code"].as_str().unwrap_or(""),
                    r["name"].as_str().unwrap_or(""),
                    r["project"].as_str().unwrap_or("")
                );
            }
            Ok(())
        }
        ["show", code] => {
            let r = call("GET", &format!("/rooms/{code}"), None)?;
            println!(
                "{} ({})",
                r["room"]["name"].as_str().unwrap_or(""),
                r["room"]["mode"].as_str().unwrap_or("")
            );
            for m in r["members"].as_array().cloned().unwrap_or_default() {
                println!(
                    "  #{} {}  vai: {}  {}",
                    m["id"],
                    m["label"].as_str().unwrap_or(""),
                    m["role"].as_str().unwrap_or("chưa có"),
                    if m["asleep"] == true {
                        "đang ngủ (có thể đóng cửa sổ)"
                    } else {
                        status_vi(m["status"].as_str().unwrap_or(""))
                    }
                );
            }
            for h in r["handoffs"].as_array().cloned().unwrap_or_default() {
                if h["status"] == "proposed" {
                    println!(
                        "  Chờ duyệt #{}: {} giao cho {}: {}",
                        h["id"],
                        h["from"].as_str().unwrap_or("?"),
                        h["to_role"].as_str().unwrap_or(""),
                        h["brief"].as_str().unwrap_or("")
                    );
                }
            }
            Ok(())
        }
        ["log", code, rest @ ..] => log(code, rest.contains(&"--follow")),
        ["say", code, words @ ..] if !words.is_empty() => {
            let r = call(
                "POST",
                &format!("/rooms/{code}/messages"),
                Some(json!({"text": words.join(" ")})),
            )?;
            if r["to"] == "ask" {
                println!(
                    "đã nhắn thư ký (r{}). Xem trả lời: strix digest {code}",
                    r["id"]
                );
            } else {
                println!("đã gửi vào phòng #{}", r["id"]);
            }
            Ok(())
        }
        ["role", id, role] => {
            let role = if *role == "quan-sat" {
                Value::Null
            } else {
                json!(role)
            };
            call(
                "POST",
                &format!("/members/{id}/role"),
                Some(json!({"role": role})),
            )?;
            println!("ok");
            Ok(())
        }
        ["ask", code, words @ ..] if !words.is_empty() => {
            let r = call(
                "POST",
                &format!("/rooms/{code}/ask"),
                Some(json!({"text": words.join(" ")})),
            )?;
            println!(
                "đã hỏi thư ký (r{}). Xem trả lời: strix digest {code}",
                r["id"]
            );
            Ok(())
        }
        ["replace", id] => {
            let r = call("POST", &format!("/members/{id}/replace"), None)?;
            println!(
                "Dán lời mời này vào phiên mới:\n{}",
                r["invite_text"].as_str().unwrap_or("")
            );
            Ok(())
        }
        ["remove", id] => {
            call("POST", &format!("/members/{id}/remove"), None)?;
            println!("ok");
            Ok(())
        }
        ["writer", code, id] => {
            let member: Option<i64> = match *id {
                "none" => None,
                id => Some(id.parse()?),
            };
            call(
                "POST",
                &format!("/rooms/{code}/writer"),
                Some(json!({"member_id": member})),
            )?;
            println!("ok");
            Ok(())
        }
        [verb @ ("approve" | "decline"), id] => {
            call(
                "POST",
                &format!("/handoffs/{id}"),
                Some(json!({"approve": *verb == "approve"})),
            )?;
            println!("ok");
            Ok(())
        }
        ["perms", code] => {
            let list = call("GET", &format!("/rooms/{code}/permissions"), None)?;
            let mut n = 0;
            for p in list.as_array().into_iter().flatten() {
                if p["status"] != "pending" {
                    continue;
                }
                n += 1;
                println!(
                    "#{} {} ({}): {}{}\n    rule: {}",
                    p["id"],
                    p["from"].as_str().unwrap_or("?"),
                    p["role"].as_str().unwrap_or("chưa có vai"),
                    p["command"].as_str().unwrap_or(""),
                    if p["dangerous"] == true {
                        "  [NGUY HIỂM: chỉ cho phép một lần]"
                    } else {
                        ""
                    },
                    // Lệnh ghép đã tách: nhiều quy tắc, mỗi dòng một cái.
                    p["rule"].as_str().unwrap_or("").replace('\n', ", ")
                );
            }
            if n == 0 {
                println!("không có yêu cầu quyền nào đang chờ");
            }
            Ok(())
        }
        ["allow", id, rest @ ..] => {
            let scope = match rest.first().copied() {
                None => "once",
                Some(s @ ("once" | "always")) => s,
                Some("role") => "always_role",
                Some(s) if s.starts_with("--") => "once",
                Some(_) => bail!("cách dùng: strix allow <id> [once|always|role] [--rule <quy tắc>]"),
            };
            call(
                "POST",
                &format!("/permissions/{id}"),
                Some(json!({"decision": scope, "rule": flag(rest, "--rule")})),
            )?;
            println!("ok");
            Ok(())
        }
        ["deny", id, words @ ..] => {
            let note = words.join(" ");
            call(
                "POST",
                &format!("/permissions/{id}"),
                Some(json!({"decision": "deny", "note": (!note.is_empty()).then_some(note)})),
            )?;
            println!("ok");
            Ok(())
        }
        ["memory", id, verb @ ("accept" | "reject")] => {
            call(
                "POST",
                &format!("/memory/{id}"),
                Some(json!({"approve": *verb == "accept"})),
            )?;
            println!("ok");
            Ok(())
        }
        ["digest", code] => {
            for d in call("GET", &format!("/rooms/{code}/digests"), None)?
                .as_array()
                .cloned()
                .unwrap_or_default()
            {
                let body = d["body"].as_str().unwrap_or("");
                if d["kind"] == "answer" {
                    let q = d["question"].as_str().unwrap_or("");
                    let a = if body.is_empty() {
                        "(thư ký chưa trả lời)"
                    } else {
                        body
                    };
                    println!("--- bạn hỏi (r{}): {q}\n{a}\n", d["id"]);
                } else {
                    println!("--- bản tin {}\n{body}\n", d["id"]);
                }
            }
            Ok(())
        }
        ["env", code, rest @ ..] => {
            let e = if rest.contains(&"--refresh") {
                call("POST", &format!("/rooms/{code}/env/refresh"), None)?
            } else {
                call("GET", &format!("/rooms/{code}/env"), None)?
            };
            print_env(&e);
            Ok(())
        }
        ["pr", code, pr] => {
            let r = call(
                "POST",
                &format!("/rooms/{code}/prs"),
                Some(json!({"pr": pr})),
            )?;
            println!(
                "đã gắn {}; Hub sẽ đọc trạng thái ở vòng tới",
                r["linked"].as_str().unwrap_or("")
            );
            Ok(())
        }
        ["secretary", code, v @ ("on" | "off")] => {
            call(
                "POST",
                &format!("/rooms/{code}/secretary"),
                Some(json!({"on": *v == "on"})),
            )?;
            println!("ok");
            Ok(())
        }
        ["files", code] => {
            for f in call("GET", &format!("/rooms/{code}/files"), None)?
                .as_array()
                .cloned()
                .unwrap_or_default()
            {
                println!(
                    "#{}  {}  {} byte  {}",
                    f["id"],
                    f["path"].as_str().unwrap_or(""),
                    f["bytes"],
                    f["from"].as_str().unwrap_or("")
                );
            }
            Ok(())
        }
        ["canvas", code] => {
            let c = call("GET", &format!("/rooms/{code}/canvas"), None)?;
            for p in c["pages"].as_array().cloned().unwrap_or_default() {
                let boards: Vec<&str> = p["boards"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|b| b["file"].as_str())
                    .collect();
                println!(
                    "{}: {}",
                    p["name"].as_str().unwrap_or(""),
                    boards.join(", ")
                );
            }
            Ok(())
        }
        _ => {
            println!("{HELP}");
            bail!("không hiểu lệnh")
        }
    }
}

fn print_env(e: &Value) {
    if let Some(w) = e["warning"].as_str() {
        println!(
            "Cảnh báo: không đọc được PR ({})",
            w.lines().next().unwrap_or(w)
        );
    }
    println!("Thư mục: {}", e["folder"].as_str().unwrap_or("(chưa có)"));
    let g = &e["git"];
    if g.is_null() {
        println!("Git: chưa đọc được (không phải repo, hoặc chưa tới vòng kiểm tra)");
    } else {
        println!(
            "Nhánh: {}  ↑{} ↓{}  {} file đang sửa  {}",
            g["branch"].as_str().unwrap_or("(detached)"),
            g["ahead"],
            g["behind"],
            g["dirty"],
            g["repo"].as_str().unwrap_or("")
        );
    }
    println!(
        "Agent: {} kết nối / {}   Thư ký: {}   Bối cảnh: {} / {} token",
        e["agents_connected"],
        e["agents"],
        if e["secretary"] == true {
            "bật"
        } else {
            "tắt"
        },
        e["context"]["used"],
        e["context"]["budget"]
    );
    for m in e["members"].as_array().into_iter().flatten() {
        if let Some(b) = m["branch"].as_str() {
            println!("  {} làm trên nhánh {b}", m["label"].as_str().unwrap_or(""));
        }
    }
    for p in e["prs"].as_array().into_iter().flatten() {
        let checks = match p["checks"].as_str().unwrap_or("") {
            "fail" => format!("CI lỗi: {}", p["failing"].as_str().unwrap_or("")),
            "pass" => "CI qua".into(),
            "pending" => "CI đang chạy".into(),
            _ => "chưa có CI".into(),
        };
        println!(
            "PR #{} [{}] {}  +{} -{}  {}{}{}",
            p["number"],
            p["state"].as_str().unwrap_or(""),
            p["title"].as_str().unwrap_or(""),
            p["additions"],
            p["deletions"],
            checks,
            match p["review"].as_str().unwrap_or("") {
                "approved" => ", đã duyệt",
                "changes_requested" => ", yêu cầu sửa",
                _ => "",
            },
            if p["conflict"] == true {
                ", conflict"
            } else {
                ""
            }
        );
    }
}

fn flag(rest: &[&str], name: &str) -> Option<String> {
    rest.iter()
        .position(|x| *x == name)
        .and_then(|i| rest.get(i + 1))
        .map(|s| s.to_string())
}

fn serve() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(async {
        let ct = CancellationToken::new();
        let stop = ct.clone();
        tokio::spawn(async move {
            let _ = tokio::signal::ctrl_c().await;
            stop.cancel();
        });
        println!(
            "Strix: http://127.0.0.1:{}  (dữ liệu ở {})",
            port(),
            data_dir().display()
        );
        println!("Chạy `strix setup` trong cửa sổ khác để nối các app AI.");
        strix::serve(data_dir(), port(), ct).await
    })
}

fn setup() -> Result<()> {
    let dir = data_dir();
    std::fs::create_dir_all(&dir)?;
    let token = auth::load_or_create_token(&dir)?;
    let s = strix::connect_snippets(&token, port());
    println!("Claude Code, chạy một lần:\n  {}\n", s.claude_command);
    println!(
        "Antigravity CLI, chạy một lần:\n  {}\n",
        s.antigravity_command
    );
    println!(
        "Hoặc thêm vào %USERPROFILE%\\.gemini\\config\\mcp_config.json:\n{}\n",
        s.antigravity_json
    );
    println!(
        "Token nằm ở {}; đừng chia sẻ file này.",
        dir.join("token").display()
    );
    Ok(())
}

fn call(method: &str, path: &str, body: Option<Value>) -> Result<Value> {
    let token = auth::load_or_create_token(&data_dir())?;
    let url = format!("http://127.0.0.1:{}/api{path}", port());
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .into();
    let auth = format!("Bearer {token}");
    let mut resp = match (method, body) {
        ("GET", _) => agent.get(&url).header("Authorization", &auth).call(),
        (_, Some(b)) => agent.post(&url).header("Authorization", &auth).send_json(b),
        (_, None) => agent.post(&url).header("Authorization", &auth).send_empty(),
    }
    .map_err(|e| {
        anyhow!("không gọi được Hub ở {url} ({e}). Hub đã chạy chưa? Chạy `strix serve`.")
    })?;
    let status = resp.status();
    let v: Value = resp.body_mut().read_json().unwrap_or(Value::Null);
    if !status.is_success() {
        bail!("{}", v["error"].as_str().unwrap_or("lỗi không rõ"));
    }
    Ok(v)
}

fn log(code: &str, follow: bool) -> Result<()> {
    let mut after = 0i64;
    loop {
        for m in call(
            "GET",
            &format!("/rooms/{code}/messages?after={after}"),
            None,
        )?
        .as_array()
        .cloned()
        .unwrap_or_default()
        {
            after = m["id"].as_i64().unwrap_or(after);
            let who = match (m["role"].as_str(), m["kind"].as_str()) {
                (Some(r), _) => format!("{r} ({})", m["from"].as_str().unwrap_or("")),
                (None, Some("event")) => "Hub".into(),
                _ => m["from"].as_str().unwrap_or("").to_string(),
            };
            println!("#{} {who}: {}", m["id"], m["body"].as_str().unwrap_or(""));
        }
        if !follow {
            return Ok(());
        }
        thread::sleep(Duration::from_secs(2));
    }
}

fn status_vi(s: &str) -> &str {
    match s {
        "waiting_role" => "chờ chọn vai",
        "waiting" => "đang chờ",
        "working" => "đang làm",
        "offline" => "MẤT KẾT NỐI",
        other => other,
    }
}
