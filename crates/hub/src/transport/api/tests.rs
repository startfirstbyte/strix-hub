use std::sync::{Mutex, atomic::Ordering};

use axum::extract::{Path, State};
use base64::Engine;

use super::agents::ProviderRefresh;
use super::files::{UploadFile, content_disposition, upload_file};
use super::*;
use crate::agents::Provider;

#[tokio::test]
async fn upload_yields_while_waiting_for_the_files_lock() {
    let project = tempfile::tempdir().unwrap();
    let hub = Arc::new(Hub::new(crate::db::open_in_memory().unwrap()));
    let room = hub
        .create_room("", "upload", project.path().to_str(), "review")
        .unwrap();
    let (locked, ready) = tokio::sync::oneshot::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let owner = hub.clone();
    let holder = tokio::task::spawn_blocking(move || {
        let _guard = owner.files.lock().unwrap();
        locked.send(()).unwrap();
        // Bound the wait even if a regression blocks the single runtime thread.
        wait.recv_timeout(std::time::Duration::from_secs(5))
    });
    ready.await.unwrap();
    let upload = upload_file(
        State(hub),
        Path(room.code),
        Json(UploadFile {
            name: "test.txt".into(),
            mime: None,
            data_base64: "eA==".into(),
        }),
    );
    tokio::pin!(upload);
    tokio::select! {
        biased;
        _ = &mut upload => panic!("upload did not yield while the files lock was held"),
        _ = std::future::ready(()) => release.send(()).unwrap(),
    }
    holder.await.unwrap().unwrap();
    assert!(upload.await.is_ok());
}

#[tokio::test(flavor = "multi_thread")]
async fn project_routes_rename_and_delete() {
    let (proj, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let hub = Arc::new(Hub::new(crate::db::open_in_memory().unwrap()));
    let room = hub
        .create_room("", "projects", proj.path().to_str(), "review")
        .unwrap();
    let id = room.project_id.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(hub)).await.unwrap() });
    let moved_to = other.path().to_str().unwrap().to_string();
    let (renamed, deleted, missing) = tokio::task::spawn_blocking(move || {
        let renamed: serde_json::Value = ureq::post(&format!("http://{addr}/projects/{id}"))
            .send_json(json!({ "name": "Shop", "folder": moved_to }))
            .unwrap()
            .body_mut()
            .read_json()
            .unwrap();
        let deleted: serde_json::Value = ureq::delete(&format!("http://{addr}/projects/{id}"))
            .call()
            .unwrap()
            .body_mut()
            .read_json()
            .unwrap();
        let missing = ureq::delete(&format!("http://{addr}/projects/{id}")).call();
        (renamed, deleted, missing)
    })
    .await
    .unwrap();
    assert_eq!(renamed["name"], "Shop");
    assert_eq!(renamed["folder"], other.path().to_str().unwrap());
    assert_eq!(deleted, json!({ "deleted_rooms": 1 }));
    assert!(
        matches!(missing, Err(ureq::Error::StatusCode(404))),
        "{missing:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn skill_routes_save_archive_and_restore() {
    let hub = Arc::new(Hub::new(crate::db::open_in_memory().unwrap()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(hub)).await.unwrap() });
    tokio::task::spawn_blocking(move || {
        let base = format!("http://{addr}");
        let post = |path: &str, body: serde_json::Value| -> serde_json::Value {
            ureq::post(&format!("{base}{path}"))
                .send_json(body)
                .unwrap()
                .body_mut()
                .read_json()
                .unwrap()
        };
        let get = |path: &str| -> serde_json::Value {
            ureq::get(&format!("{base}{path}"))
                .call()
                .unwrap()
                .body_mut()
                .read_json()
                .unwrap()
        };

        let created = post(
            "/skills",
            json!({ "name": "Review", "description": "When reviewing.", "instructions": "Be strict." }),
        );
        assert_eq!(created["status"], "saved");
        assert_eq!(created["skill"]["description"], "When reviewing.");
        assert_eq!(created["skill"]["enabled"], false);
        let id = created["skill"]["id"].as_i64().unwrap();
        let rev1 = created["skill"]["revision_id"].as_i64().unwrap();
        assert_eq!(created["skill"]["revision"], 1);
        assert_eq!(created["skill"]["instructions"], "Be strict.");
        assert_eq!(get("/skills").as_array().unwrap().len(), 1);
        assert_eq!(get(&format!("/skills/{id}"))["name"], "Review");

        let edited = post(
            &format!("/skills/{id}"),
            json!({ "name": "Review PRs", "description": "When reviewing.", "instructions": "Be kind.", "base_revision_id": rev1 }),
        );
        assert_eq!(edited["status"], "saved");
        assert_eq!(edited["skill"]["revision"], 2);

        let stale = post(
            &format!("/skills/{id}"),
            json!({ "name": "Stale", "description": "x", "instructions": "Stale.", "base_revision_id": rev1 }),
        );
        assert_eq!(stale["status"], "conflict");
        assert_eq!(stale["skill"]["name"], "Review PRs");
        let rev2 = stale["skill"]["revision_id"].as_i64().unwrap();

        let invalid = post(
            &format!("/skills/{id}"),
            json!({ "name": " ", "description": "x", "instructions": "ok", "base_revision_id": rev2 }),
        );
        assert_eq!(
            invalid,
            json!({ "status": "invalid", "fields": { "name": "Enter a name" } })
        );

        let archived = post(&format!("/skills/{id}/archive"), json!({}));
        assert_eq!(archived["archived"], true);
        assert_eq!(get("/skills").as_array().unwrap().len(), 0);
        assert_eq!(get("/skills?archived=true").as_array().unwrap().len(), 1);
        let refused = ureq::post(&format!("{base}/skills/{id}"))
            .send_json(json!({ "name": "A", "description": "x", "instructions": "b", "base_revision_id": rev2 }));
        assert!(
            matches!(refused, Err(ureq::Error::StatusCode(400))),
            "{refused:?}"
        );

        let restored = post(&format!("/skills/{id}/restore"), json!({}));
        assert_eq!(restored["archived"], false);
        assert_eq!(restored["revision"], 2);
        assert_eq!(get("/skills").as_array().unwrap().len(), 1);

        let missing = ureq::get(&format!("{base}/skills/999999")).call();
        assert!(
            matches!(missing, Err(ureq::Error::StatusCode(404))),
            "{missing:?}"
        );
        let missing = ureq::post(&format!("{base}/skills/999999/archive")).send_json(json!({}));
        assert!(
            matches!(missing, Err(ureq::Error::StatusCode(404))),
            "{missing:?}"
        );
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn skill_enabled_route_turns_a_skill_on_and_off() {
    let hub = Arc::new(Hub::new(crate::db::open_in_memory().unwrap()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(hub)).await.unwrap() });
    tokio::task::spawn_blocking(move || {
        let base = format!("http://{addr}");
        let send = |path: &str, body: serde_json::Value| {
            ureq::post(&format!("{base}{path}")).send_json(body)
        };
        let post = |path: &str, body: serde_json::Value| -> serde_json::Value {
            send(path, body).unwrap().body_mut().read_json().unwrap()
        };
        let status = |result: Result<_, ureq::Error>| match result {
            Err(ureq::Error::StatusCode(code)) => code,
            other => panic!("expected an HTTP error status, got {other:?}"),
        };

        let created = post(
            "/skills",
            json!({ "name": "Review", "description": "When reviewing.", "instructions": "Be strict." }),
        );
        let id = created["skill"]["id"].as_i64().unwrap();
        let rev1 = created["skill"]["revision_id"].as_i64().unwrap();

        let on = post(&format!("/skills/{id}/enabled"), json!({ "enabled": true }));
        assert_eq!(on["id"], id);
        assert_eq!(on["enabled"], true);
        assert_eq!(on["description"], "When reviewing.");
        assert_eq!(on["revision_id"], rev1, "switching writes no revision");
        let off = post(&format!("/skills/{id}/enabled"), json!({ "enabled": false }));
        assert_eq!(off["enabled"], false);

        // A skill that is on cannot lose its description.
        post(&format!("/skills/{id}/enabled"), json!({ "enabled": true }));
        let blank = post(
            &format!("/skills/{id}"),
            json!({ "name": "Review", "description": " ", "instructions": "Be strict.", "base_revision_id": rev1 }),
        );
        assert_eq!(
            blank,
            json!({ "status": "invalid", "fields": { "description": "Describe when to use this skill, or turn it off first" } })
        );

        // 400 for a request the Hub refuses, 404 for an unknown skill.
        let empty = post(
            "/skills",
            json!({ "name": "Plain", "description": "", "instructions": "Text." }),
        );
        let empty_id = empty["skill"]["id"].as_i64().unwrap();
        assert_eq!(
            status(send(&format!("/skills/{empty_id}/enabled"), json!({ "enabled": true }))),
            400
        );
        post(&format!("/skills/{id}/archive"), json!({}));
        assert_eq!(
            status(send(&format!("/skills/{id}/enabled"), json!({ "enabled": false }))),
            400
        );
        assert_eq!(
            status(send("/skills/999999/enabled", json!({ "enabled": true }))),
            404
        );
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn upload_file_and_send_message_route_works() {
    let proj = tempfile::tempdir().unwrap();
    let hub = Arc::new(Hub::new(crate::db::open_in_memory().unwrap()));
    let room = hub
        .create_room("", "upload", Some(proj.path().to_str().unwrap()), "review")
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(hub)).await.unwrap() });
    let code = room.code.clone();
    let (uploaded, msgs): (serde_json::Value, serde_json::Value) =
        tokio::task::spawn_blocking(move || {
            // Greater than the default body limit of 2 MB of axum.
            let b64 = base64::engine::general_purpose::STANDARD.encode(vec![7u8; 3 * 1024 * 1024]);
            let up: serde_json::Value = ureq::post(&format!("http://{addr}/rooms/{code}/files"))
                .send_json(json!({ "name": "image", "mime": "image/png", "data_base64": b64 }))
                .unwrap()
                .body_mut()
                .read_json()
                .unwrap();
            let aid = up["id"].as_i64().unwrap();
            let _: serde_json::Value = ureq::post(&format!("http://{addr}/rooms/{code}/messages"))
                .send_json(json!({ "text": "See the attached image", "attachment_ids": [aid] }))
                .unwrap()
                .body_mut()
                .read_json()
                .unwrap();
            let ms: serde_json::Value =
                ureq::get(&format!("http://{addr}/rooms/{code}/messages?after=0"))
                    .call()
                    .unwrap()
                    .body_mut()
                    .read_json()
                    .unwrap();
            let spare: serde_json::Value = ureq::post(&format!("http://{addr}/rooms/{code}/files"))
                .send_json(json!({ "name": "bo.txt", "data_base64": "Ym8=" }))
                .unwrap()
                .body_mut()
                .read_json()
                .unwrap();
            ureq::delete(&format!("http://{addr}/rooms/{code}/files/{}", spare["id"]))
                .call()
                .unwrap();
            (up, ms)
        })
        .await
        .unwrap();
    assert_eq!(uploaded["name"], "image.png");
    let messages = msgs.as_array().unwrap();
    let message = messages.iter().find(|m| m["kind"] == "chat").unwrap();
    assert_eq!(message["body"], "See the attached image");
    assert_eq!(message["attachments"][0]["name"], "image.png");
    assert!(
        messages
            .iter()
            .any(|m| m["kind"] == "event" && m["reply_to"] == message["id"])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn file_content_serves_non_ascii_names() {
    let proj = tempfile::tempdir().unwrap();
    let hub = Arc::new(Hub::new(crate::db::open_in_memory().unwrap()));
    let room = hub
        .create_room(
            "",
            "Filenames",
            Some(proj.path().to_str().unwrap()),
            "review",
        )
        .unwrap();
    let files: Vec<(i64, String)> = ["Ảnh.png", "báo cáo.txt", "画像.png", "a\u{202f}b.png"]
        .iter()
        .map(|n| {
            let v = hub
                .upload_user_file(&room.code, n, None, b"noi dung")
                .unwrap();
            (v.id, v.name)
        })
        .collect();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(hub)).await.unwrap() });
    tokio::task::spawn_blocking(move || {
        for (id, name) in files {
            let mut r = ureq::get(&format!("http://{addr}/files/{id}"))
                .call()
                .unwrap_or_else(|e| panic!("{name}: {e}"));
            let disposition = r.headers()["content-disposition"]
                .to_str()
                .unwrap()
                .to_string();
            assert!(
                disposition.contains("filename*=UTF-8''"),
                "{name}: {disposition}"
            );
            assert_eq!(r.body_mut().read_to_vec().unwrap(), b"noi dung", "{name}");
        }
    })
    .await
    .unwrap();
    assert_eq!(
        content_disposition("báo \"cáo\".txt"),
        "inline; filename=\"b_o _c_o_.txt\"; filename*=UTF-8''b%C3%A1o%20%22c%C3%A1o%22.txt"
    );
}

