//! The `strix` CLI starts the Hub and manages rooms from the terminal.

use std::{thread, time::Duration};

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};
use strix::{auth, data_dir, port};
use tokio_util::sync::CancellationToken;

const HELP: &str = "strix: a local meeting room for agents

  strix serve                       Run the Hub (default)
  strix room new [<goal>] [--team] [--folder ...] [--name ...] [--auto]
  strix rooms                       List open rooms
  strix show <code>                   Show members, labels or roles, and handoff proposals
  strix tasks <code>                  Show plans and tasks in a label-based room
  strix log <code> [--follow]         Read the room transcript
  strix say <code> <message>         Post to the room. Mention @role to wake only that role
  strix labels                      List available labels
  strix label <member ID> <labels>  Assign comma-separated labels or none
  strix master <code> <member ID>   Select the Master in a label-based room
  strix role <member-id> <role>      Assign a role. Use quan-sat for observer mode
  strix remove <member ID>      Remove a member
  strix writer <code> <id|none>       Choose the designated writer (none allows everyone to write)
  strix approve|decline <id>        Decide a handoff proposal
  strix perms <code>                  List pending agent permission requests
  strix allow <id> [once|always|role] [--rule <rule>]  Allow once by default. Use role to grant persistent access for that role
  strix deny <id> [reason]           Deny a permission request
  strix env <code> [--refresh]        Show the room folder, Git branch, agents, and PRs
  strix pr <code> <PR number or URL>   Track a PR in the room
  strix files <code>                  List files shared in the room
  strix canvas <code>                 List pages and artboards in .strix/canvas/

