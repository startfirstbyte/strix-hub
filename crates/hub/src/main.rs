//! The `strix` CLI starts the Hub and manages rooms from the terminal.

#[path = "cli/args.rs"]
mod args;
#[path = "cli/responses.rs"]
mod responses;

use args::{Command, RoomNewArgs, Scope};
use responses::*;
use serde::de::DeserializeOwned;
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
    match args::parse(std::env::args().skip(1))? {
        Command::Serve => serve(),
        Command::Help => {
            println!("{HELP}");
            Ok(())
        }
        Command::Room(args::Room::New(args)) => room_new(args),
        Command::Rooms => {
            for r in call::<Vec<Room>>("GET", "/rooms", None)? {
                println!(
                    "{}  {}  {}",
                    r.code,
                    r.name,
                    r.project.as_deref().unwrap_or("")
                );
            }
            Ok(())
        }
        Command::Show { code } => {
            let r: Details = call("GET", &format!("/rooms/{code}"), None)?;
            let room = r.room.unwrap_or_default();
            let flow = room.flow.as_deref().unwrap_or("roles");
            if flow == "labels" {
                println!("{} ({}, {})", room.name, room.mode, flow);
            } else {
                println!("{} ({})", room.name, room.mode);
            }
            for m in r.members {
                let status = if m.asleep {
                    "sleeping (you can close the window)"
                } else {
                    status_vi(m.status.as_str())
                };
                let label_names: Vec<_> = m.labels.iter().map(|l| l.name.as_str()).collect();
                let master_tag = if m.master { " (Master)" } else { "" };
                if flow == "labels" || !label_names.is_empty() {
                    let labels_text = if label_names.is_empty() {
                        "none".to_string()
                    } else {
                        label_names.join(", ")
                    };
                    println!(
                        "  #{} {}{}  labels: {}  {}",
                        m.id, m.label, master_tag, labels_text, status
                    );
                } else {
                    println!(
                        "  #{} {}  vai: {}  {}",
                        m.id,
                        m.label,
                        m.role.as_deref().unwrap_or("none"),
                        status
                    );
                }
            }
            for h in r.handoffs {
                if h.status == "proposed" {
                    println!(
                        "  Pending approval #{}: {} assigned to {}: {}",
                        h.id,
                        h.from.as_deref().unwrap_or("?"),
                        h.to_role,
                        h.brief
                    );
                }
            }
            Ok(())
        }
        Command::Tasks { code } => {
            let plans: Vec<Plan> = call("GET", &format!("/rooms/{code}/tasks"), None)?;
            print!("{}", format_tasks(&plans));
            Ok(())
        }
        Command::Log { code, follow } => log(&code, follow),
        Command::Say { code, words } => {
            let r: Posted = call(
                "POST",
                &format!("/rooms/{code}/messages"),
                Some(json!({"text": words.join(" ")})),
            )?;
            println!("Posted to room #{}", r.id);
            Ok(())
        }
        Command::Labels => {
            for l in call::<Vec<Label>>("GET", "/labels", None)? {
                let code_tag = if l.writes_code { " [Code]" } else { "" };
                let custom_tag = if l.builtin == Some(false) {
                    " (custom)"
                } else {
                    ""
                };
                println!("#{} {}{}{}", l.id, l.name, code_tag, custom_tag);
            }
            Ok(())
        }
        Command::Label { id, labels } => {
            let member_id: i64 = id.parse()?;
            let raw = labels.join(" ");
            let parts = split_label_names(&raw);
            let mut label_ids = Vec::new();
            if !parts.is_empty() {
                let all_labels = call::<Vec<Label>>("GET", "/labels", None)?;
                for part in parts {
                    let lid = all_labels
                        .iter()
                        .find(|l| strix::text::same_name(part, &l.name))
                        .map(|l| l.id)
                        .ok_or_else(|| anyhow!("Label \"{part}\" does not exist"))?;
                    if !label_ids.contains(&lid) {
                        label_ids.push(lid);
                    }
                }
            }
            call::<serde::de::IgnoredAny>(
                "POST",
                &format!("/members/{member_id}/labels"),
                Some(json!({"label_ids": label_ids})),
            )?;
            println!("ok");
            Ok(())
        }
        Command::Master { code, id } => {
            let member_id: i64 = id.parse()?;
            call::<serde::de::IgnoredAny>(
                "POST",
                &format!("/rooms/{code}/master"),
                Some(json!({"member_id": member_id})),
            )?;
            println!("ok");
            Ok(())
        }
        Command::Role { id, role } => {
            let role = if role == "quan-sat" {
                Value::Null
            } else {
                json!(role)
            };
            call::<serde::de::IgnoredAny>(
                "POST",
                &format!("/members/{id}/role"),
                Some(json!({"role": role})),
            )?;
            println!("ok");
            Ok(())
        }
        Command::Remove { id } => {
            call::<serde::de::IgnoredAny>("POST", &format!("/members/{id}/remove"), None)?;
            println!("ok");
            Ok(())
        }
        Command::Writer { code, id } => {
            let member: Option<i64> = match id.as_str() {
                "none" => None,
                id => Some(id.parse()?),
            };
            call::<serde::de::IgnoredAny>(
                "POST",
                &format!("/rooms/{code}/writer"),
                Some(json!({"member_id": member})),
            )?;
            println!("ok");
            Ok(())
        }
        Command::Approve { id } => handoff(&id, true),
        Command::Decline { id } => handoff(&id, false),
        Command::Perms { code } => {
            let list: Vec<Permission> = call("GET", &format!("/rooms/{code}/permissions"), None)?;
            let mut n = 0;
            for p in list {
                if p.status != "pending" {
                    continue;
                }
                n += 1;
                println!(
                    "#{} {} ({}): {}{}\n    rule: {}",
                    p.id,
                    p.from.as_deref().unwrap_or("?"),
                    p.role.as_deref().unwrap_or("no role assigned"),
                    p.command,
                    if p.dangerous {
                        "  [UNSAFE: allow once only]"
                    } else {
                        ""
                    },
                    // The combined order is split: multiple rules, one line at a time.
                    p.rule.replace('\n', ", ")
                );
            }
            if n == 0 {
                println!("No pending permission requests");
            }
            Ok(())
        }
        Command::Allow { id, scope, rule } => {
            let scope = match scope {
                Scope::Once => "once",
                Scope::Always => "always",
                Scope::Role => "always_role",
            };
            call::<serde::de::IgnoredAny>(
                "POST",
                &format!("/permissions/{id}"),
                Some(json!({"decision": scope, "rule": rule})),
            )?;
            println!("ok");
            Ok(())
        }
        Command::Deny { id, words } => {
            let note = words.join(" ");
            call::<serde::de::IgnoredAny>(
                "POST",
                &format!("/permissions/{id}"),
                Some(json!({"decision": "deny", "note": (!note.is_empty()).then_some(note)})),
            )?;
            println!("ok");
            Ok(())
        }
        Command::Env { code, refresh } => {
            let e: Environment = if refresh {
                call("POST", &format!("/rooms/{code}/env/refresh"), None)?
            } else {
                call("GET", &format!("/rooms/{code}/env"), None)?
            };
            print_env(&e);
            Ok(())
        }
        Command::Pr { code, pr } => {
            let r: Linked = call(
                "POST",
                &format!("/rooms/{code}/prs"),
                Some(json!({"pr": pr})),
            )?;
            println!(
                "Tracking {}. The Hub will check its status on the next poll",
                r.linked
            );
            Ok(())
        }
        Command::Files { code } => {
            for f in call::<Vec<File>>("GET", &format!("/rooms/{code}/files"), None)? {
                println!(
                    "#{}  {}  {} byte  {}",
                    f.id,
                    f.path,
                    f.bytes,
                    f.from.as_deref().unwrap_or("")
                );
            }
            Ok(())
        }
        Command::Canvas { code } => {
            let c: Canvas = call("GET", &format!("/rooms/{code}/canvas"), None)?;
            for p in c.pages {
                let boards: Vec<_> = p.boards.iter().map(|b| b.file.as_str()).collect();
                println!("{}: {}", p.name, boards.join(", "));
            }
            Ok(())
        }
    }
}

