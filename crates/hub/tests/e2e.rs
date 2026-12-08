//! Chạy Hub thật trên một cổng tạm, nối hai agent qua MCP Streamable HTTP,
//! người dùng điều khiển qua API như lệnh `strix` sẽ làm.

use std::sync::Arc;

use rmcp::{
    ServiceExt,
    model::{CallToolRequestParams, ClientConfig},
    service::RunningService,
    transport::{
        StreamableHttpClientTransport, streamable_http_client::StreamableHttpClientTransportConfig,
    },
};
use serde_json::{Value, json};
use strix::{app, db, hub::Hub};
use tokio_util::sync::CancellationToken;

const TOKEN: &str = "ah_test_token";

async fn start() -> (String, CancellationToken) {
    let hub = Arc::new(Hub::new(
        db::open_in_memory().unwrap(),
        "http://127.0.0.1:7777",
    ));
    let ct = CancellationToken::new();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = app(hub, TOKEN, ct.clone());
    let stop = ct.clone();
    tokio::spawn(async move {
        axum::serve(listener, router)
            .with_graceful_shutdown(async move { stop.cancelled_owned().await })
            .await
            .unwrap();
    });
    (format!("http://{addr}"), ct)
}

async fn agent(base: &str) -> RunningService<rmcp::RoleClient, ClientConfig> {
    let t = StreamableHttpClientTransport::from_config(
        StreamableHttpClientTransportConfig::with_uri(format!("{base}/mcp")).auth_header(TOKEN),
    );
    ClientConfig::default().serve(t).await.expect("kết nối MCP")
}

async fn call(
    c: &RunningService<rmcp::RoleClient, ClientConfig>,
    tool: &'static str,
    args: Value,
) -> String {
    let args = args.as_object().unwrap().clone();
    let r = c
        .call_tool(CallToolRequestParams::new(tool).with_arguments(args))
        .await
        .expect("gọi công cụ");
    let text: String = r
        .content
        .iter()
        .filter_map(|c| c.as_text().map(|t| t.text.clone()))
        .collect();
    assert_ne!(r.is_error, Some(true), "{tool} lỗi: {text}");
    text
}

async fn api(base: &str, method: &str, path: &str, body: Value) -> Value {
    let url = format!("{base}/api{path}");
    let auth = format!("Bearer {TOKEN}");
    let is_get = method == "GET";
    let is_delete = method == "DELETE";
    tokio::task::spawn_blocking(move || {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .into();
        let mut resp = if is_get {
            agent
                .get(&url)
                .header("Authorization", &auth)
                .call()
                .unwrap()
        } else if is_delete {
            agent
                .delete(&url)
                .header("Authorization", &auth)
                .call()
                .unwrap()
        } else {
            agent
                .post(&url)
                .header("Authorization", &auth)
                .send_json(body)
                .unwrap()
        };
        assert!(resp.status().is_success(), "{url}: {}", resp.status());
        resp.body_mut().read_json::<Value>().unwrap()
    })
    .await
    .unwrap()
}