Environment: STRIX_HOME (data directory), STRIX_PORT (default 7777), STRIX_ISOLATED (skip shared Antigravity config).";

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    match a.as_slice() {
        [] | ["serve"] => serve(),
        ["help" | "-h" | "--help"] => {
            println!("{HELP}");
            Ok(())
        }
        ["room", "new", rest @ ..] if !rest.is_empty() => room_new(rest),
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
            let flow = r["room"]["flow"].as_str().unwrap_or("roles");
            if flow == "labels" {
                println!(
                    "{} ({}, {})",
                    r["room"]["name"].as_str().unwrap_or(""),
                    r["room"]["mode"].as_str().unwrap_or(""),
                    flow
                );
            } else {
                println!(
                    "{} ({})",
                    r["room"]["name"].as_str().unwrap_or(""),
                    r["room"]["mode"].as_str().unwrap_or("")
                );
            }
            for m in r["members"].as_array().cloned().unwrap_or_default() {
                let status = if m["asleep"] == true {
                    "sleeping (you can close the window)"
                } else {
                    status_vi(m["status"].as_str().unwrap_or(""))
                };
                let label_names: Vec<&str> = m["labels"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|l| l["name"].as_str())
                    .collect();
                let master_tag = if m["master"] == true { " (Master)" } else { "" };
                if flow == "labels" || !label_names.is_empty() {
                    let labels_text = if label_names.is_empty() {
                        "none".to_string()
                    } else {
                        label_names.join(", ")
                    };
                    println!(
                        "  #{} {}{}  labels: {}  {}",
                        m["id"],
                        m["label"].as_str().unwrap_or(""),
                        master_tag,
                        labels_text,
                        status
                    );
                } else {
                    println!(
                        "  #{} {}  vai: {}  {}",
                        m["id"],
                        m["label"].as_str().unwrap_or(""),
                        m["role"].as_str().unwrap_or("none"),
                        status
                    );
                }
            }
            for h in r["handoffs"].as_array().cloned().unwrap_or_default() {
                if h["status"] == "proposed" {
                    println!(
                        "  Pending approval #{}: {} assigned to {}: {}",
                        h["id"],
                        h["from"].as_str().unwrap_or("?"),
                        h["to_role"].as_str().unwrap_or(""),
                        h["brief"].as_str().unwrap_or("")
                    );
                }
            }
            Ok(())
        }
        ["tasks", code] => {
            let list = call("GET", &format!("/rooms/{code}/tasks"), None)?;
            let plans = list.as_array().map(Vec::as_slice).unwrap_or(&[]);
            print!("{}", format_tasks(plans));
            Ok(())
        }
        ["log", code, rest @ ..] => log(code, rest.contains(&"--follow")),
        ["say", code, words @ ..] if !words.is_empty() => {
            let r = call(
                "POST",
                &format!("/rooms/{code}/messages"),
                Some(json!({"text": words.join(" ")})),
            )?;
            println!("Posted to room #{}", r["id"]);
            Ok(())
        }
        ["labels"] => {
            for l in call("GET", "/labels", None)?
                .as_array()
                .cloned()
                .unwrap_or_default()
            {
                let code_tag = if l["writes_code"] == true {
                    " [Code]"
                } else {
                    ""
                };
                let custom_tag = if l["builtin"] == false {
                    " (custom)"
                } else {
                    ""
                };
                println!(
                    "#{} {}{}{}",
                    l["id"],
                    l["name"].as_str().unwrap_or(""),
                    code_tag,
                    custom_tag
                );
            }
            Ok(())
        }
        ["label", id, labels @ ..] if !labels.is_empty() => {
            let member_id: i64 = id.parse()?;
            let raw = labels.join(" ");
            let parts = split_label_names(&raw);
            let mut label_ids = Vec::new();
            if !parts.is_empty() {
                let all_labels = call("GET", "/labels", None)?
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
                for part in parts {
                    let found = all_labels.iter().find(|l| {
                        l["name"]
                            .as_str()
                            .is_some_and(|n| strix::text::same_name(part, n))
                    });
                    let lid = found
                        .and_then(|l| l["id"].as_i64())
                        .ok_or_else(|| anyhow!("Label \"{part}\" does not exist"))?;
                    if !label_ids.contains(&lid) {
                        label_ids.push(lid);
                    }
                }
            }
            call(
                "POST",
                &format!("/members/{member_id}/labels"),
                Some(json!({"label_ids": label_ids})),
            )?;
            println!("ok");
            Ok(())
        }
        ["master", code, id] => {
            let member_id: i64 = id.parse()?;
            call(
                "POST",
                &format!("/rooms/{code}/master"),
                Some(json!({"member_id": member_id})),
            )?;
            println!("ok");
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
                    p["role"].as_str().unwrap_or("no role assigned"),
                    p["command"].as_str().unwrap_or(""),
                    if p["dangerous"] == true {
                        "  [UNSAFE: allow once only]"
                    } else {
                        ""
                    },
                    // The combined order is split: multiple rules, one line at a time.
                    p["rule"].as_str().unwrap_or("").replace('\n', ", ")
                );
            }
            if n == 0 {
                println!("No pending permission requests");
            }
            Ok(())
        }
        ["allow", id, rest @ ..] => {
            let scope = match rest.first().copied() {
                None => "once",
                Some(s @ ("once" | "always")) => s,
                Some("role") => "always_role",
                Some(s) if s.starts_with("--") => "once",
                Some(_) => bail!("Usage: strix allow <id> [once|always|role] [--rule <rule>]"),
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
                "Tracking {}. The Hub will check its status on the next poll",
                r["linked"].as_str().unwrap_or("")
            );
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
            bail!("Unknown command")
        }
    }
}