fn handoff(id: &str, approve: bool) -> Result<()> {
    call::<serde::de::IgnoredAny>(
        "POST",
        &format!("/handoffs/{id}"),
        Some(json!({"approve":approve})),
    )?;
    println!("ok");
    Ok(())
}

fn print_env(e: &Environment) {
    if let Some(w) = e.warning.as_deref() {
        println!(
            "Warning: could not read the PR ({})",
            w.lines().next().unwrap_or(w)
        );
    }
    println!("Folder: {}", e.folder.as_deref().unwrap_or("(none)"));
    if let Some(g) = &e.git {
        println!(
            "Branch: {}  ↑{} ↓{}  {} changed files  {}",
            g.branch.as_deref().unwrap_or("(detached)"),
            g.ahead,
            g.behind,
            g.dirty,
            g.repo.as_deref().unwrap_or("")
        );
    } else {
        println!("Git status unavailable (not a repository or the first poll is pending)");
    }
    println!(
        "Agents: {} online / {}   Context: {} / {} tokens",
        e.agents_connected, e.agents, e.context.used, e.context.budget
    );
    for m in &e.members {
        if let Some(b) = m.branch.as_deref() {
            println!("  {} is working on branch {b}", m.label);
        }
    }
    for p in &e.prs {
        let checks = match p.checks.as_str() {
            "fail" => format!("CI failed: {}", p.failing),
            "pass" => "CI qua".into(),
            "pending" => "CI running".into(),
            _ => "No CI status".into(),
        };
        println!(
            "PR #{} [{}] {}  +{} -{}  {}{}{}",
            p.number,
            p.state,
            p.title,
            p.additions,
            p.deletions,
            checks,
            match p.review.as_str() {
                "approved" => ", approved",
                "changes_requested" => ", changes requested",
                _ => "",
            },
            if p.conflict { ", conflict" } else { "" }
        );
    }
}