fn key_of(join_text: &str) -> String {
    join_text
        .split("member_key = ")
        .nth(1)
        .unwrap()
        .lines()
        .next()
        .unwrap()
        .trim()
        .to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn two_agents_meet_in_a_room() {
    let (base, ct) = start().await;
    let room = api(&base, "POST", "/rooms", json!({"name": "Thiết kế lại thanh toán", "goal": "Tách service", "folder": "/tmp/api-server"})).await;
    let link = room["invite_url"].as_str().unwrap().to_string();

    let a = agent(&base).await;
    let b = agent(&base).await;
    let tools = a.list_all_tools().await.unwrap();
    assert!(tools.iter().any(|t| t.name == "hub_wait"));

    let ka = key_of(
        &call(
            &a,
            "hub_join",
            json!({"room_url": link, "app": "claude_code"}),
        )
        .await,
    );
    let kb = key_of(
        &call(
            &b,
            "hub_join",
            json!({"room_url": link, "app": "antigravity"}),
        )
        .await,
    );

    let detail = api(
        &base,
        "GET",
        &format!("/rooms/{}", room["code"].as_str().unwrap()),
        json!(null),
    )
    .await;
    let ids: Vec<i64> = detail["members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_i64().unwrap())
        .collect();
    api(
        &base,
        "POST",
        &format!("/members/{}/role", ids[0]),
        json!({"role": "Architect"}),
    )
    .await;
    api(
        &base,
        "POST",
        &format!("/members/{}/role", ids[1]),
        json!({"role": "Coder"}),
    )
    .await;

    // Coder nhận vai qua hub_wait, kèm hướng dẫn vai
    let got = call(&b, "hub_wait", json!({"member_key": kb, "timeout_s": 5})).await;
    assert!(got.contains("Bạn là Coder"), "{got}");
    call(&a, "hub_read", json!({"member_key": ka})).await;

    // Coder nghe trong khi Architect gửi kế hoạch gọi tên Coder
    let listener = {
        let kb = kb.clone();
        tokio::spawn(async move {
            call(&b, "hub_wait", json!({"member_key": kb, "timeout_s": 10})).await
        })
    };
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let sent = call(
        &a,
        "hub_post",
        json!({"member_key": ka, "text": "PLAN 1 PaymentService @Coder"}),
    )
    .await;
    assert!(sent.contains("đánh thức 1"), "{sent}");
    let heard = listener.await.unwrap();
    assert!(
        heard.contains("#") && heard.contains("PLAN 1 PaymentService"),
        "{heard}"
    );

    let log = api(
        &base,
        "GET",
        &format!("/rooms/{}/messages", room["code"].as_str().unwrap()),
        json!(null),
    )
    .await;
    assert!(
        log.as_array()
            .unwrap()
            .iter()
            .any(|m| m["body"] == "PLAN 1 PaymentService @Coder")
    );
    ct.cancel();
}

#[tokio::test(flavor = "multi_thread")]
async fn permission_requests_flow_through_api() {
    let (base, ct) = start().await;
    let room = api(
        &base,
        "POST",
        "/rooms",
        json!({"name": "Cấp quyền", "goal": "Thử quyền", "folder": "/tmp/perm-proj"}),
    )
    .await;
    let code = room["code"].as_str().unwrap().to_string();
    let project_id = room["project_id"].as_i64().expect("phòng có project_id");

    let a = agent(&base).await;
    let tools = a.list_all_tools().await.unwrap();
    assert!(tools.iter().any(|t| t.name == "hub_permission_request"));
    let k = key_of(
        &call(
            &a,
            "hub_join",
            json!({"room_url": room["invite_url"], "app": "claude_code"}),
        )
        .await,
    );
    let detail = api(&base, "GET", &format!("/rooms/{code}"), json!(null)).await;
    let member_id = detail["members"][0]["id"].as_i64().unwrap();
    api(
        &base,
        "POST",
        &format!("/members/{member_id}/role"),
        json!({"role": "Coder"}),
    )
    .await;

    // Agent xin quyền, người dùng thấy yêu cầu đang chờ
    let said = call(
        &a,
        "hub_permission_request",
        json!({"member_key": k, "tool": "Bash", "command": "git commit -m xong", "reason": "lưu việc"}),
    )
    .await;
    assert!(said.contains("yêu cầu #"), "{said}");
    let list = api(
        &base,
        "GET",
        &format!("/rooms/{code}/permissions"),
        json!(null),
    )
    .await;
    let first = &list.as_array().unwrap()[0];
    assert_eq!(first["status"], "pending");
    assert_eq!(first["tool_name"], "Bash");
    assert_eq!(first["command"], "git commit -m xong");
    let id1 = first["id"].as_i64().unwrap();
    let env = api(&base, "GET", &format!("/rooms/{code}/env"), json!(null)).await;
    assert_eq!(env["pending_permissions"], 1);
    assert_eq!(env["project_id"].as_i64(), Some(project_id));

    // Allow once: đổi trạng thái, chưa có quy tắc "luôn"
    api(
        &base,
        "POST",
        &format!("/permissions/{id1}"),
        json!({"decision": "once"}),
    )
    .await;
    let list = api(
        &base,
        "GET",
        &format!("/rooms/{code}/permissions"),
        json!(null),
    )
    .await;
    assert_eq!(list[0]["status"], "approved_once");
    let rules = api(
        &base,
        "GET",
        &format!("/projects/{project_id}/permission-rules"),
        json!(null),
    )
    .await;
    assert!(rules.as_array().unwrap().is_empty(), "{rules}");

    // Yêu cầu thứ hai: Allow always rồi thu hồi
    call(
        &a,
        "hub_permission_request",
        json!({"member_key": k, "tool": "Bash", "command": "cargo test"}),
    )
    .await;
    let list = api(
        &base,
        "GET",
        &format!("/rooms/{code}/permissions"),
        json!(null),
    )
    .await;
    let id2 = list.as_array().unwrap().last().unwrap()["id"]
        .as_i64()
        .unwrap();
    assert_ne!(id1, id2);
    api(
        &base,
        "POST",
        &format!("/permissions/{id2}"),
        json!({"decision": "always"}),
    )
    .await;
    let rules = api(
        &base,
        "GET",
        &format!("/projects/{project_id}/permission-rules"),
        json!(null),
    )
    .await;
    let rules = rules.as_array().unwrap();
    assert_eq!(rules.len(), 1, "{rules:?}");
    assert_eq!(rules[0]["scope"], "always");
    let rule_id = rules[0]["id"].as_i64().unwrap();

    api(
        &base,
        "DELETE",
        &format!("/permission-rules/{rule_id}"),
        json!(null),
    )
    .await;
    let rules = api(
        &base,
        "GET",
        &format!("/projects/{project_id}/permission-rules"),
        json!(null),
    )
    .await;
    assert!(rules.as_array().unwrap().is_empty(), "{rules}");
    ct.cancel();
}

#[tokio::test(flavor = "multi_thread")]
async fn user_pins_a_room_through_the_api_only() {
    let (base, ct) = start().await;
    let old = api(&base, "POST", "/rooms", json!({"name": "cũ"})).await;
    api(&base, "POST", "/rooms", json!({"name": "mới"})).await;
    let code = old["code"].as_str().unwrap();
    assert_eq!(old["pinned"], false);

    api(&base, "POST", &format!("/rooms/{code}/pin"), json!({"pinned": true})).await;
    let rooms = api(&base, "GET", "/rooms", json!(null)).await;
    assert_eq!(rooms[0]["code"], code, "{rooms}");
    assert_eq!(rooms[0]["pinned"], true, "{rooms}");

    // Agent không có công cụ ghim.
    let a = agent(&base).await;
    let tools = a.list_all_tools().await.unwrap();
    assert!(tools.iter().all(|t| !t.name.contains("pin")), "{tools:?}");
    ct.cancel();
}

#[tokio::test(flavor = "multi_thread")]
async fn requests_without_token_or_from_browser_are_refused() {
    let (base, ct) = start().await;
    let url = format!("{base}/api/rooms");
    let codes = tokio::task::spawn_blocking(move || {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .into();
        let no_token = agent.get(&url).call().unwrap().status().as_u16();
        let browser = agent
            .get(&url)
            .header("Authorization", &format!("Bearer {TOKEN}"))
            .header("Origin", "https://evil.example")
            .call()
            .unwrap()
            .status()
            .as_u16();
        (no_token, browser)
    })
    .await
    .unwrap();
    assert_eq!(codes, (401, 403));
    ct.cancel();
}

/// Claude Code gọi `hub_permission` (`--permission-prompt-tool`) qua MCP với header
/// `x-strix-member` trong cấu hình riêng; người dùng duyệt qua API thì lần gọi trả `allow`.
#[tokio::test(flavor = "multi_thread")]
async fn permission_prompt_tool_reads_member_header_over_http() {
    let (base, ct) = start().await;
    let dir = tempfile::tempdir().unwrap();
    let room = api(&base, "POST", "/rooms", json!({"name": "Quyền", "folder": dir.path().to_str().unwrap()})).await;
    let code = room["code"].as_str().unwrap().to_string();
    let link = room["invite_url"].as_str().unwrap().to_string();
    let a = agent(&base).await;
    let key = key_of(&call(&a, "hub_join", json!({"room_url": link, "app": "claude_code"})).await);

    // Không có header: Hub không biết ai hỏi, từ chối ngay.
    let out = call(&a, "hub_permission", json!({"tool_name": "Bash", "input": {"command": "npx tsc"}})).await;
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["behavior"], "deny", "{out}");

    let mut headers = std::collections::HashMap::new();
    headers.insert(
        axum::http::HeaderName::from_static("x-strix-member"),
        axum::http::HeaderValue::from_str(&key).unwrap(),
    );
    let t = StreamableHttpClientTransport::from_config(
        StreamableHttpClientTransportConfig::with_uri(format!("{base}/mcp"))
            .auth_header(TOKEN)
            .custom_headers(headers),
    );
    let claude = ClientConfig::default().serve(t).await.expect("kết nối MCP");
    let asking = tokio::spawn(async move {
        call(&claude, "hub_permission", json!({"tool_name": "Bash", "input": {"command": "npx tsc --noEmit"}, "tool_use_id": "t1"})).await
    });
    let mut id = None;
    for _ in 0..100 {
        let list = api(&base, "GET", &format!("/rooms/{code}/permissions"), json!(null)).await;
        if let Some(r) = list.as_array().unwrap().iter().find(|r| r["status"] == "pending") {
            id = r["id"].as_i64();
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let id = id.expect("thẻ quyền");
    api(&base, "POST", &format!("/permissions/{id}"), json!({"decision": "once"})).await;
    let out = asking.await.unwrap();
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["behavior"], "allow", "{out}");
    assert_eq!(v["updatedInput"]["command"], "npx tsc --noEmit");
    ct.cancel();
}