fn make_cli_info(
    p: crate::agents::Provider,
    path: Option<&str>,
    version: Option<&str>,
    logged_in: Option<bool>,
    login_expires_at: Option<&str>,
) -> crate::agents::CliInfo {
    crate::agents::CliInfo {
        provider: p,
        path: path.map(String::from),
        version: version.map(String::from),
        models: crate::agents::default_models(p)
            .into_iter()
            .map(String::from)
            .collect(),
        logged_in,
        login_expires_at: login_expires_at.map(String::from),
        default_model: None,
        default_effort: None,
    }
}

#[tokio::test]
async fn caches_ready_provider_independently_from_not_found_provider() {
    use crate::agents::{CliProbe, Provider};
    use std::sync::atomic::AtomicUsize;

    let cache = ProviderCache::new();
    let claude_probes = Arc::new(AtomicUsize::new(0));
    let agy_probes = Arc::new(AtomicUsize::new(0));
    let ttl = std::time::Duration::from_secs(60);

    let run = |p: Provider, claude_n: &Arc<AtomicUsize>, agy_n: &Arc<AtomicUsize>| {
        let claude_n = Arc::clone(claude_n);
        let agy_n = Arc::clone(agy_n);
        cache.provider_info_with(
            p,
            ProviderRefresh::Cached,
            ttl,
            |prov| match prov {
                Provider::Claude => Some("/a/claude".into()),
                Provider::Antigravity | Provider::Codex => None,
            },
            move |prov, path| {
                let claude_n = Arc::clone(&claude_n);
                let agy_n = Arc::clone(&agy_n);
                async move {
                    match prov {
                        Provider::Claude => {
                            claude_n.fetch_add(1, Ordering::SeqCst);
                            CliProbe::Ready(make_cli_info(
                                prov,
                                path.as_deref(),
                                Some("1.0.0"),
                                Some(true),
                                None,
                            ))
                        }
                        Provider::Antigravity | Provider::Codex => {
                            agy_n.fetch_add(1, Ordering::SeqCst);
                            CliProbe::NotFound(make_cli_info(prov, None, None, None, None))
                        }
                    }
                }
            },
            |_| async {
                Some(crate::agents::AuthStatus {
                    logged_in: true,
                    expires_at: None,
                })
            },
        )
    };

    let c1 = run(Provider::Claude, &claude_probes, &agy_probes).await;
    let a1 = run(Provider::Antigravity, &claude_probes, &agy_probes).await;
    assert_eq!(c1.version.as_deref(), Some("1.0.0"));
    assert_eq!(a1.path, None);
    assert_eq!(claude_probes.load(Ordering::SeqCst), 1);
    assert_eq!(agy_probes.load(Ordering::SeqCst), 1);

    // Second call: Claude hit the cache, Antigravity uninstalled still scanning.
    let c2 = run(Provider::Claude, &claude_probes, &agy_probes).await;
    let a2 = run(Provider::Antigravity, &claude_probes, &agy_probes).await;
    assert_eq!(c2.version.as_deref(), Some("1.0.0"));
    assert_eq!(a2.path, None);
    assert_eq!(claude_probes.load(Ordering::SeqCst), 1);
    assert_eq!(agy_probes.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn does_not_cache_not_found_or_failed_probes() {
    use crate::agents::{CliProbe, Provider};
    use std::sync::atomic::AtomicUsize;

    let cache = ProviderCache::new();
    let probes = Arc::new(AtomicUsize::new(0));
    let ttl = std::time::Duration::from_secs(60);

    for attempt in 1..=3 {
        let probes_ref = Arc::clone(&probes);
        let info = cache
            .provider_info_with(
                Provider::Antigravity,
                ProviderRefresh::Cached,
                ttl,
                |_| Some("/bin/agy".into()),
                move |prov, path| {
                    let probes_ref = Arc::clone(&probes_ref);
                    async move {
                        let n = probes_ref.fetch_add(1, Ordering::SeqCst) + 1;
                        if n < 3 {
                            CliProbe::Failed(make_cli_info(prov, path.as_deref(), None, None, None))
                        } else {
                            CliProbe::Ready(make_cli_info(
                                prov,
                                path.as_deref(),
                                Some("2.0.0"),
                                None,
                                None,
                            ))
                        }
                    }
                },
                |_| async { None },
            )
            .await;
        if attempt < 3 {
            assert_eq!(info.version, None);
        } else {
            assert_eq!(info.version.as_deref(), Some("2.0.0"));
        }
        assert_eq!(probes.load(Ordering::SeqCst), attempt);
    }

    // Four times after Ready: hit the cache, no probe.
    let probes_ref = Arc::clone(&probes);
    let cached = cache
        .provider_info_with(
            Provider::Antigravity,
            ProviderRefresh::Cached,
            ttl,
            |_| Some("/bin/agy".into()),
            move |prov, path| {
                let probes_ref = Arc::clone(&probes_ref);
                async move {
                    probes_ref.fetch_add(1, Ordering::SeqCst);
                    CliProbe::Ready(make_cli_info(
                        prov,
                        path.as_deref(),
                        Some("9.9.9"),
                        None,
                        None,
                    ))
                }
            },
            |_| async { None },
        )
        .await;
    assert_eq!(cached.version.as_deref(), Some("2.0.0"));
    assert_eq!(probes.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn changing_cli_path_invalidates_previous_cache() {
    use crate::agents::{CliProbe, Provider};
    use std::sync::atomic::AtomicUsize;

    let cache = ProviderCache::new();
    let probes = Arc::new(AtomicUsize::new(0));
    let current_path = Arc::new(Mutex::new("/a/claude".to_string()));
    let ttl = std::time::Duration::from_secs(60);

    let call = |path_lock: &Arc<Mutex<String>>, probes: &Arc<AtomicUsize>| {
        let path_lock = Arc::clone(path_lock);
        let probes = Arc::clone(probes);
        cache.provider_info_with(
            Provider::Claude,
            ProviderRefresh::Cached,
            ttl,
            move |_| Some(path_lock.lock().unwrap().clone()),
            move |prov, path| {
                let probes = Arc::clone(&probes);
                async move {
                    probes.fetch_add(1, Ordering::SeqCst);
                    let ver = match path.as_deref() {
                        Some("/a/claude") => "1.0-a",
                        Some("/b/claude") => "2.0-b",
                        _ => "unknown",
                    };
                    CliProbe::Ready(make_cli_info(
                        prov,
                        path.as_deref(),
                        Some(ver),
                        Some(true),
                        None,
                    ))
                }
            },
            |_| async {
                Some(crate::agents::AuthStatus {
                    logged_in: true,
                    expires_at: None,
                })
            },
        )
    };

    let r1 = call(&current_path, &probes).await;
    assert_eq!(r1.path.as_deref(), Some("/a/claude"));
    assert_eq!(r1.version.as_deref(), Some("1.0-a"));
    assert_eq!(probes.load(Ordering::SeqCst), 1);

    // Switching to `/b/claude`: have to skip the old cache of `/a/claude`.
    *current_path.lock().unwrap() = "/b/claude".to_string();
    let r2 = call(&current_path, &probes).await;
    assert_eq!(r2.path.as_deref(), Some("/b/claude"));
    assert_eq!(r2.version.as_deref(), Some("2.0-b"));
    assert_eq!(probes.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn refresh_bypasses_cache_and_clears_stale_entry_on_failure() {
    use crate::agents::{CliProbe, Provider};
    use std::sync::atomic::AtomicUsize;

    let cache = ProviderCache::new();
    let probes = Arc::new(AtomicUsize::new(0));
    let ttl = std::time::Duration::from_secs(60);

    let fetch = |refresh: ProviderRefresh, fail: bool, probes: &Arc<AtomicUsize>| {
        let probes = Arc::clone(probes);
        cache.provider_info_with(
            Provider::Antigravity,
            refresh,
            ttl,
            |_| Some("/bin/agy".into()),
            move |prov, path| {
                let probes = Arc::clone(&probes);
                async move {
                    let n = probes.fetch_add(1, Ordering::SeqCst) + 1;
                    if fail {
                        CliProbe::Failed(make_cli_info(prov, path.as_deref(), None, None, None))
                    } else {
                        CliProbe::Ready(make_cli_info(
                            prov,
                            path.as_deref(),
                            Some(&format!("v{n}")),
                            None,
                            None,
                        ))
                    }
                }
            },
            |_| async { None },
        )
    };

    let first = fetch(ProviderRefresh::Cached, false, &probes).await;
    assert_eq!(first.version.as_deref(), Some("v1"));

    // `refresh=true` omits the cache and updates the new version.
    let refreshed = fetch(ProviderRefresh::Refresh, false, &probes).await;
    assert_eq!(refreshed.version.as_deref(), Some("v2"));
    assert_eq!(probes.load(Ordering::SeqCst), 2);

    // If `refresh=true` fails: do not return the old cache on the regular call later.
    let failed = fetch(ProviderRefresh::Refresh, true, &probes).await;
    assert_eq!(failed.version, None);
    assert_eq!(probes.load(Ordering::SeqCst), 3);

    let after_failure = fetch(ProviderRefresh::Cached, false, &probes).await;
    assert_eq!(after_failure.version.as_deref(), Some("v4"));
    assert_eq!(probes.load(Ordering::SeqCst), 4);
}

#[tokio::test]
async fn cache_hit_refreshes_claude_auth_only_for_claude() {
    use crate::agents::{AuthStatus, CliProbe, Provider};
    use std::sync::atomic::{AtomicBool, AtomicUsize};

    let cache = ProviderCache::new();
    let probes = Arc::new(AtomicUsize::new(0));
    let auth_calls = Arc::new(AtomicUsize::new(0));
    let logged_in_flag = Arc::new(AtomicBool::new(false));
    let ttl = std::time::Duration::from_secs(60);

    let run = |p: Provider| {
        let probes = Arc::clone(&probes);
        let auth_calls = Arc::clone(&auth_calls);
        let logged_in_flag = Arc::clone(&logged_in_flag);
        cache.provider_info_with(
            p,
            ProviderRefresh::Cached,
            ttl,
            |prov| match prov {
                Provider::Claude => Some("/bin/claude".into()),
                Provider::Antigravity | Provider::Codex => Some("/bin/agy".into()),
            },
            move |prov, path| {
                let probes = Arc::clone(&probes);
                async move {
                    probes.fetch_add(1, Ordering::SeqCst);
                    CliProbe::Ready(make_cli_info(
                        prov,
                        path.as_deref(),
                        Some("1.0.0"),
                        (prov == Provider::Claude).then_some(false),
                        None,
                    ))
                }
            },
            move |_| {
                let auth_calls = Arc::clone(&auth_calls);
                let logged_in_flag = Arc::clone(&logged_in_flag);
                async move {
                    auth_calls.fetch_add(1, Ordering::SeqCst);
                    let li = logged_in_flag.load(Ordering::SeqCst);
                    Some(AuthStatus {
                        logged_in: li,
                        expires_at: li.then(|| "2030-01-01T00:00:00Z".to_string()),
                    })
                }
            },
        )
    };

    // The first time: both miss cache.
    let c1 = run(Provider::Claude).await;
    let a1 = run(Provider::Antigravity).await;
    assert_eq!(c1.logged_in, Some(false));
    assert_eq!(a1.logged_in, None);
    assert_eq!(probes.load(Ordering::SeqCst), 2);
    assert_eq!(auth_calls.load(Ordering::SeqCst), 0);

    // The user is logged in; the next call hits cache: Claude asks again, Antigravity.
    logged_in_flag.store(true, Ordering::SeqCst);
    let c2 = run(Provider::Claude).await;
    let a2 = run(Provider::Antigravity).await;
    assert_eq!(c2.logged_in, Some(true));
    assert_eq!(c2.login_expires_at.as_deref(), Some("2030-01-01T00:00:00Z"));
    assert_eq!(a2.logged_in, None);
    assert_eq!(probes.load(Ordering::SeqCst), 2);
    assert_eq!(auth_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn deduplicates_concurrent_miss_and_concurrent_refresh_per_provider() {
    use crate::agents::{CliProbe, Provider};
    use std::sync::atomic::AtomicUsize;

    let cache = Arc::new(ProviderCache::new());
    let probes = Arc::new(AtomicUsize::new(0));
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let ttl = std::time::Duration::from_secs(60);

    let spawn_req = |refresh: ProviderRefresh| {
        let cache = Arc::clone(&cache);
        let probes = Arc::clone(&probes);
        let entered = Arc::clone(&entered);
        let release = Arc::clone(&release);
        tokio::spawn(async move {
            cache
                .provider_info_with(
                    Provider::Claude,
                    refresh,
                    ttl,
                    |_| Some("/bin/claude".into()),
                    move |prov, path| {
                        let probes = Arc::clone(&probes);
                        let entered = Arc::clone(&entered);
                        let release = Arc::clone(&release);
                        async move {
                            let n = probes.fetch_add(1, Ordering::SeqCst) + 1;
                            entered.notify_one();
                            release.notified().await;
                            CliProbe::Ready(make_cli_info(
                                prov,
                                path.as_deref(),
                                Some(&format!("v{n}")),
                                Some(true),
                                None,
                            ))
                        }
                    },
                    |_| async { None },
                )
                .await
        })
    };

    // Two requests simultaneously encounter the cache miss -> probe running correctly once.
    let h1 = spawn_req(ProviderRefresh::Cached);
    entered.notified().await;
    let h2 = spawn_req(ProviderRefresh::Cached);
    tokio::task::yield_now().await;
    assert_eq!(probes.load(Ordering::SeqCst), 1);
    release.notify_waiters();
    let (r1, r2) = tokio::join!(h1, h2);
    assert_eq!(r1.unwrap().version.as_deref(), Some("v1"));
    assert_eq!(r2.unwrap().version.as_deref(), Some("v1"));
    assert_eq!(probes.load(Ordering::SeqCst), 1);

    // Two requests simultaneously send `refresh=1` -> probe running correctly one more time.
    let h3 = spawn_req(ProviderRefresh::Refresh);
    entered.notified().await;
    let h4 = spawn_req(ProviderRefresh::Refresh);
    tokio::task::yield_now().await;
    assert_eq!(probes.load(Ordering::SeqCst), 2);
    release.notify_waiters();
    let (r3, r4) = tokio::join!(h3, h4);
    assert_eq!(r3.unwrap().version.as_deref(), Some("v2"));
    assert_eq!(r4.unwrap().version.as_deref(), Some("v2"));
    assert_eq!(probes.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn concurrent_supersede_requests_share_one_probe() {
    use crate::agents::{CliProbe, Provider};
    use std::sync::atomic::AtomicUsize;

    let cache = Arc::new(ProviderCache::new());
    let probes = Arc::new(AtomicUsize::new(0));
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let ttl = std::time::Duration::from_secs(60);

    let spawn_req = || {
        let cache = Arc::clone(&cache);
        let probes = Arc::clone(&probes);
        let entered = Arc::clone(&entered);
        let release = Arc::clone(&release);
        tokio::spawn(async move {
            cache
                .provider_info_with(
                    Provider::Antigravity,
                    ProviderRefresh::Supersede,
                    ttl,
                    |_| Some("/bin/agy".into()),
                    move |prov, path| {
                        let probes = Arc::clone(&probes);
                        let entered = Arc::clone(&entered);
                        let release = Arc::clone(&release);
                        async move {
                            let n = probes.fetch_add(1, Ordering::SeqCst) + 1;
                            entered.notify_one();
                            release.notified().await;
                            CliProbe::Ready(make_cli_info(
                                prov,
                                path.as_deref(),
                                Some(&format!("v{n}")),
                                Some(true),
                                None,
                            ))
                        }
                    },
                    |_| async { None },
                )
                .await
        })
    };

    let h1 = spawn_req();
    entered.notified().await;
    let h2 = spawn_req();
    tokio::task::yield_now().await;
    tokio::task::yield_now().await;
    assert_eq!(probes.load(Ordering::SeqCst), 1);
    release.notify_waiters();
    let (r1, r2) = tokio::join!(h1, h2);
    assert_eq!(r1.unwrap().version.as_deref(), Some("v1"));
    assert_eq!(r2.unwrap().version.as_deref(), Some("v1"));
    assert_eq!(probes.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn agy_probe_after_login_supersedes_in_flight_result() {
    use crate::agents::{CliProbe, Provider};
    use std::time::Duration;
    use tokio::sync::oneshot;

    let cache = Arc::new(ProviderCache::new());
    let ttl = Duration::from_secs(60);
    let find_path = |_| Some("/bin/agy".into());
    let (started, wait_for_start) = oneshot::channel();
    let (release, wait_for_release) = oneshot::channel();
    let old_cache = Arc::clone(&cache);
    let old = tokio::spawn(async move {
        let mut signals = Some((started, wait_for_release));
        old_cache
            .provider_info_with(
                Provider::Antigravity,
                ProviderRefresh::Refresh,
                ttl,
                find_path,
                |provider, path| {
                    let (started, wait_for_release) = signals.take().unwrap();
                    async move {
                        started.send(()).unwrap();
                        wait_for_release.await.unwrap();
                        CliProbe::Ready(make_cli_info(
                            provider,
                            path.as_deref(),
                            Some("1.0"),
                            Some(false),
                            None,
                        ))
                    }
                },
                |_| async { None },
            )
            .await
    });
    wait_for_start.await.unwrap();

    let fresh = tokio::time::timeout(
        Duration::from_secs(5),
        cache.provider_info_with(
            Provider::Antigravity,
            ProviderRefresh::Supersede,
            ttl,
            find_path,
            |provider, path| async move {
                CliProbe::Ready(make_cli_info(
                    provider,
                    path.as_deref(),
                    Some("1.0"),
                    Some(true),
                    None,
                ))
            },
            |_| async { None },
        ),
    )
    .await
    .expect("post-login request waited on the old probe");
    assert_eq!(fresh.logged_in, Some(true));

    release.send(()).unwrap();
    assert_eq!(old.await.unwrap().logged_in, Some(false));
    let cached = cache
        .provider_info_with(
            Provider::Antigravity,
            ProviderRefresh::Cached,
            ttl,
            find_path,
            |_, _| async { panic!("expected the post-login cache entry") },
            |_| async { None },
        )
        .await;
    assert_eq!(cached.logged_in, Some(true));
}

#[tokio::test]
async fn different_providers_probe_in_parallel_without_blocking_each_other() {
    use crate::agents::{CliProbe, Provider};

    let cache = Arc::new(ProviderCache::new());
    // Barrier(2): can only be crossed if Claude and Antigravity run simultaneously.
    let barrier = Arc::new(tokio::sync::Barrier::new(2));
    let ttl = std::time::Duration::from_secs(60);

    let run = |p: Provider| {
        let cache = Arc::clone(&cache);
        let barrier = Arc::clone(&barrier);
        async move {
            cache
                .provider_info_with(
                    p,
                    ProviderRefresh::Cached,
                    ttl,
                    |prov| match prov {
                        Provider::Claude => Some("/bin/claude".into()),
                        Provider::Antigravity | Provider::Codex => Some("/bin/agy".into()),
                    },
                    move |prov, path| {
                        let barrier = Arc::clone(&barrier);
                        async move {
                            barrier.wait().await;
                            CliProbe::Ready(make_cli_info(
                                prov,
                                path.as_deref(),
                                Some("ok"),
                                None,
                                None,
                            ))
                        }
                    },
                    |_| async { None },
                )
                .await
        }
    };

    let (c, a) = tokio::time::timeout(std::time::Duration::from_secs(2), async {
        tokio::join!(run(Provider::Claude), run(Provider::Antigravity))
    })
    .await
    .expect("Claude and Antigravity should be probed concurrently without blocking each other");
    assert_eq!(c.version.as_deref(), Some("ok"));
    assert_eq!(a.version.as_deref(), Some("ok"));
}

#[tokio::test]
async fn path_change_during_in_flight_does_not_return_stale_path_result() {
    use crate::agents::{CliProbe, Provider};

    let cache = Arc::new(ProviderCache::new());
    let entered_a = Arc::new(tokio::sync::Notify::new());
    let release_a = Arc::new(tokio::sync::Notify::new());
    let ttl = std::time::Duration::from_secs(60);

    let cache_a = Arc::clone(&cache);
    let entered_a_clone = Arc::clone(&entered_a);
    let release_a_clone = Arc::clone(&release_a);
    let req_a = tokio::spawn(async move {
        cache_a
            .provider_info_with(
                Provider::Claude,
                ProviderRefresh::Cached,
                ttl,
                |_| Some("/a/claude".into()),
                move |prov, path| {
                    let entered_a = Arc::clone(&entered_a_clone);
                    let release_a = Arc::clone(&release_a_clone);
                    async move {
                        entered_a.notify_one();
                        release_a.notified().await;
                        CliProbe::Ready(make_cli_info(
                            prov,
                            path.as_deref(),
                            Some("1.0-a"),
                            None,
                            None,
                        ))
                    }
                },
                |_| async { None },
            )
            .await
    });

    entered_a.notified().await;

    // While `/a/claude` is running, another request comes to `/b/claude`.
    let res_b = cache
        .provider_info_with(
            Provider::Claude,
            ProviderRefresh::Cached,
            ttl,
            |_| Some("/b/claude".into()),
            |prov, path| async move {
                CliProbe::Ready(make_cli_info(
                    prov,
                    path.as_deref(),
                    Some("2.0-b"),
                    None,
                    None,
                ))
            },
            |_| async { None },
        )
        .await;
    assert_eq!(res_b.path.as_deref(), Some("/b/claude"));
    assert_eq!(res_b.version.as_deref(), Some("2.0-b"));

    // Release of `/a/claude` completed late: no overwriting of `/b/claude`'s cache.
    release_a.notify_one();
    let res_a = req_a.await.unwrap();
    assert_eq!(res_a.path.as_deref(), Some("/a/claude"));
    assert_eq!(res_a.version.as_deref(), Some("1.0-a"));

    let res_b_cached = cache
        .provider_info_with(
            Provider::Claude,
            ProviderRefresh::Cached,
            ttl,
            |_| Some("/b/claude".into()),
            |_, _| async { panic!("/b/claude should not be probed again while it is cached") },
            |_| async { None },
        )
        .await;
    assert_eq!(res_b_cached.version.as_deref(), Some("2.0-b"));
}

#[tokio::test]
async fn cleans_in_flight_on_probe_panic_and_request_cancellation() {
    use crate::agents::{CliProbe, Provider};

    let cache = Arc::new(ProviderCache::new());
    let ttl = std::time::Duration::from_secs(60);

    // Task probe panicked -> `in_flight` must be cleared for next request.
    let cache_panic = Arc::clone(&cache);
    let panicked = tokio::spawn(async move {
        cache_panic
            .provider_info_with(
                Provider::Claude,
                ProviderRefresh::Cached,
                ttl,
                |_| Some("/bin/claude".into()),
                |_, _| async { panic!("unexpected probe failure") },
                |_| async { None },
            )
            .await
    })
    .await;
    assert!(panicked.is_err());

    let after_panic = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        cache.provider_info_with(
            Provider::Claude,
            ProviderRefresh::Cached,
            ttl,
            |_| Some("/bin/claude".into()),
            |prov, path| async move {
                CliProbe::Ready(make_cli_info(
                    prov,
                    path.as_deref(),
                    Some("recovered"),
                    None,
                    None,
                ))
            },
            |_| async { None },
        ),
    )
    .await
    .expect("request must complete after the earlier probe panics");
    assert_eq!(after_panic.version.as_deref(), Some("recovered"));

    // The single request was canceled in between -> task probe in `tokio::spawn` still completed and cleared `in_flight`.
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let cache_abort = Arc::clone(&cache);
    let entered_clone = Arc::clone(&entered);
    let release_clone = Arc::clone(&release);
    let aborted_handle = tokio::spawn(async move {
        cache_abort
            .provider_info_with(
                Provider::Antigravity,
                ProviderRefresh::Cached,
                ttl,
                |_| Some("/bin/agy".into()),
                move |prov, path| {
                    let entered = Arc::clone(&entered_clone);
                    let release = Arc::clone(&release_clone);
                    async move {
                        entered.notify_one();
                        release.notified().await;
                        CliProbe::Ready(make_cli_info(
                            prov,
                            path.as_deref(),
                            Some("1.5.0"),
                            None,
                            None,
                        ))
                    }
                },
                |_| async { None },
            )
            .await
    });
    entered.notified().await;
    aborted_handle.abort();
    let _ = aborted_handle.await;
    release.notify_one();

    let after_abort = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        cache.provider_info_with(
            Provider::Antigravity,
            ProviderRefresh::Cached,
            ttl,
            |_| Some("/bin/agy".into()),
            |prov, path| async move {
                CliProbe::Ready(make_cli_info(
                    prov,
                    path.as_deref(),
                    Some("fallback"),
                    None,
                    None,
                ))
            },
            |_| async { None },
        ),
    )
    .await
    .expect("request must complete after cancelling the previous caller");
    assert_eq!(after_abort.version.as_deref(), Some("1.5.0"));
}

#[tokio::test(flavor = "multi_thread")]
async fn providers_http_route_switches_cli_paths_and_supports_refresh() {
    let dir = tempfile::tempdir().unwrap();
    #[cfg(windows)]
    let (claude_a, claude_b, agy) = {
        let ca = dir.path().join("claude-a.cmd");
        std::fs::write(
            &ca,
            "@echo off\r\nif \"%1\"==\"--version\" (\r\n  echo 1.0.0-a\r\n  exit /b 0\r\n)\r\nif \"%1\"==\"auth\" (\r\n  echo {\"loggedIn\":true,\"loginExpiresAt\":\"2030-01-01T00:00:00Z\"}\r\n  exit /b 0\r\n)\r\nexit /b 1\r\n",
        )
        .unwrap();
        let cb = dir.path().join("claude-b.cmd");
        std::fs::write(
            &cb,
            "@echo off\r\nif \"%1\"==\"--version\" (\r\n  echo 2.0.0-b\r\n  exit /b 0\r\n)\r\nif \"%1\"==\"auth\" (\r\n  echo {\"loggedIn\":false}\r\n  exit /b 0\r\n)\r\nexit /b 1\r\n",
        )
        .unwrap();
        let ag = dir.path().join("agy.cmd");
        std::fs::write(
            &ag,
            "@echo off\r\nif \"%1\"==\"--version\" (\r\n  echo 0.9.0\r\n  exit /b 0\r\n)\r\nif \"%1\"==\"models\" (\r\n  echo gemini-2.5-pro\r\n  exit /b 0\r\n)\r\nexit /b 1\r\n",
        )
        .unwrap();
        (ca, cb, ag)
    };
    #[cfg(unix)]
    let (claude_a, claude_b, agy) = {
        use std::os::unix::fs::PermissionsExt;
        let write_sh = |name: &str, body: &str| {
            let p = dir.path().join(name);
            std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            p
        };
        let ca = write_sh(
            "claude-a.sh",
            "if [ \"$1\" = \"--version\" ]; then echo 1.0.0-a; exit 0; fi\nif [ \"$1\" = \"auth\" ]; then echo '{\"loggedIn\":true,\"loginExpiresAt\":\"2030-01-01T00:00:00Z\"}'; exit 0; fi\nexit 1",
        );
        let cb = write_sh(
            "claude-b.sh",
            "if [ \"$1\" = \"--version\" ]; then echo 2.0.0-b; exit 0; fi\nif [ \"$1\" = \"auth\" ]; then echo '{\"loggedIn\":false}'; exit 0; fi\nexit 1",
        );
        let ag = write_sh(
            "agy.sh",
            "if [ \"$1\" = \"--version\" ]; then echo 0.9.0; exit 0; fi\nif [ \"$1\" = \"models\" ]; then echo gemini-2.5-pro; exit 0; fi\nexit 1",
        );
        (ca, cb, ag)
    };

    let claude_path = Arc::new(Mutex::new(claude_a));
    let resolver_path = Arc::clone(&claude_path);
    let cache = Arc::new(ProviderCache::with_cli_resolver(
        move |provider| match provider {
            Provider::Claude => Some(resolver_path.lock().unwrap().clone()),
            Provider::Antigravity => Some(agy.clone()),
            Provider::Codex => None,
        },
    ));

    let hub = Arc::new(Hub::new(crate::db::open_in_memory().unwrap()));
    let router = router_with_provider_cache(hub, cache);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    let first: serde_json::Value = tokio::task::spawn_blocking(move || {
        ureq::get(&format!("http://{addr}/providers"))
            .call()
            .unwrap()
            .body_mut()
            .read_json()
            .unwrap()
    })
    .await
    .unwrap();
    let arr = first.as_array().unwrap();
    assert_eq!(arr.len(), 3);
    assert_eq!(arr[0]["provider"], "claude");
    assert_eq!(arr[0]["version"], "1.0.0-a");
    assert_eq!(arr[0]["logged_in"], true);
    assert_eq!(arr[1]["provider"], "antigravity");
    assert_eq!(arr[1]["version"], "0.9.0");
    assert_eq!(arr[1]["models"], json!(["gemini-2.5-pro"]));
    assert_eq!(arr[1]["logged_in"], true);

    *claude_path.lock().unwrap() = claude_b;
    let second: serde_json::Value = tokio::task::spawn_blocking(move || {
        ureq::get(&format!("http://{addr}/providers"))
            .call()
            .unwrap()
            .body_mut()
            .read_json()
            .unwrap()
    })
    .await
    .unwrap();
    assert_eq!(second[0]["version"], "2.0.0-b");
    assert_eq!(second[0]["logged_in"], false);
    assert_eq!(second[1]["version"], "0.9.0");

    let refreshed: serde_json::Value = tokio::task::spawn_blocking(move || {
        ureq::get(&format!("http://{addr}/providers?refresh=1"))
            .call()
            .unwrap()
            .body_mut()
            .read_json()
            .unwrap()
    })
    .await
    .unwrap();
    assert_eq!(refreshed[0]["version"], "2.0.0-b");
    assert_eq!(refreshed[1]["version"], "0.9.0");

    // POST /providers/{provider}/refresh: just probe back to the right provider.
    let (ok_status, ok_body, bad_status) = tokio::task::spawn_blocking(move || {
        let client: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .into();
        let mut ok = client
            .post(&format!("http://{addr}/providers/antigravity/refresh"))
            .send_empty()
            .unwrap();
        let ok_status = ok.status().as_u16();
        let ok_body: serde_json::Value = ok.body_mut().read_json().unwrap();
        let bad = client
            .post(&format!("http://{addr}/providers/nope/refresh"))
            .send_empty()
            .unwrap();
        (ok_status, ok_body, bad.status().as_u16())
    })
    .await
    .unwrap();
    assert_eq!(ok_status, 200);
    assert_eq!(ok_body["provider"], "antigravity");
    assert_eq!(ok_body["version"], "0.9.0");
    assert!(
        (400..500).contains(&bad_status),
        "Unknown provider should return 4xx, got {bad_status}"
    );
    server.abort();
    assert!(server.await.unwrap_err().is_cancelled());
}

#[tokio::test(flavor = "multi_thread")]
async fn labels_and_room_defaults_api() {
    let proj = tempfile::tempdir().unwrap();
    let folder = proj.path().to_str().unwrap().to_string();
    let hub = Arc::new(Hub::new(crate::db::open_in_memory().unwrap()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router_hub = Arc::clone(&hub);
    tokio::spawn(async move { axum::serve(listener, router(router_hub)).await.unwrap() });

    tokio::task::spawn_blocking(move || {
        let client: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .into();
        let get = |path: &str| -> (u16, serde_json::Value) {
            let mut r = client.get(&format!("http://{addr}{path}")).call().unwrap();
            let status = r.status().as_u16();
            let body = r.body_mut().read_json().unwrap();
            (status, body)
        };
        let post = |path: &str, payload: serde_json::Value| -> (u16, serde_json::Value) {
            let mut r = client
                .post(&format!("http://{addr}{path}"))
                .send_json(payload)
                .unwrap();
            let status = r.status().as_u16();
            let body = r.body_mut().read_json().unwrap();
            (status, body)
        };

        // 1. GET /labels
        let (st, labels) = get("/labels");
        assert_eq!(st, 200);
        let list = labels.as_array().unwrap();
        assert_eq!(list.len(), 6);
        let label_id = |name: &str| -> i64 {
            list.iter().find(|l| l["name"] == name).unwrap()["id"]
                .as_i64()
                .unwrap()
        };
        let planning_id = label_id("Planning");
        let code_id = label_id("Code");
        let design_id = label_id("Design");
        let design_review_id = label_id("Design review");
        assert!(list.iter().find(|l| l["id"] == code_id).unwrap()["writes_code"] == true);

        // 2. POST /labels (create new + match name returned with the same id)
        let (st, created) = post("/labels", json!({ "name": "  QA Automation  " }));
        assert_eq!(st, 200);
        assert_eq!(created["name"], "QA Automation");
        assert_eq!(created["builtin"], false);
        assert_eq!(created["writes_code"], false);
        let custom_id = created["id"].as_i64().unwrap();

        let (st, dup) = post("/labels", json!({ "name": "qaautomation" }));
        assert_eq!(st, 200);
        assert_eq!(dup["id"].as_i64().unwrap(), custom_id);

        let (st, bad_label) = post("/labels", json!({ "name": "   " }));
        assert_eq!(st, 400);
        assert!(bad_label["error"].as_str().is_some());

        // 3. GET /room-defaults before there is room
        let (st, d0) = get("/room-defaults");
        assert_eq!(st, 200);
        assert!(d0["from_room"].is_null());
        assert_eq!(d0["providers"][0]["provider"], "claude");
        assert_eq!(d0["providers"][0]["enabled"], true);
        assert_eq!(d0["providers"][0]["master"], true);
        assert_eq!(
            d0["providers"][0]["label_ids"],
            json!([planning_id, code_id])
        );
        assert_eq!(d0["providers"][1]["provider"], "antigravity");
        assert_eq!(d0["providers"][1]["enabled"], true);
        assert_eq!(d0["providers"][1]["master"], false);
        assert_eq!(
            d0["providers"][1]["label_ids"],
            json!([design_id, design_review_id])
        );

        // 4. POST/rooms with faulty providers must roll back completely (0 rooms)
        for folder in [serde_json::Value::Null, json!("   ")] {
            let (st, error) = post(
                "/rooms",
                json!({
                    "folder": folder,
                    "worktree": true,
                    "providers": [{ "provider": "claude", "master": true, "label_ids": [code_id] }]
                }),
            );
            assert_eq!(st, 400);
            assert_eq!(error["error"], "A Git worktree requires a project folder");
        }

        let (st, _) = post(
            "/rooms",
            json!({
                "folder": folder,
                "providers": [{ "provider": "claude", "master": true, "label_ids": [999_999] }]
            }),
        );
        assert_eq!(st, 400);
        let (st, rooms_empty) = get("/rooms");
        assert_eq!(st, 200);
        assert_eq!(rooms_empty.as_array().unwrap().len(), 0);
        {
            let conn = hub.conn();
            let r_cnt: i64 = conn
                .query_row("SELECT count(*) FROM rooms", [], |r| r.get(0))
                .unwrap();
            let p_cnt: i64 = conn
                .query_row("SELECT count(*) FROM projects", [], |r| r.get(0))
                .unwrap();
            assert_eq!((r_cnt, p_cnt), (0, 0));
        }

        // Create a room with a label, rename it through the headline, close it -> GET/room-defaults from that room
        let (st, r1) = post(
            "/rooms",
            json!({
                "folder": folder,
                "providers": [{
                    "provider": "claude",
                    "master": true,
                    "label_ids": [planning_id, code_id],
                    "model": "opus",
                    "effort": "high"
                }]
            }),
        );
        assert_eq!(st, 200);
        assert_eq!(r1["name"], "New room");
        let r1_code = r1["code"].as_str().unwrap().to_string();
        let r1_id = r1["id"].as_i64().unwrap();

        let (st, _) = post(
            &format!("/rooms/{r1_code}/messages"),
            json!({ "text": "Build a new checkout flow" }),
        );
        assert_eq!(st, 200);

        {
            let conn = hub.conn();
            conn.execute("UPDATE rooms SET status = 'closed' WHERE id = ?1", [r1_id])
                .unwrap();
        }

        let (st, d1) = get("/room-defaults");
        assert_eq!(st, 200);
        assert_eq!(d1["from_room"]["name"], "Build a new checkout flow");
        assert_eq!(d1["providers"][0]["provider"], "claude");
        assert_eq!(d1["providers"][0]["enabled"], true);
        assert_eq!(d1["providers"][0]["master"], true);
        assert_eq!(
            d1["providers"][0]["label_ids"],
            json!([planning_id, code_id])
        );
        assert_eq!(d1["providers"][0]["model"], "opus");
        assert_eq!(d1["providers"][0]["effort"], "high");
        assert_eq!(d1["providers"][1]["provider"], "antigravity");
        assert_eq!(d1["providers"][1]["enabled"], false);
        assert_eq!(d1["providers"][1]["master"], false);
        assert_eq!(d1["providers"][1]["label_ids"], json!([]));

        // Create a new room to test agents, members, labels, masters.
        let (st, r2) = post(
            "/rooms",
            json!({
                "folder": folder,
                "providers": [{
                    "provider": "claude",
                    "master": true,
                    "label_ids": [planning_id],
                    "model": "sonnet",
                    "effort": "medium"
                }]
            }),
        );
        assert_eq!(st, 200);
        let code2 = r2["code"].as_str().unwrap().to_string();

        let (st, detail) = get(&format!("/rooms/{code2}"));
        assert_eq!(st, 200);
        let claude_id = detail["members"][0]["id"].as_i64().unwrap();
        assert_eq!(detail["members"][0]["master"], true);

        // Added anti-gravity -> 200; added particle -> 400
        let (st, launched) = post(
            &format!("/rooms/{code2}/agents"),
            json!({ "provider": "antigravity", "label_ids": [design_id] }),
        );
        assert_eq!(st, 200);
        let agy_id = launched["id"].as_i64().unwrap();

        let (st, _) = post(
            &format!("/rooms/{code2}/agents"),
            json!({ "provider": "antigravity", "label_ids": [design_id] }),
        );
        assert_eq!(st, 400);

        let (st, _) = post(
            &format!("/rooms/{code2}/agents"),
            json!({ "provider": "claude" }),
        );
        assert_eq!(st, 400);

        // 7. POST /members/{id}/labels: empty model/effort remains; null is deleted
        let (st, _) = post(
            &format!("/members/{claude_id}/labels"),
            json!({ "label_ids": [planning_id, code_id] }),
        );
        assert_eq!(st, 200);
        let (st, detail) = get(&format!("/rooms/{code2}"));
        assert_eq!(st, 200);
        let claude_m = detail["members"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["id"] == claude_id)
            .unwrap();
        assert_eq!(claude_m["model"], "sonnet");
        assert_eq!(claude_m["effort"], "medium");
        assert_eq!(claude_m["writer"], true);
        assert_eq!(claude_m["labels"].as_array().unwrap().len(), 2);

        // Remove the model (null), change the effort ("high")
        let (st, _) = post(
            &format!("/members/{claude_id}/labels"),
            json!({ "label_ids": [code_id], "model": null, "effort": "high" }),
        );
        assert_eq!(st, 200);
        let (st, detail) = get(&format!("/rooms/{code2}"));
        assert_eq!(st, 200);
        let claude_m = detail["members"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["id"] == claude_id)
            .unwrap();
        assert!(claude_m["model"].is_null());
        assert_eq!(claude_m["effort"], "high");

        // Remove effort (null), empty model (still null), clear the label
        let (st, _) = post(
            &format!("/members/{claude_id}/labels"),
            json!({ "label_ids": [], "effort": null }),
        );
        assert_eq!(st, 200);
        let (st, detail) = get(&format!("/rooms/{code2}"));
        assert_eq!(st, 200);
        let claude_m = detail["members"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["id"] == claude_id)
            .unwrap();
        assert!(claude_m["model"].is_null());
        assert!(claude_m["effort"].is_null());
        assert_eq!(claude_m["writer"], false);
        assert_eq!(claude_m["labels"].as_array().unwrap().len(), 0);

        // 8. POST /rooms/{code}/master
        let (st, _) = post(
            &format!("/rooms/{code2}/master"),
            json!({ "member_id": agy_id }),
        );
        assert_eq!(st, 200);
        let (st, detail) = get(&format!("/rooms/{code2}"));
        assert_eq!(st, 200);
        let members = detail["members"].as_array().unwrap();
        assert_eq!(
            members.iter().find(|m| m["id"] == claude_id).unwrap()["master"],
            false
        );
        assert_eq!(
            members.iter().find(|m| m["id"] == agy_id).unwrap()["master"],
            true
        );

        let (st, _) = post(
            &format!("/rooms/{code2}/master"),
            json!({ "member_id": 999_999 }),
        );
        assert_eq!(st, 400);
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn room_tasks_and_task_actions_api() {
    use crate::tasks::TaskSpec;

    let proj = tempfile::tempdir().unwrap();
    let folder = proj.path().to_str().unwrap().to_string();
    let hub = Arc::new(Hub::new(crate::db::open_in_memory().unwrap()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router_hub = Arc::clone(&hub);
    tokio::spawn(async move { axum::serve(listener, router(router_hub)).await.unwrap() });

    tokio::task::spawn_blocking(move || {
        let client: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .into();
        let get = |path: &str| -> (u16, serde_json::Value) {
            let mut r = client.get(&format!("http://{addr}{path}")).call().unwrap();
            let status = r.status().as_u16();
            let body = r.body_mut().read_json().unwrap();
            (status, body)
        };
        let post = |path: &str, payload: serde_json::Value| -> (u16, serde_json::Value) {
            let mut r = client
                .post(&format!("http://{addr}{path}"))
                .send_json(payload)
                .unwrap();
            let status = r.status().as_u16();
            let body = r.body_mut().read_json().unwrap();
            (status, body)
        };

        let (st, labels) = get("/labels");
        assert_eq!(st, 200);
        let label_id = |name: &str| -> i64 {
            labels
                .as_array()
                .unwrap()
                .iter()
                .find(|l| l["name"] == name)
                .unwrap()["id"]
                .as_i64()
                .unwrap()
        };
        let planning_id = label_id("Planning");
        let code_id = label_id("Code");
        let design_id = label_id("Design");

        let (st, room) = post(
            "/rooms",
            json!({
                "folder": folder,
                "providers": [
                    { "provider": "claude", "master": true, "label_ids": [planning_id, code_id] },
                    { "provider": "antigravity", "master": false, "label_ids": [design_id] }
                ]
            }),
        );
        assert_eq!(st, 200);
        let code = room["code"].as_str().unwrap().to_string();

        let (st, empty_tasks) = get(&format!("/rooms/{code}/tasks"));
        assert_eq!(st, 200);
        assert_eq!(empty_tasks, json!([]));
        let (st, _) = get("/rooms/nope/tasks");
        assert_eq!(st, 400);

        let (st, detail) = get(&format!("/rooms/{code}"));
        assert_eq!(st, 200);
        let members = detail["members"].as_array().unwrap();
        let claude_id = members.iter().find(|m| m["label"] == "Claude").unwrap()["id"]
            .as_i64()
            .unwrap();
        let agy_id = members
            .iter()
            .find(|m| m["label"] == "Antigravity")
            .unwrap()["id"]
            .as_i64()
            .unwrap();
        let key_of = |mid: i64| -> String {
            hub.conn()
                .query_row(
                    "SELECT session_key FROM members WHERE id = ?1",
                    [mid],
                    |r| r.get(0),
                )
                .unwrap()
        };
        let ck = key_of(claude_id);
        let ak = key_of(agy_id);
        hub.read(&ck).unwrap();
        hub.read(&ak).unwrap();

        hub.post_user(&code, "Design and implement the new feature")
            .unwrap();
        let m_turn = hub.turn_start(claude_id).unwrap();
        hub.begin_task_turn(claude_id, &m_turn).unwrap();
        hub.read(&ck).unwrap();
        hub.create_tasks(
            &ck,
            &[
                TaskSpec {
                    ref_id: Some("d".into()),
                    label: "Design".into(),
                    provider: None,
                    title: "Design the UI".into(),
                    brief: Some("Design the screen".into()),
                    after: None,
                },
                TaskSpec {
                    ref_id: Some("c".into()),
                    label: "Code".into(),
                    provider: None,
                    title: "Implement the API".into(),
                    brief: None,
                    after: Some(vec!["d".into()]),
                },
                TaskSpec {
                    ref_id: Some("p".into()),
                    label: "Planning".into(),
                    provider: None,
                    title: "Summarize the work".into(),
                    brief: None,
                    after: Some(vec!["c".into()]),
                },
            ],
        )
        .unwrap();
        let master_msg_id = hub
            .post_turn_reply(claude_id, &m_turn, "I created three tasks.")
            .unwrap()
            .unwrap();
        hub.settle_task_turn(
            claude_id,
            std::time::Instant::now(),
            false,
            &m_turn,
            Some(("I created three tasks.", None)),
            None,
        )
        .unwrap();

        let (st, plans) = get(&format!("/rooms/{code}/tasks"));
        assert_eq!(st, 200);
        let plans_arr = plans.as_array().unwrap();
        assert_eq!(plans_arr.len(), 1);
        assert_eq!(plans_arr[0]["message_id"], master_msg_id);
        let tasks = plans_arr[0]["tasks"].as_array().unwrap();
        assert_eq!(tasks.len(), 3);
        let t1_id = tasks[0]["id"].as_i64().unwrap();
        let t2_id = tasks[1]["id"].as_i64().unwrap();
        let t3_id = tasks[2]["id"].as_i64().unwrap();
        assert_eq!(tasks[0]["state"], "queued");
        assert_eq!(tasks[0]["provider"], "Antigravity");
        assert_eq!(tasks[0]["label"], "Design");
        // The UI polls this list every two seconds and never shows a brief.
        assert!(tasks[0].get("brief").is_none());
        assert_eq!(tasks[1]["state"], "waiting_dep");
        assert_eq!(tasks[1]["waiting_for"], "Design");
        assert_eq!(tasks[2]["state"], "waiting_dep");
        assert_eq!(tasks[2]["waiting_for"], "Code");

        // Antigravity runs Task #1, sending messages and requesting permission to join `reason`.
        let t1_turn = hub.turn_start(agy_id).unwrap();
        hub.begin_task_turn(agy_id, &t1_turn).unwrap();
        hub.read(&ak).unwrap();
        hub.post_agent(&ak, "WIP checking the changes", None)
            .unwrap();
        hub.request_permission(&ak, "Bash", "npx stylelint .", Some("Check CSS"))
            .unwrap();

        let (st, perms) = get(&format!("/rooms/{code}/permissions"));
        assert_eq!(st, 200);
        let perms_arr = perms.as_array().unwrap();
        assert_eq!(perms_arr.len(), 1);
        assert_eq!(perms_arr[0]["reason"], "Check CSS");
        assert_eq!(perms_arr[0]["tool_name"], "Bash");
        assert_eq!(perms_arr[0]["status"], "pending");

        let (st, msgs) = get(&format!("/rooms/{code}/messages?after=0"));
        assert_eq!(st, 200);
        let msgs_arr = msgs.as_array().unwrap();
        let master_msg = msgs_arr.iter().find(|m| m["id"] == master_msg_id).unwrap();
        assert!(master_msg["task_id"].is_null());
        let wip_msg = msgs_arr
            .iter()
            .find(|m| m["body"] == "WIP checking the changes")
            .unwrap();
        assert_eq!(wip_msg["task_id"], t1_id);

        let (st, plans) = get(&format!("/rooms/{code}/tasks"));
        assert_eq!(st, 200);
        assert_eq!(plans[0]["tasks"][0]["state"], "needs_user");

        // Follow the #1 error -> failed, then test retry, done, cancel through POST /tasks/{id}.
        hub.settle_task_turn(
            agy_id,
            std::time::Instant::now(),
            false,
            &t1_turn,
            None,
            Some("disconnected"),
        )
        .unwrap();
        let (st, plans) = get(&format!("/rooms/{code}/tasks"));
        assert_eq!(st, 200);
        assert_eq!(plans[0]["tasks"][0]["state"], "failed");
        assert_eq!(plans[0]["tasks"][0]["note"], "disconnected");

        let (st, res) = post(&format!("/tasks/{t1_id}"), json!({ "action": "retry" }));
        assert_eq!(st, 200);
        assert_eq!(res, json!({ "ok": true }));
        let (st, plans) = get(&format!("/rooms/{code}/tasks"));
        assert_eq!(st, 200);
        assert_eq!(plans[0]["tasks"][0]["state"], "queued");
        assert!(plans[0]["tasks"][0]["note"].is_null());

        let (st, res) = post(&format!("/tasks/{t1_id}"), json!({ "action": "done" }));
        assert_eq!(st, 200);
        assert_eq!(res, json!({ "ok": true }));
        let (st, plans) = get(&format!("/rooms/{code}/tasks"));
        assert_eq!(st, 200);
        assert_eq!(plans[0]["tasks"][0]["state"], "done");
        assert_eq!(plans[0]["tasks"][1]["state"], "queued");
        assert!(plans[0]["tasks"][1]["waiting_for"].is_null());

        let (st, res) = post(&format!("/tasks/{t2_id}"), json!({ "action": "cancel" }));
        assert_eq!(st, 200);
        assert_eq!(res, json!({ "ok": true }));
        let (st, plans) = get(&format!("/rooms/{code}/tasks"));
        assert_eq!(st, 200);
        assert_eq!(plans[0]["tasks"][1]["id"], t2_id);
        assert_eq!(plans[0]["tasks"][1]["state"], "cancelled");
        assert_eq!(plans[0]["tasks"][2]["id"], t3_id);
        assert_eq!(plans[0]["tasks"][2]["state"], "cancelled");

        let (st, _) = post(&format!("/tasks/{t1_id}"), json!({ "action": "retry" }));
        assert_eq!(st, 400);
        let (st, _) = post(&format!("/tasks/{t1_id}"), json!({ "action": "invalid" }));
        assert_eq!(st, 400);
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn room_rename_and_delete_routes() {
    let hub = Arc::new(Hub::new(crate::db::open_in_memory().unwrap()));
    let code = hub.create_room("Old", "", None, "review").unwrap().code;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(hub)).await.unwrap() });

    tokio::task::spawn_blocking(move || {
        let client: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .into();
        let rename = |code: &str, name: &str| -> (u16, serde_json::Value) {
            let mut r = client
                .post(&format!("http://{addr}/rooms/{code}/name"))
                .send_json(json!({ "name": name }))
                .unwrap();
            let status = r.status().as_u16();
            (status, r.body_mut().read_json().unwrap())
        };
        let delete = |code: &str| -> (u16, serde_json::Value) {
            let mut r = client
                .delete(&format!("http://{addr}/rooms/{code}"))
                .call()
                .unwrap();
            let status = r.status().as_u16();
            (status, r.body_mut().read_json().unwrap())
        };

        let (st, room) = rename(&code, " New ");
        assert_eq!(
            (st, room["name"].as_str(), room["code"].as_str()),
            (200, Some("New"), Some(code.as_str()))
        );
        assert_eq!(rename(&code, "  ").0, 400);
        assert_eq!(rename("none", "Name").0, 404);
        assert_eq!(delete("none").0, 404);
        assert_eq!(delete(&code), (200, json!({ "ok": true })));
        assert_eq!(delete(&code).0, 404);
        assert_eq!(rename(&code, "Name").0, 404);
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn room_usage_route_lists_models_and_unmeasured_runs() {
    let hub = Arc::new(Hub::new(crate::db::open_in_memory().unwrap()));
    let code = hub.create_room("Usage", "", None, "review").unwrap().code;
    let (room, key) = hub.add_test_member(&code, "claude_code").unwrap();
    let member = hub.member(&key).unwrap().id;
    {
        let conn = hub.conn();
        conn.execute_batch(&format!(
            "INSERT INTO turn_usage (id, member_id, room_id, provider, status, source)
                 VALUES (1, {member}, {room}, 'claude_code', 'ok', 'fixture'),
                        (2, {member}, {room}, 'claude_code', 'stopped', 'none');
             INSERT INTO turn_model_usage (turn_id, model, input_tokens, output_tokens,
                    cache_read_tokens, cache_write_tokens, cost_usd)
                 VALUES (1, 'claude-opus-5-5', 10, 20, 100, 5, 0.5);"
        ))
        .unwrap();
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(hub)).await.unwrap() });

    tokio::task::spawn_blocking(move || {
        let client: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .into();
        let get = |path: &str| -> (u16, serde_json::Value) {
            let mut r = client.get(&format!("http://{addr}{path}")).call().unwrap();
            let status = r.status().as_u16();
            (status, r.body_mut().read_json().unwrap())
        };

        assert_eq!(
            get(&format!("/rooms/{code}/usage")),
            (
                200,
                json!({
                    "models": [{
                        "provider": "claude", "model": "claude-opus-5-5", "turns": 1,
                        "input_tokens": 115, "cached_tokens": 100, "output_tokens": 20,
                        "cost_usd": 0.5,
                    }],
                    "unmeasured": [{"provider": "claude", "turns": 1}],
                })
            )
        );
        assert_eq!(get("/rooms/nope/usage").0, 404);
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn members_and_agent_lifecycle_routes() {
    let proj = tempfile::tempdir().unwrap();
    let hub = Arc::new(Hub::new(crate::db::open_in_memory().unwrap()));
    let code = hub
        .create_room("Team", "", Some(proj.path().to_str().unwrap()), "review")
        .unwrap()
        .code;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(hub)).await.unwrap() });

    tokio::task::spawn_blocking(move || {
        let client: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .into();
        let post = |path: &str, body: serde_json::Value| -> (u16, serde_json::Value) {
            let mut r = client
                .post(&format!("http://{addr}{path}"))
                .send_json(body)
                .unwrap();
            let status = r.status().as_u16();
            (status, r.body_mut().read_json().unwrap())
        };
        // These routes read no body. Real clients send `Content-Length: 0`; sending `{}` lets the
        // server answer and close before the body is written, which Windows reports as 10053.
        let post_empty = |path: &str| -> (u16, serde_json::Value) {
            let mut r = client
                .post(&format!("http://{addr}{path}"))
                .send_empty()
                .unwrap();
            let status = r.status().as_u16();
            (status, r.body_mut().read_json().unwrap())
        };

        let (st, launched) = post(
            &format!("/rooms/{code}/agents"),
            json!({ "provider": "claude" }),
        );
        assert_eq!(st, 200);
        let member_id = launched["id"].as_i64().unwrap();

        assert_eq!(
            post_empty(&format!("/members/{member_id}/restart")),
            (200, json!({ "ok": true }))
        );
        assert_eq!(
            post_empty(&format!("/members/{member_id}/resume")),
            (200, json!({ "ok": true }))
        );
        assert_eq!(
            post_empty(&format!("/members/{member_id}/remove")),
            (200, json!({ "ok": true }))
        );
        assert_eq!(post_empty(&format!("/members/{member_id}/resume")).0, 400);
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn canvas_files_and_env_routes() {
    let proj = tempfile::tempdir().unwrap();
    let board_dir = proj.path().join(".strix").join("canvas").join("home");
    std::fs::create_dir_all(&board_dir).unwrap();
    std::fs::write(board_dir.join("Hero.html"), "<h1>Hello</h1>").unwrap();

    let hub = Arc::new(Hub::new(crate::db::open_in_memory().unwrap()));
    let code = hub
        .create_room("Design", "", Some(proj.path().to_str().unwrap()), "review")
        .unwrap()
        .code;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(hub)).await.unwrap() });

    tokio::task::spawn_blocking(move || {
        let client: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .into();

        let mut list_resp = client
            .get(&format!("http://{addr}/rooms/{code}/canvas"))
            .call()
            .unwrap();
        assert_eq!(list_resp.status().as_u16(), 200);
        let canvas_json: serde_json::Value = list_resp.body_mut().read_json().unwrap();
        assert_eq!(canvas_json["pages"][0]["name"], "home");

        let mut board_resp = client
            .get(&format!("http://{addr}/rooms/{code}/canvas/home/Hero.html"))
            .call()
            .unwrap();
        assert_eq!(board_resp.status().as_u16(), 200);
        assert_eq!(
            board_resp
                .headers()
                .get("content-security-policy")
                .and_then(|v| v.to_str().ok()),
            Some(SANDBOX_CSP)
        );
        assert_eq!(
            board_resp
                .headers()
                .get("cache-control")
                .and_then(|v| v.to_str().ok()),
            Some("no-store")
        );
        assert!(
            board_resp
                .body_mut()
                .read_to_string()
                .unwrap()
                .contains("<h1>Hello</h1>")
        );

        let mut comment_resp = client
            .post(&format!("http://{addr}/rooms/{code}/canvas/comments"))
            .send_json(json!({
                "page": "home",
                "file": "Hero.html",
                "selector": "h1",
                "text": "Increase contrast"
            }))
            .unwrap();
        assert_eq!(comment_resp.status().as_u16(), 200);
        let comment_json: serde_json::Value = comment_resp.body_mut().read_json().unwrap();
        assert!(comment_json["id"].as_i64().is_some());

        let mut env_resp = client
            .get(&format!("http://{addr}/rooms/{code}/env"))
            .call()
            .unwrap();
        assert_eq!(env_resp.status().as_u16(), 200);
        let env_json: serde_json::Value = env_resp.body_mut().read_json().unwrap();
        assert!(env_json.is_object());

        let pr_resp = client
            .post(&format!("http://{addr}/rooms/{code}/prs"))
            .send_json(json!({ "pr": "not-a-pr" }))
            .unwrap();
        assert_eq!(pr_resp.status().as_u16(), 400);

        let mut upload_resp = client
            .post(&format!("http://{addr}/rooms/{code}/files"))
            .send_json(json!({
                "name": "note.txt",
                "mime": "text/plain",
                "data_base64": "aGVsbG8="
            }))
            .unwrap();
        assert_eq!(upload_resp.status().as_u16(), 200);
        let uploaded: serde_json::Value = upload_resp.body_mut().read_json().unwrap();
        let file_id = uploaded["id"].as_i64().unwrap();

        let mut files_resp = client
            .get(&format!("http://{addr}/rooms/{code}/files"))
            .call()
            .unwrap();
        assert_eq!(files_resp.status().as_u16(), 200);
        let files_json: serde_json::Value = files_resp.body_mut().read_json().unwrap();
        assert_eq!(files_json.as_array().unwrap().len(), 1);

        let mut del_resp = client
            .delete(&format!("http://{addr}/rooms/{code}/files/{file_id}"))
            .call()
            .unwrap();
        assert_eq!(del_resp.status().as_u16(), 200);
        assert_eq!(
            del_resp
                .body_mut()
                .read_json::<serde_json::Value>()
                .unwrap(),
            json!({ "ok": true })
        );
    })
    .await
    .unwrap();
}

fn keep_error_callsites_enabled() {
    static INSTALLED: std::sync::Once = std::sync::Once::new();
    INSTALLED.call_once(|| {
        let _ = tracing::subscriber::set_global_default(
            tracing_subscriber::fmt()
                .with_max_level(tracing::Level::DEBUG)
                .with_writer(std::io::sink)
                .finish(),
        );
    });
}

async fn response_parts(response: axum::response::Response) -> (u16, serde_json::Value) {
    let status = response.status().as_u16();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let body = serde_json::from_slice(&bytes).unwrap();
    (status, body)
}

#[tokio::test]
async fn api_error_maps_bad_request_not_found_and_internal_without_logging_private_text() {
    use axum::response::IntoResponse;

    keep_error_callsites_enabled();

    let (status, body) =
        response_parts(ApiError::bad_request("invalid field").into_response()).await;
    assert_eq!((status, body), (400, json!({ "error": "invalid field" })));

    let (status, body) = response_parts(ApiError::not_found("missing item").into_response()).await;
    assert_eq!((status, body), (404, json!({ "error": "missing item" })));

    let wrapped_room = anyhow::Error::new(RoomNotFound("ab12".into())).context("lookup failed");
    let (status, body) = response_parts(ApiError::from(wrapped_room).into_response()).await;
    assert_eq!(status, 404);
    assert!(body["error"].as_str().unwrap().contains("lookup failed"));

    let missing_project = anyhow::Error::new(crate::hub::ProjectNotFound(7));
    let (status, body) = response_parts(ApiError::from(missing_project).into_response()).await;
    assert_eq!(
        (status, body),
        (404, json!({ "error": "Project #7 does not exist" }))
    );

    let query_miss = ApiError::from(anyhow::Error::new(rusqlite::Error::QueryReturnedNoRows));
    let (status, _) = response_parts(query_miss.into_response()).await;
    assert_eq!(status, 400);

    let capture = tempfile::NamedTempFile::new().unwrap();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_max_level(tracing::Level::ERROR)
        .with_writer(capture.reopen().unwrap())
        .finish();
    let internal_response = tracing::subscriber::with_default(subscriber, || {
        ApiError::internal("database", "secret_token_should_not_be_logged").into_response()
    });
    let (status, body) = response_parts(internal_response).await;
    assert_eq!(
        (status, body),
        (500, json!({ "error": "secret_token_should_not_be_logged" }))
    );
    let log = std::fs::read_to_string(capture.path()).unwrap();
    assert!(
        log.contains("HTTP API request failed with internal error")
            && log.contains("error_kind=\"database\""),
        "expected internal error log, got: {log:?}"
    );
    assert!(
        !log.contains("secret_token_should_not_be_logged"),
        "internal error log must not leak message text: {log:?}"
    );

    let join_err = tokio::spawn(async { panic!("boom") }).await.unwrap_err();
    let (status, body) = response_parts(ApiError::from(join_err).into_response()).await;
    assert_eq!(status, 500);
    assert!(body["error"].as_str().is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn internal_database_failure_returns_500_json_error_over_http() {
    let hub = Arc::new(Hub::new(crate::db::open_in_memory().unwrap()));
    hub.conn()
        .execute_batch("PRAGMA foreign_keys = OFF; DROP TABLE rooms;")
        .unwrap();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(hub)).await.unwrap() });

    tokio::task::spawn_blocking(move || {
        let client: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .into();
        let mut resp = client.get(&format!("http://{addr}/rooms")).call().unwrap();
        assert_eq!(resp.status().as_u16(), 500);
        let body: serde_json::Value = resp.body_mut().read_json().unwrap();
        assert!(body["error"].as_str().unwrap().contains("rooms"));
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn upload_storage_io_failure_returns_500_with_redacted_log_and_bad_input_stays_400() {
    use axum::response::IntoResponse;

    keep_error_callsites_enabled();

    let proj = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(proj.path().join(".strix")).unwrap();
    // Place a regular file where `.strix/files` must be created to trigger an internal storage I/O error.
    std::fs::write(proj.path().join(".strix/files"), b"not a directory").unwrap();

    let hub = Arc::new(Hub::new(crate::db::open_in_memory().unwrap()));
    let code = hub
        .create_room("Upload", "", Some(proj.path().to_str().unwrap()), "review")
        .unwrap()
        .code;

    // Direct conversion check: verifies status 500, verbatim error text, and static-kind log without private text.
    let err = hub
        .upload_user_file(&code, "secret_report.txt", Some("text/plain"), b"hello")
        .unwrap_err();
    let expected_msg = err.to_string();
    let capture = tempfile::NamedTempFile::new().unwrap();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_max_level(tracing::Level::ERROR)
        .with_writer(capture.reopen().unwrap())
        .finish();
    let direct_response =
        tracing::subscriber::with_default(subscriber, || ApiError::from(err).into_response());
    let (status, body) = response_parts(direct_response).await;
    assert_eq!((status, body), (500, json!({ "error": expected_msg })));
    let log = std::fs::read_to_string(capture.path()).unwrap();
    assert!(
        log.contains("HTTP API request failed with internal error")
            && log.contains("error_kind=\"storage\""),
        "expected storage internal error log, got: {log:?}"
    );
    assert!(
        !log.contains(&expected_msg) && !log.contains("secret_report.txt"),
        "storage internal error log must not leak error message or filename: {log:?}"
    );

    // End-to-end HTTP check: valid upload returns 500 with same JSON body, invalid input stays 400.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(hub)).await.unwrap() });

    tokio::task::spawn_blocking(move || {
        let client: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .into();

        let mut bad_resp = client
            .post(&format!("http://{addr}/rooms/{code}/files"))
            .send_json(json!({
                "name": "note.txt",
                "mime": "text/plain",
                "data_base64": "!!!not-base64!!!"
            }))
            .unwrap();
        assert_eq!(bad_resp.status().as_u16(), 400);
        let bad_body: serde_json::Value = bad_resp.body_mut().read_json().unwrap();
        assert!(
            bad_body["error"]
                .as_str()
                .unwrap()
                .starts_with("Invalid file data:")
        );

        let mut io_resp = client
            .post(&format!("http://{addr}/rooms/{code}/files"))
            .send_json(json!({
                "name": "note.txt",
                "mime": "text/plain",
                "data_base64": "aGVsbG8="
            }))
            .unwrap();
        assert_eq!(io_resp.status().as_u16(), 500);
        let io_body: serde_json::Value = io_resp.body_mut().read_json().unwrap();
        assert_eq!(io_body, json!({ "error": expected_msg }));
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn skill_revision_routes_return_documents_or_404() {
    let hub = Arc::new(Hub::new(crate::db::open_in_memory().unwrap()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(hub)).await.unwrap() });
    tokio::task::spawn_blocking(move || {
        let base = format!("http://{addr}");
        let post = |path: &str, body: serde_json::Value| -> serde_json::Value {
            ureq::post(&format!("{base}{path}"))
                .send_json(body)
                .unwrap()
                .body_mut()
                .read_json()
                .unwrap()
        };
        let get = |path: &str| -> serde_json::Value {
            ureq::get(&format!("{base}{path}"))
                .call()
                .unwrap()
                .body_mut()
                .read_json()
                .unwrap()
        };
        let draft = |documents: serde_json::Value| {
            json!({
                "name": "Release", "description": "When shipping.",
                "instructions": "Use the files.", "documents": documents,
            })
        };

        // The largest set a revision accepts fits in one request, even when JSON escapes every byte.
        let widest = "\u{1}".repeat(64 * 1024);
        let documents: Vec<_> = (0..4)
            .map(|n| json!({ "name": format!("{n}.txt"), "content": widest }))
            .collect();
        let full = post("/skills", draft(json!(documents)));
        assert_eq!(full["skill"]["document_count"], 4, "{}", full["status"]);

        let created = post(
            "/skills",
            draft(json!([{ "name": "a.md", "content": "First" }])),
        );
        let id = created["skill"]["id"].as_i64().unwrap();
        let first = &created["skill"]["documents"][0];
        let document = first["id"].as_i64().unwrap();
        assert_eq!(first["name"], "a.md");
        assert_eq!(first["media_type"], "text/markdown");
        assert_eq!(first["size_bytes"], 5);

        let mut edit = draft(json!([{ "name": "a.md", "content": "Second" }]));
        edit["base_revision_id"] = created["skill"]["revision_id"].clone();
        assert_eq!(post(&format!("/skills/{id}"), edit)["skill"]["revision"], 2);

        let old = get(&format!("/skills/{id}/revisions/1"));
        assert_eq!(old["revision"], 1);
        assert_eq!(&old["documents"][0], first);
        let mut expected = first.clone();
        expected["content"] = json!("First");
        assert_eq!(
            get(&format!("/skills/{id}/revisions/1/documents/{document}")),
            expected
        );

        let invalid = post(
            "/skills",
            draft(json!([{ "name": "a.png", "content": "x" }])),
        );
        assert_eq!(
            invalid,
            json!({ "status": "invalid", "fields": { "documents": [
                "a.png is not supported. Add .md, .txt, .csv, or .json files."
            ] } })
        );

        for path in [
            format!("/skills/{id}/revisions/3"),
            "/skills/999999/revisions/1".to_string(),
            format!("/skills/{id}/revisions/1/documents/999999"),
            format!("/skills/{id}/revisions/2/documents/{document}"),
        ] {
            let missing = ureq::get(&format!("{base}{path}")).call();
            assert!(
                matches!(missing, Err(ureq::Error::StatusCode(404))),
                "{path}: {missing:?}"
            );
        }
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn skill_revision_routes_return_scripts_or_404() {
    let hub = Arc::new(Hub::new(crate::db::open_in_memory().unwrap()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(hub)).await.unwrap() });
    tokio::task::spawn_blocking(move || {
        let base = format!("http://{addr}");
        let post = |path: &str, body: serde_json::Value| -> serde_json::Value {
            ureq::post(&format!("{base}{path}"))
                .send_json(body)
                .unwrap()
                .body_mut()
                .read_json()
                .unwrap()
        };
        let get = |path: &str| -> serde_json::Value {
            ureq::get(&format!("{base}{path}"))
                .call()
                .unwrap()
                .body_mut()
                .read_json()
                .unwrap()
        };
        let draft = |scripts: serde_json::Value| {
            json!({
                "name": "Release", "description": "When shipping.",
                "instructions": "Run the scripts.",
                "documents": [{ "name": "a.md", "content": "Guide" }],
                "scripts": scripts,
            })
        };

        let created = post(
            "/skills",
            draft(json!([{ "name": "build.PS1", "content": "Write-Host hi" }])),
        );
        let id = created["skill"]["id"].as_i64().unwrap();
        assert_eq!(created["skill"]["document_count"], 1);
        assert_eq!(created["skill"]["script_count"], 1);
        let first = &created["skill"]["scripts"][0];
        let script = first["id"].as_i64().unwrap();
        assert_eq!(first["name"], "build.PS1");
        assert_eq!(first["interpreter"], "pwsh");
        assert_eq!(first["size_bytes"], 13);
        let document = created["skill"]["documents"][0]["id"].as_i64().unwrap();

        let mut edit = draft(json!([{ "name": "build.PS1", "content": "Write-Host two" }]));
        edit["base_revision_id"] = created["skill"]["revision_id"].clone();
        assert_eq!(post(&format!("/skills/{id}"), edit)["skill"]["revision"], 2);

        let old = get(&format!("/skills/{id}/revisions/1"));
        assert_eq!(&old["scripts"][0], first);
        let mut expected = first.clone();
        expected["content"] = json!("Write-Host hi");
        assert_eq!(
            get(&format!("/skills/{id}/revisions/1/scripts/{script}")),
            expected
        );
        assert_eq!(get("/skills")[0]["script_count"], 1);

        let invalid = post(
            "/skills",
            draft(json!([{ "name": "tool.rb", "content": "puts" }])),
        );
        assert_eq!(
            invalid,
            json!({ "status": "invalid", "fields": { "scripts": [
                "tool.rb is not supported. Add .sh, .ps1, .py, .js, .mjs, or .cjs files."
            ] } })
        );
        // A request that names no scripts is a skill without any.
        let plain = post(
            "/skills",
            json!({ "name": "Plain", "description": "", "instructions": "Text" }),
        );
        assert_eq!(plain["skill"]["scripts"], json!([]));

        for path in [
            format!("/skills/{id}/revisions/1/scripts/999999"),
            format!("/skills/{id}/revisions/1/scripts/{document}"),
            format!("/skills/{id}/revisions/2/scripts/{script}"),
            format!("/skills/999999/revisions/1/scripts/{script}"),
            format!("/skills/{id}/revisions/1/documents/{script}"),
        ] {
            let missing = ureq::get(&format!("{base}{path}")).call();
            assert!(
                matches!(missing, Err(ureq::Error::StatusCode(404))),
                "{path}: {missing:?}"
            );
        }
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn skill_script_trust_routes_list_and_revoke() {
    let hub = Arc::new(Hub::new(crate::db::open_in_memory().unwrap()));
    hub.conn()
        .execute_batch(
            "INSERT INTO projects(id, name, folder) VALUES (1, 'shop', '/work/shop');
             INSERT INTO skills(id) VALUES (1);
             INSERT INTO skill_revisions(id, skill_id, revision, name, instructions)
               VALUES (1, 1, 1, 'Release', 'Ship.');
             UPDATE skills SET current_revision_id = 1;
             INSERT INTO skill_script_trusts(id, project_id, skill_id, script_name, sha256, created_at)
               VALUES (7, 1, 1, 'mark.sh', 'abc', 100);",
        )
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(hub)).await.unwrap() });
    tokio::task::spawn_blocking(move || {
        let base = format!("http://{addr}");
        let read = |mut response: ureq::http::Response<ureq::Body>| -> serde_json::Value {
            response.body_mut().read_json().unwrap()
        };
        let list = format!("{base}/skills/1/script-trusts");
        assert_eq!(
            read(ureq::get(&list).call().unwrap()),
            json!([{
                "id": 7, "project_id": 1, "project_name": "shop",
                "script_name": "mark.sh", "sha256": "abc", "created_at": 100,
            }])
        );
        let trust = format!("{base}/skill-script-trusts/7");
        assert_eq!(read(ureq::delete(&trust).call().unwrap()), json!({}));
        assert_eq!(read(ureq::get(&list).call().unwrap()), json!([]));
        for missing in [
            ureq::delete(&trust).call(),
            ureq::get(&format!("{base}/skills/999/script-trusts")).call(),
        ] {
            assert!(
                matches!(missing, Err(ureq::Error::StatusCode(404))),
                "{missing:?}"
            );
        }
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn send_now_route_admits_only_a_waiting_message() {
    let proj = tempfile::tempdir().unwrap();
    let hub = Arc::new(Hub::new(crate::db::open_in_memory().unwrap()));
    let code = hub
        .create_room("Team", "", Some(proj.path().to_str().unwrap()), "review")
        .unwrap()
        .code;
    let member = hub
        .launch_test_agent(&code, crate::agents::Provider::Claude, &["Planning"])
        .unwrap();
    let message = hub.post_user(&code, "there?").unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let served = hub.clone();
    tokio::spawn(async move { axum::serve(listener, router(served)).await.unwrap() });

    let send = move || {
        let client: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .into();
        let mut response = client
            .post(&format!("http://{addr}/members/{member}/answer"))
            .send_json(json!({ "message_id": message }))
            .unwrap();
        let status = response.status().as_u16();
        let body: serde_json::Value = response.body_mut().read_json().unwrap();
        (status, body)
    };
    let (status, body) = tokio::task::spawn_blocking(send).await.unwrap();
    assert_eq!(status, 400, "{body}");

    crate::lock_or_recover(&hub.queued_notice, "queued_notice").insert(member);
    let (status, body) = tokio::task::spawn_blocking(send).await.unwrap();
    assert_eq!((status, body), (200, json!({ "ok": true })));
    assert_eq!(hub.take_answer_jobs().len(), 1);
}

#[tokio::test]
async fn creation_survives_a_dropped_request() {
    let parent = tempfile::tempdir().unwrap();
    let repo = parent.path().join("shop");
    std::fs::create_dir_all(&repo).unwrap();
    let git = |args: &[&str]| {
        let mut cmd = std::process::Command::new("git");
        cmd.args(args).current_dir(&repo);
        for name in [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_INDEX_FILE",
            "GIT_COMMON_DIR",
        ] {
            cmd.env_remove(name);
        }
        assert!(cmd.status().unwrap().success(), "git {args:?}");
    };
    git(&["init", "-q"]);
    git(&["config", "user.name", "Test"]);
    git(&["config", "user.email", "test@example.invalid"]);
    git(&["config", "commit.gpgsign", "false"]);
    git(&["config", "core.hooksPath", ".git/hooks"]);
    git(&["commit", "-q", "--allow-empty", "-m", "base"]);
    let hook = repo.join(".git/hooks/post-checkout");
    std::fs::write(&hook, "#!/bin/sh\nsleep 2\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let hub = Arc::new(Hub::new(crate::db::open_in_memory().unwrap()));
    let request = serde_json::from_value(serde_json::json!({
        "folder": repo, "providers": [{"provider": "claude"}], "worktree": true,
    }))
    .unwrap();

    let response = rooms::create_room(State(hub.clone()), axum::Json(request));
    let dropped = tokio::time::timeout(std::time::Duration::from_millis(500), response).await;
    assert!(dropped.is_err(), "the request ended before it was dropped");

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while hub.list_rooms().unwrap().is_empty() {
        assert!(std::time::Instant::now() < deadline, "no room was created");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn general_room_creation_route_accepts_null_and_rejects_a_worktree() {
    let root = tempfile::tempdir().unwrap();
    let hub = Arc::new(Hub::with_test_general_root(root.path()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(hub)).await.unwrap() });
    let room = tokio::task::spawn_blocking(move || {
        let post = |worktree: bool| ureq::post(&format!("http://{addr}/rooms"))
            .send_json(json!({"folder":null, "worktree":worktree, "providers":[{"provider":"claude","master":true}]}));
        assert!(matches!(post(true),Err(ureq::Error::StatusCode(400))));
        let defaults = |suffix: &str| ureq::get(&format!("http://{addr}/room-defaults{suffix}"))
            .call().unwrap().body_mut().read_json::<serde_json::Value>().unwrap();
        let seed = defaults("");
        assert_eq!(defaults("?scope=general"), seed);
        let room = post(false).unwrap().body_mut().read_json::<serde_json::Value>().unwrap();
        assert_eq!(defaults(""), seed);
        let general = defaults("?scope=general");
        assert!(!general["from_room"].is_null());
        assert_eq!(general["providers"][1]["enabled"], false);
        let project = tempfile::tempdir().unwrap();
        ureq::post(&format!("http://{addr}/rooms"))
            .send_json(json!({"folder":project.path(),"providers":[{"provider":"codex","master":true}]})).unwrap();
        assert_eq!(defaults("")["providers"][2]["master"], true);
        assert_eq!(defaults("?scope=general"), general);
        room
    }).await.unwrap();
    assert_eq!(room["general"], true);
    assert!(room["folder"].is_null() && room["work_folder"].is_null());
    assert!(
        root.path()
            .join("general")
            .join(room["code"].as_str().unwrap())
            .is_dir()
    );
}
