use super::*;
use crate::accounts::FILE;
use std::fs;
use tempfile::tempdir;
use totp_rs::TOTP;

const PASSWORD: &str = "Example-Pass-42";
const PIN: &str = "682951";
const KEY: [u8; 32] = [19; 32];
fn signin(s: &mut Server, name: &str, password: &str) -> String {
    s.credentials(&HeaderMap::new(), name, password, None)
        .unwrap()
        .0
        .unwrap()
}

#[test]
fn login_guards_expiry_and_switching_tabs() {
    let tmp = tempdir().unwrap();
    let mut s = Server::open(tmp.path(), KEY, Some(PASSWORD), true).unwrap();
    let mut headers = HeaderMap::new();
    let challenge = s.captcha.issue().unwrap();
    assert!(s
        .login(
            &headers,
            Login {
                username: "admin".into(),
                password: PASSWORD.into(),
                captcha_id: challenge.id,
                answer: "invalid".into(),
                key: None,
                code: None
            }
        )
        .is_err());
    assert!(s.sessions.is_empty());
    let first = signin(&mut s, "admin", PASSWORD);
    let cookie = s.cookie(&first);
    assert!(cookie.ends_with("; Secure") && cookie.contains("HttpOnly; SameSite=Strict"));
    headers.insert(COOKIE, cookie.split(';').next().unwrap().parse().unwrap());
    assert_eq!(s.token(&headers, false).as_ref(), Some(&first));
    assert!(s.token(&headers, true).is_none());
    headers.insert(
        "x-cloudnotes-session",
        s.sessions[&first].id.parse().unwrap(),
    );
    assert!(s.token(&headers, true).is_some());
    let next = s
        .credentials(&headers, "admin", PASSWORD, None)
        .unwrap()
        .0
        .unwrap();
    assert!(!s.sessions.contains_key(&first));
    headers.insert(COOKIE, format!("cn_session={next}").parse().unwrap());
    assert!(s.token(&headers, true).is_none());
    s.sessions.get_mut(&next).unwrap().issued -= LIFETIME;
    s.expire();
    assert!(s.token(&headers, false).is_none());
    let mut attempts = Attempts::default();
    for _ in 0..5 {
        attempts.record::<()>(Err(invalid("test"))).unwrap_err();
    }
    assert!(matches!(
        attempts.check(),
        Err(AppError::LockoutCooldown { .. })
    ));
    attempts.last = Some(Instant::now() - Duration::from_secs(31));
    attempts.check().unwrap();
}