fn serve() -> Result<()> {
    let data = data_dir();
    let _logging = strix::logging::init_logging(&data, "hub.log");
    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(async {
        let ct = CancellationToken::new();
        let stop = ct.clone();
        tokio::spawn(async move {
            // Stop the Hub if the signal handler fails, as when Ctrl-C arrives.
            let _ = tokio::signal::ctrl_c().await;
            stop.cancel();
        });
        strix::serve(data, port(), ct).await
    })
}

fn call<T: DeserializeOwned>(method: &str, path: &str, body: Option<Value>) -> Result<T> {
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
    if !status.is_success() {
        let failure = resp.body_mut().read_json::<Failure>().unwrap_or_default();
        bail!("{}", failure.error.as_deref().unwrap_or("Unknown error"));
    }
    Ok(resp.body_mut().read_json()?)
}

fn log(code: &str, follow: bool) -> Result<()> {
    let mut after = 0i64;
    loop {
        for m in call::<Vec<Message>>(
            "GET",
            &format!("/rooms/{code}/messages?after={after}"),
            None,
        )? {
            after = m.id;
            let who = match (m.role.as_deref(), m.kind.as_str()) {
                (Some(r), _) => format!("{r} ({})", m.from),
                (None, "event") => "Hub".into(),
                _ => m.from.to_string(),
            };
            println!("#{} {who}: {}", m.id, m.body);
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

fn room_new(args: RoomNewArgs) -> Result<()> {
    let goal = args.goal.join(" ");
    if args.team {
        let folder = match args.folder.flatten() {
            Some(f) => f,
            None => std::env::current_dir()
                .map_err(|e| anyhow!("Could not resolve the current directory: {e}"))?
                .to_string_lossy()
                .into_owned(),
        };
        let defaults: Defaults = call("GET", "/room-defaults", None)?;
        let providers: Vec<_> = defaults
            .providers
            .into_iter()
            .filter(|p| p.enabled)
            .collect();
        let mut r: Room = call(
            "POST",
            "/rooms",
            Some(json!({"folder": folder, "providers": providers})),
        )?;
        let goal = goal.trim();
        if !goal.is_empty() {
            let code = &r.code;
            call::<serde::de::IgnoredAny>(
                "POST",
                &format!("/rooms/{code}/messages"),
                Some(json!({"text": goal})),
            )?;
            let detail: Details = call("GET", &format!("/rooms/{code}"), None)?;
            if let Some(room) = detail.room {
                r = room;
            }
        }
        println!("Created room {} ({}).", r.code, r.name);
        return Ok(());
    }

    let mode = if args.auto { "auto" } else { "review" };
    let r: Room = call(
        "POST",
        "/rooms",
        Some(json!({
            "name": args.name.flatten().unwrap_or_default(),
            "goal": goal,
            "folder": args.folder.flatten(),
            "mode": mode,
        })),
    )?;
    println!("Created room {} ({}).", r.code, r.name);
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

fn format_tasks(plans: &[Plan]) -> String {
    if plans.is_empty() {
        return "No plans yet\n".to_string();
    }
    let mut out = String::new();
    for plan in plans {
        let pid = plan.id;
        out.push_str(&format!("Plan #{pid}\n"));
        for t in &plan.tasks {
            let tid = t.id;
            let state = &t.state;
            let provider = &t.provider;
            let label = &t.label;
            let title = &t.title;
            out.push_str(&format!("  #{tid} [{state}] {provider} · {label}: {title}"));
            if let Some(w) = t.waiting_for.as_deref().filter(|s| !s.is_empty()) {
                out.push_str(&format!("  (waiting for {w})"));
            }
            let secs = t.run_seconds;
            let tools = t.tool_count;
            if secs > 0 || tools > 0 {
                out.push_str(&format!("  ({secs}s, {tools} tool)"));
            }
            out.push('\n');
            if let Some(note) = t.note.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                out.push_str(&format!("    {note}\n"));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_room_new(rest: &[&str]) -> Result<RoomNewArgs> {
        let Command::Room(args::Room::New(args)) = args::parse(
            ["room", "new"]
                .into_iter()
                .chain(rest.iter().copied())
                .map(str::to_owned),
        )?
        else {
            panic!()
        };
        Ok(args)
    }
    #[test]
    fn parse_room_new_handles_team_and_roles_flags() {
        let a =
            parse_room_new(&["--team", "--folder", "/tmp/proj", "build", "a", "screen"]).unwrap();
        assert!(a.team);
        assert_eq!(a.folder.flatten().as_deref(), Some("/tmp/proj"));
        assert_eq!(a.goal.join(" "), "build a screen");

        let b = parse_room_new(&["build the API", "--name", "API", "--auto"]).unwrap();
        assert!(!b.team);
        assert!(b.auto);
        assert_eq!(b.name.flatten().as_deref(), Some("API"));
        assert_eq!(b.goal.join(" "), "build the API");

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
        let plans: Vec<Plan> = serde_json::from_value(json!(plans)).unwrap();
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