fn print_env(e: &Value) {
    if let Some(w) = e["warning"].as_str() {
        println!(
            "Warning: could not read the PR ({})",
            w.lines().next().unwrap_or(w)
        );
    }
    println!("Folder: {}", e["folder"].as_str().unwrap_or("(none)"));
    let g = &e["git"];
    if g.is_null() {
        println!("Git status unavailable (not a repository or the first poll is pending)");
    } else {
        println!(
            "Branch: {}  ↑{} ↓{}  {} changed files  {}",
            g["branch"].as_str().unwrap_or("(detached)"),
            g["ahead"],
            g["behind"],
            g["dirty"],
            g["repo"].as_str().unwrap_or("")
        );
    }
    println!(
        "Agents: {} online / {}   Context: {} / {} tokens",
        e["agents_connected"], e["agents"], e["context"]["used"], e["context"]["budget"]
    );
    for m in e["members"].as_array().into_iter().flatten() {
        if let Some(b) = m["branch"].as_str() {
            println!(
                "  {} is working on branch {b}",
                m["label"].as_str().unwrap_or("")
            );
        }
    }
    for p in e["prs"].as_array().into_iter().flatten() {
        let checks = match p["checks"].as_str().unwrap_or("") {
            "fail" => format!("CI failed: {}", p["failing"].as_str().unwrap_or("")),
            "pass" => "CI qua".into(),
            "pending" => "CI running".into(),
            _ => "No CI status".into(),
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
                "approved" => ", approved",
                "changes_requested" => ", changes requested",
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
            "Strix: http://127.0.0.1:{}  (data in {})",
            port(),
            data_dir().display()
        );
        strix::serve(data_dir(), port(), ct).await
    })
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
    .map_err(|e| anyhow!("Could not reach the Hub at {url} ({e}). Start it with `strix serve`."))?;
    let status = resp.status();
    let v: Value = resp.body_mut().read_json().unwrap_or(Value::Null);
    if !status.is_success() {
        bail!("{}", v["error"].as_str().unwrap_or("Unknown error"));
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
        "waiting_role" => "Waiting for a role",
        "waiting" => "Waiting",
        "working" => "Working",
        "offline" => "Disconnected",
        other => other,
    }
}

struct RoomNewArgs {
    team: bool,
    auto: bool,
    name: Option<String>,
    folder: Option<String>,
    goal: String,
}

fn parse_room_new(rest: &[&str]) -> Result<RoomNewArgs> {
    let mut team = false;
    let mut auto = false;
    let mut name = None;
    let mut folder = None;
    let mut words = Vec::new();
    let mut i = 0;
    while i < rest.len() {
        match rest[i] {
            "--team" => team = true,
            "--auto" => auto = true,
            "--name" => {
                let val = rest
                    .get(i + 1)
                    .ok_or_else(|| anyhow!("Missing value for --name"))?;
                name = Some((*val).to_string());
                i += 1;
            }
            "--folder" => {
                let val = rest
                    .get(i + 1)
                    .ok_or_else(|| anyhow!("Missing value for --folder"))?;
                folder = Some((*val).to_string());
                i += 1;
            }
            w => words.push(w),
        }
        i += 1;
    }
    Ok(RoomNewArgs {
        team,
        auto,
        name,
        folder,
        goal: words.join(" "),
    })
}

fn room_new(rest: &[&str]) -> Result<()> {
    let args = parse_room_new(rest)?;
    if args.team {
        let folder = match args.folder {
            Some(f) => f,
            None => std::env::current_dir()
                .map_err(|e| anyhow!("Could not resolve the current directory: {e}"))?
                .to_string_lossy()
                .into_owned(),
        };
        let defaults = call("GET", "/room-defaults", None)?;
        let providers: Vec<Value> = defaults["providers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|p| p["enabled"] == true)
            .cloned()
            .collect();
        let mut r = call(
            "POST",
            "/rooms",
            Some(json!({"folder": folder, "providers": providers})),
        )?;
        let goal = args.goal.trim();
        if !goal.is_empty() {
            let code = r["code"].as_str().unwrap_or("");
            call(
                "POST",
                &format!("/rooms/{code}/messages"),
                Some(json!({"text": goal})),
            )?;
            let detail = call("GET", &format!("/rooms/{code}"), None)?;
            if detail["room"].is_object() {
                r = detail["room"].clone();
            }
        }
        println!(
            "Created room {} ({}).",
            r["code"].as_str().unwrap_or("?"),
            r["name"].as_str().unwrap_or("")
        );
        return Ok(());
    }

    let mode = if args.auto { "auto" } else { "review" };
    let r = call(
        "POST",
        "/rooms",
        Some(json!({
            "name": args.name.unwrap_or_default(),
            "goal": args.goal,
            "folder": args.folder,
            "mode": mode,
        })),
    )?;
    println!(
        "Created room {} ({}).",
        r["code"].as_str().unwrap_or("?"),
        r["name"].as_str().unwrap_or("")
    );
    Ok(())
}

fn split_label_names(raw: &str) -> Vec<&str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
        return Vec::new();
    }
    trimmed
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect()
}