#[test]
fn authenticator_challenge_replay_recovery_and_restart() {
    let tmp = tempdir().unwrap();
    let mut s = Server::open(tmp.path(), KEY, Some(PASSWORD), false).unwrap();
    let first = signin(&mut s, "admin", PASSWORD);
    let second = signin(&mut s, "admin", PASSWORD);
    let setup = s
        .write(&first, "account/totp/start", json!({"password":PASSWORD}))
        .unwrap();
    let app = TOTP::from_url(setup["uri"].as_str().unwrap()).unwrap();
    let code = app.generate_current().unwrap();
    assert!(s
        .write(&second, "account/totp/confirm", json!({"code":code}))
        .is_err());
    let recovery = s
        .write(&first, "account/totp/confirm", json!({"code":code}))
        .unwrap();
    assert!(!s.sessions.contains_key(&second));
    let headers = HeaderMap::new();
    let (token, response) = s.credentials(&headers, "admin", PASSWORD, None).unwrap();
    assert!(token.is_none());
    let challenge = response["challenge"].as_str().unwrap().to_string();
    assert!(s
        .verify(
            &headers,
            Verify {
                challenge: challenge.clone(),
                code,
                ..Default::default()
            }
        )
        .is_err());
    let code = recovery["recovery_codes"][0].as_str().unwrap().to_string();
    s.verify(
        &headers,
        Verify {
            challenge: challenge.clone(),
            code: code.clone(),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(s
        .verify(
            &headers,
            Verify {
                challenge,
                code: code.clone(),
                ..Default::default()
            }
        )
        .is_err());
    drop(s);
    let encoded = fs::read(tmp.path().join(FILE)).unwrap();
    assert!(!String::from_utf8_lossy(&encoded).contains(setup["secret"].as_str().unwrap()));
    assert!(Server::open(tmp.path(), [88; 32], Some(PASSWORD), false).is_err());
    let mut s = Server::open(tmp.path(), KEY, None, false).unwrap();
    assert!(s
        .credentials(&headers, "admin", PASSWORD, Some(code))
        .is_err());
    assert!(s.sessions.is_empty());
    let next = recovery["recovery_codes"][1].as_str().unwrap();
    let token = s
        .credentials(&headers, "admin", PASSWORD, Some(next.into()))
        .unwrap()
        .0
        .unwrap();
    s.write(
        &token,
        "account/totp/disable",
        json!({"password":PASSWORD,"code":recovery["recovery_codes"][2]}),
    )
    .unwrap();
    signin(&mut s, "admin", PASSWORD);
}

fn init() -> Value {
    json!({"input":{"pin":PIN}})
}

#[test]
fn transfer_upload_is_session_scoped_and_never_accepts_a_server_path() {
    use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
    let tmp = tempdir().unwrap();
    let mut server = Server::open(tmp.path(), KEY, Some(PASSWORD), true).unwrap();
    let token = signin(&mut server, "admin", PASSWORD);
    let original = server.command(&token, "init_pin_security", init()).unwrap();
    let ws = original["default_workspace_id"].as_str().unwrap();
    let file = tmp.path().join("export.cnote-transfer");
    let code = server.core(&token, true).unwrap().export_transfer(ws, &file).unwrap();
    let request = json!({"input":{"code":code, "bytes_base64":BASE64.encode(fs::read(&file).unwrap())}});
    let second = signin(&mut server, "admin", PASSWORD);
    assert!(server.command(&second, "import_transfer", request.clone()).is_err());
    let mut wrong = request.clone();
    wrong["input"]["source_path"] = json!(file);
    assert!(server.command(&token, "import_transfer", wrong).is_err());
    assert!(server.command(&token, "restore_vault_backup", json!({"backupPath":file})).is_err());
    let response = server.command(&token, "import_transfer", request).unwrap();
    assert_ne!(response["workspace_id"], ws);
    assert!(response.get("local_path").is_none());
    assert!(server.sessions[&second].core.is_none());
    assert_eq!(server.command(&token, "list_workspaces", json!({})).unwrap().as_array().unwrap().len(), 2);
}

#[test]
fn migrate_legacy_vault_isolate_accounts_revoke_devices_and_restore() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let legacy = "aaaabbbbccccdddd111122223333444455556666";
    let core = AppCoreService::open_web(root.into(), KEY).unwrap();
    // Produce legacy data through the original service, outside the public RPC surface.
    let ws = core
        .init_master_security(cn_core::InitMasterSecurityInput {
            master_password: "Vault-Owner-01".into(),
            pin_code: None,
            pin_format: None,
            enable_biometric: false,
            enable_keychain: false,
            initial_workspace_name: None,
        })
        .unwrap()
        .default_workspace_id;
    rpc::dispatch(
        &core,
        "create_page",
        json!({"input":{"workspace_id":ws,"title":"Owner note","node_type":"document"}}),
    )
    .unwrap();
    drop(core);
    let mut s = Server::open(root, KEY, Some(legacy), false).unwrap();
    let a = signin(&mut s, "admin", legacy);
    assert!(s.read(&a, "admin/users").is_err());
    assert!(s.command(&a, "get_security_status", json!({})).is_err());
    s.write(
        &a,
        "account/password",
        json!({"password":legacy,"new_password":PASSWORD}),
    )
    .unwrap();
    let migration = json!({"input":{"master_password":"Vault-Owner-01","pin":PIN}});
    let migrated = s
        .command(&a, "migrate_pin_security", migration.clone())
        .unwrap();
    assert_eq!(migrated["pin_only"], true);
    assert!(s.command(&a, "migrate_pin_security", migration).is_err());
    let tree = json!({"workspaceId":ws});
    assert!(s
        .command(&a, "get_page_tree", tree.clone())
        .unwrap()
        .to_string()
        .contains("Owner note"));
    let other = signin(&mut s, "admin", PASSWORD);
    assert!(s.command(&other, "get_page_tree", tree.clone()).is_err());
    assert_eq!(s.read(&a, "devices").unwrap().as_array().unwrap().len(), 2);
    let id = s.sessions[&other].id.clone();
    s.write(&a, "devices/revoke", json!({"id":id})).unwrap();
    assert!(!s.sessions.contains_key(&other));
    let create = json!({"username":"Test","password":PASSWORD,"quota_mb":30});
    s.write(&a, "admin/users/create", create.clone()).unwrap();
    assert!(s.write(&a, "admin/users/create", create.clone()).is_err());
    let b = signin(&mut s, "test", PASSWORD);
    let user = s.user(&b).unwrap().id.clone();
    let pwd = "User-Account-32";
    assert!(s
        .write(
            &b,
            "account/password",
            json!({"password":PASSWORD,"new_password":PASSWORD})
        )
        .is_err());
    s.write(
        &b,
        "account/password",
        json!({"password":PASSWORD,"new_password":pwd}),
    )
    .unwrap();
    assert!(s.write(&b, "admin/users/create", create).is_err());
    assert!(s.read(&b, "admin/backups").is_err());
    assert!(s
        .write(&b, "devices/revoke", json!({"id":s.sessions[&a].id}))
        .is_err());
    s.command(&b, "init_pin_security", init()).unwrap();
    assert!(s.command(&b, "get_page_tree", tree.clone()).is_err());
    assert!(s.command(&a, "get_page_tree", tree).is_ok());
    assert!(s
        .write(
            &b,
            "account/rename",
            json!({"password":pwd,"username":"../admin"})
        )
        .is_err());
    s.write(
        &b,
        "account/rename",
        json!({"password":pwd,"username":"青山"}),
    )
    .unwrap();
    assert_eq!(s.user(&b).unwrap().id, user);
    s.write(&a, "admin/users/update", json!({"id":user,"quota_mb":1}))
        .unwrap();
    assert!(s
        .command(
            &b,
            "ingest_attachment_bytes",
            json!({"input":{"bytes_base64":"a".repeat(2_000_000)}})
        )
        .unwrap_err()
        .to_string()
        .contains("配额"));
    let snapshot = s.backups.create().unwrap().backups.remove(0);
    s.write(&a, "admin/users/update", json!({"id":user,"disabled":true}))
        .unwrap();
    assert!(!s.sessions.contains_key(&b));
    assert!(s.credentials(&HeaderMap::new(), "青山", pwd, None).is_err());
    let dest = tempdir().unwrap();
    crate::backup::restore(
        &root.join("backups-web").join(snapshot.name),
        dest.path(),
        KEY,
    )
    .unwrap();
    drop(s);
    tmp.close().unwrap();
    let mut restored = Server::open(dest.path(), KEY, None, false).unwrap();
    let login = signin(&mut restored, "青山", pwd);
    restored
        .command(&login, "unlock_with_pin", json!({"pin":PIN}))
        .unwrap();
    assert_eq!(restored.user(&login).unwrap().id, user);
    let admin = signin(&mut restored, "admin", PASSWORD);
    restored
        .command(&admin, "unlock_with_pin", json!({"pin":PIN}))
        .unwrap();
    assert!(restored
        .command(&admin, "get_page_tree", json!({"workspaceId":ws}))
        .unwrap()
        .to_string()
        .contains("Owner note"));
}

#[tokio::test]
async fn http_session_guard_and_backup_download() {
    use axum::{
        body::{to_bytes, Body},
        http::Request,
    };
    use tower::ServiceExt;
    let tmp = tempdir().unwrap();
    let mut server = Server::open(tmp.path(), KEY, Some(PASSWORD), false).unwrap();
    let token = signin(&mut server, "admin", PASSWORD);
    server.command(&token, "init_pin_security", init()).unwrap();
    server.command(&token, "lock_client", json!({"deep":true})).unwrap();
    let id = server.sessions[&token].id.clone();
    let router = crate::http::router(Arc::new(Mutex::new(server)), tmp.path().join("public"));
    let request = |method: &str, path: &str, session: &str, body: &str| {
        Request::builder()
            .method(method)
            .uri(path)
            .header(COOKIE, format!("cn_session={token}"))
            .header("X-CloudNotes", "1")
            .header("X-CloudNotes-Session", session)
            .header("Content-Type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    };
    for (method, path) in [
        ("GET", "/api/admin/users"),
        ("POST", "/api/account/email/start"),
        ("POST", "/api/admin/backups/create"),
    ] {
        let response = router
            .clone()
            .oneshot(request(method, path, &id, "{}"))
            .await
            .unwrap();
        assert_eq!(response.status(), 423, "{method} {path}");
    }
    let unlock = request(
        "POST",
        "/api/rpc/unlock_with_pin",
        &id,
        &json!({"pin":PIN}).to_string(),
    );
    assert_eq!(router.clone().oneshot(unlock).await.unwrap().status(), 200);
    for (method, path, session, expected) in [
        ("GET", "/api/session", "", 200),
        ("GET", "/api/admin/users", "wrong", 401),
        ("GET", "/api/admin/users", &id, 200),
        ("GET", "/api/admin/devices", &id, 200),
        ("GET", "/api/devices", &id, 200),
        ("POST", "/api/rpc/get_security_status", "wrong", 401),
        ("POST", "/api/rpc/get_security_status", &id, 200),
        ("POST", "/api/admin/backups/create", "wrong", 401),
    ] {
        let response = router
            .clone()
            .oneshot(request(method, path, session, "{}"))
            .await
            .unwrap();
        assert_eq!(response.status(), expected, "{method} {path}");
    }
    let response = router
        .clone()
        .oneshot(request("POST", "/api/admin/backups/create", &id, "{}"))
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let body = to_bytes(response.into_body(), 65536).await.unwrap();
    let status: Value = serde_json::from_slice(&body).unwrap();
    let path = format!(
        "/api/admin/backups/download/{}",
        status["backups"][0]["name"].as_str().unwrap()
    );
    let response = router
        .clone()
        .oneshot(request("GET", &path, "", ""))
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(
        response.headers()["content-type"],
        "application/octet-stream"
    );
    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    assert_eq!(
        bytes.len() as u64,
        status["backups"][0]["size"].as_u64().unwrap()
    );
    let logout = router
        .clone()
        .oneshot(request("POST", "/api/logout", &id, "{}"))
        .await
        .unwrap();
    assert_eq!(logout.status(), 200);
    assert_eq!(
        router
            .oneshot(request("GET", &path, "", ""))
            .await
            .unwrap()
            .status(),
        401
    );
}

#[tokio::test]
async fn personal_mcp_is_scoped_read_only_and_revocable() {
    use axum::{
        body::{to_bytes, Body},
        http::Request,
    };
    use tower::ServiceExt;
    let tmp = tempdir().unwrap();
    let mut s = Server::open(tmp.path(), KEY, Some(PASSWORD), false).unwrap();
    let owner = signin(&mut s, "admin", PASSWORD);
    let private =
        s.command(&owner, "init_pin_security", init()).unwrap()["default_workspace_id"].clone();
    let account = json!({"username":"river","password":PASSWORD,"quota_mb":128});
    s.write(&owner, "admin/users/create", account).unwrap();
    let user = signin(&mut s, "river", PASSWORD);
    let change = json!({"password":PASSWORD,"new_password":"River-Account-53"});
    s.write(&user, "account/password", change).unwrap();
    assert!(s.read(&user, "admin/devices").is_err());
    assert!(s.write(&user, "admin/backups/create", json!({})).is_err());
    let ws =
        s.command(&user, "init_pin_security", init()).unwrap()["default_workspace_id"].clone();
    assert!(s
        .write(&user, "account/mcp/enable", json!({"workspace_id":private}))
        .is_err());
    let input = json!({"workspace_id":ws});
    let bearer = s.write(&user, "account/mcp/enable", input.clone()).unwrap()["token"]
        .as_str()
        .unwrap()
        .to_owned();
    let status = s.read(&user, "account/mcp").unwrap();
    assert_eq!(status["active"], true);
    assert!(status.get("token").is_none());
    assert_eq!(s.read(&owner, "account/mcp").unwrap()["active"], false);
    let original_idle = s.sessions[&user].active;
    let state = Arc::new(Mutex::new(s));
    let router = crate::http::router(state.clone(), tmp.path().join("public"));
    let call = |args: Value| json!({"jsonrpc":"2.0","method":"tools/call","id":1,"params":args});
    let list = call(json!({"name":"list_pages","arguments":{}}));
    let post = |key: &str, body: Value, browser: bool| {
        let mut req = Request::builder()
            .method("POST")
            .uri("/mcp")
            .header("Authorization", format!("Bearer {key}"))
            .header("Content-Type", "application/json");
        if browser {
            req = req.header("Origin", "https://example.org");
        }
        router
            .clone()
            .oneshot(req.body(Body::from(body.to_string())).unwrap())
    };
    let parse = |response: axum::response::Response| async move {
        assert_eq!(response.status(), 200);
        serde_json::from_slice::<Value>(&to_bytes(response.into_body(), 1 << 20).await.unwrap())
            .unwrap()
    };
    assert_eq!(
        post(&bearer, list.clone(), true).await.unwrap().status(),
        403
    );
    assert_eq!(
        post(&user, list.clone(), false).await.unwrap().status(),
        401
    );
    let pages = parse(post(&bearer, list.clone(), false).await.unwrap()).await;
    let data: Value =
        serde_json::from_str(pages["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    let read = call(json!({"name":"read_page","arguments":{"page_id":data[0]["page_id"]}}));
    assert!(parse(post(&bearer, read, false).await.unwrap())
        .await
        .get("result")
        .is_some());
    for params in [
        json!({"name":"list_pages","arguments":{"workspace_id":private}}),
        json!({"name":"create_page","arguments":{}}),
        json!({"name":"read_page","arguments":{"page_id":"unknown"}}),
    ] {
        assert!(parse(post(&bearer, call(params), false).await.unwrap())
            .await
            .get("error")
            .is_some());
    }
    let mut s = state.lock().await;
    assert_eq!(s.sessions[&user].active, original_idle);
    let next = s.write(&user, "account/mcp/enable", input.clone()).unwrap()["token"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(s.mcp(&bearer, list.clone()).status(), 401);
    s.write(&user, "account/mcp/revoke", json!({})).unwrap();
    assert_eq!(s.mcp(&next, list.clone()).status(), 401);
    let key = s.write(&user, "account/mcp/enable", input.clone()).unwrap()["token"]
        .as_str()
        .unwrap()
        .to_owned();
    s.command(&user, "lock_client", json!({"deep":true}))
        .unwrap();
    assert!(parse(s.mcp(&key, list.clone()))
        .await
        .get("result")
        .is_some());
    assert!(s.write(&user, "account/mcp/enable", input).is_err());
    s.write(&user, "account/mcp/revoke", json!({})).unwrap();
    assert_eq!(s.mcp(&key, list).status(), 401);
}
