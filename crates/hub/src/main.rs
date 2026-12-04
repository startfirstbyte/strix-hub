//! Lệnh `agenthub`: chạy Hub và điều khiển phòng từ terminal khi chưa có giao diện.

use std::{thread, time::Duration};

use agenthub::{auth, data_dir, port};
use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

const HELP: &str = "agenthub: phòng họp cho các agent, chạy trên máy bạn

  agenthub serve                       chạy Hub (mặc định khi không có lệnh)
  agenthub setup                       in cách nối Claude Code và Antigravity với Hub
  agenthub room new <việc cần làm> [--folder ...] [--name ...] [--auto]
  agenthub rooms                       danh sách phòng đang mở
  agenthub show <mã>                   thành viên và đề xuất giao việc
  agenthub log <mã> [--follow]         xem biên bản
  agenthub say <mã> <nội dung>         nhắn thư ký; có @vai thì nhắn thẳng vào phòng
  agenthub role <id thành viên> <vai>  gán vai; vai = quan-sat để chỉ quan sát
  agenthub ask <mã> <câu hỏi>          hỏi thư ký (chỉ bạn thấy câu trả lời)
  agenthub replace <id thành viên>     in lời mời thay phiên: phiên mới nhận vai, phiên cũ rời phòng
  agenthub remove <id thành viên>      cho thành viên rời phòng
  agenthub writer <mã> <id thành viên> chọn người được ghi file
  agenthub approve|decline <id>        duyệt đề xuất giao việc
  agenthub memory <id> accept|reject   duyệt đề xuất trí nhớ dự án
  agenthub digest <mã>                 xem bản tin và câu trả lời của thư ký
  agenthub env <mã> [--refresh]        thư mục, nhánh git, agent, PR của phòng
  agenthub pr <mã> <số hoặc link PR>   gắn một PR vào phòng
  agenthub secretary <mã> on|off       bật hoặc tắt thư ký của phòng
  agenthub files <mã>                  file agent đã gửi vào phòng
  agenthub canvas <mã>                 page và artboard trong canvas/

Biến môi trường: AGENTHUB_HOME (thư mục dữ liệu), AGENTHUB_PORT (mặc định 7777).";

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
                    status_vi(m["status"].as_str().unwrap_or(""))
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
                    "đã nhắn thư ký (r{}). Xem trả lời: agenthub digest {code}",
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
                "đã hỏi thư ký (r{}). Xem trả lời: agenthub digest {code}",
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
            call(
                "POST",
                &format!("/rooms/{code}/writer"),
                Some(json!({"member_id": id.parse::<i64>()?})),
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
            "Agent Hub: http://127.0.0.1:{}  (dữ liệu ở {})",
            port(),
            data_dir().display()
        );
        println!("Chạy `agenthub setup` trong cửa sổ khác để nối các app AI.");
        agenthub::serve(data_dir(), port(), ct).await
    })
}

fn setup() -> Result<()> {
    let dir = data_dir();
    std::fs::create_dir_all(&dir)?;
    let token = auth::load_or_create_token(&dir)?;
    let url = format!("http://127.0.0.1:{}/mcp", port());
    println!(
        "Claude Code, chạy một lần:\n  claude mcp add --scope user --transport http agenthub {url} --header \"Authorization: Bearer {token}\"\n"
    );
    println!(
        "Antigravity, thêm vào %USERPROFILE%\\.gemini\\config\\mcp_config.json trong \"mcpServers\":\n{}\n",
        serde_json::to_string_pretty(
            &json!({"agenthub": {"serverUrl": url, "headers": {"Authorization": format!("Bearer {token}")}}})
        )?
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
        anyhow!("không gọi được Hub ở {url} ({e}). Hub đã chạy chưa? Chạy `agenthub serve`.")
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