fn format_tasks(plans: &[Value]) -> String {
    if plans.is_empty() {
        return "No plans yet\n".to_string();
    }
    let mut out = String::new();
    for plan in plans {
        let pid = plan["id"].as_i64().unwrap_or(0);
        out.push_str(&format!("Plan #{pid}\n"));
        for t in plan["tasks"].as_array().into_iter().flatten() {
            let tid = t["id"].as_i64().unwrap_or(0);
            let state = t["state"].as_str().unwrap_or("");
            let provider = t["provider"].as_str().unwrap_or("");
            let label = t["label"].as_str().unwrap_or("");
            let title = t["title"].as_str().unwrap_or("");
            out.push_str(&format!("  #{tid} [{state}] {provider} · {label}: {title}"));
            if let Some(w) = t["waiting_for"].as_str().filter(|s| !s.is_empty()) {
                out.push_str(&format!("  (waiting for {w})"));
            }
            let secs = t["run_seconds"].as_i64().unwrap_or(0);
            let tools = t["tool_count"].as_i64().unwrap_or(0);
            if secs > 0 || tools > 0 {
                out.push_str(&format!("  ({secs}s, {tools} tool)"));
            }
            out.push('\n');
            if let Some(note) = t["note"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                out.push_str(&format!("    {note}\n"));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_room_new_handles_team_and_roles_flags() {
        let a =
            parse_room_new(&["--team", "--folder", "/tmp/proj", "build", "a", "screen"]).unwrap();
        assert!(a.team);
        assert_eq!(a.folder.as_deref(), Some("/tmp/proj"));
        assert_eq!(a.goal, "build a screen");

        let b = parse_room_new(&["build the API", "--name", "API", "--auto"]).unwrap();
        assert!(!b.team);
        assert!(b.auto);
        assert_eq!(b.name.as_deref(), Some("API"));
        assert_eq!(b.goal, "build the API");

        assert!(parse_room_new(&["--team", "--folder"]).is_err());
    }

    #[test]
    fn split_label_names_handles_empty_none_and_csv() {
        assert!(split_label_names("").is_empty());
        assert!(split_label_names("none").is_empty());
        assert!(split_label_names(" NONE ").is_empty());
        assert_eq!(
            split_label_names("Planning, Code review, "),
            vec!["Planning", "Code review"]
        );
    }

    #[test]
    fn format_tasks_renders_plans_and_optional_fields() {
        assert_eq!(format_tasks(&[]), "No plans yet\n");
        let plans = vec![json!({
            "id": 1,
            "tasks": [
                {
                    "id": 3,
                    "state": "done",
                    "provider": "Antigravity",
                    "label": "Design",
                    "title": "Design login",
                    "waiting_for": null,
                    "run_seconds": 12,
                    "tool_count": 4,
                    "note": "DONE ok"
                },
                {
                    "id": 4,
                    "state": "waiting_dep",
                    "provider": "Claude",
                    "label": "Code",
                    "title": "Code Login",
                    "waiting_for": "Design",
                    "run_seconds": 0,
                    "tool_count": 0,
                    "note": null
                }
            ]
        })];
        let rendered = format_tasks(&plans);
        assert!(rendered.contains("Plan #1\n"), "{rendered}");
        assert!(
            rendered.contains(
                "  #3 [done] Antigravity · Design: Design login  (12s, 4 tool)\n    DONE ok\n"
            ),
            "{rendered}"
        );
        assert!(
            rendered
                .contains("  #4 [waiting_dep] Claude · Code: Code Login  (waiting for Design)\n"),
            "{rendered}"
        );
        assert!(HELP.contains("tasks <code>"));
    }
}
