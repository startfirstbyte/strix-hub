//! Chạy Hub thật trên một cổng tạm, nối hai agent qua MCP Streamable HTTP,
//! người dùng điều khiển qua API như lệnh `agenthub` sẽ làm.

use std::sync::Arc;

use agenthub::{app, db, hub::Hub};
use rmcp::{
    ServiceExt,
    model::{CallToolRequestParams, ClientConfig},
    service::RunningService,
    transport::{
        StreamableHttpClientTransport, streamable_http_client::StreamableHttpClientTransportConfig,
    },
};
use serde_json::{Value, json};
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
