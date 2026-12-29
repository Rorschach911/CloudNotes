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
fn fresh_login_opens_the_vault_but_never_reopens_locked_sessions() {
    let tmp = tempdir().unwrap();
    let mut s = Server::open(tmp.path(), KEY, Some(PASSWORD), true).unwrap();
    let original = signin(&mut s, "admin", PASSWORD);
    s.command(&original, "init_pin_security", init()).unwrap();
    // Simulate an existing installation without an account login wrapper.
    let mut owner = s.user(&original).unwrap().clone();
    owner.login_envelope = None;
    s.accounts.save(owner).unwrap();
    let old = signin(&mut s, "admin", PASSWORD);
    assert!(s.require_unlocked(&old).is_err());
    s.command(&old, "unlock_with_pin", json!({"pin": PIN}))
        .unwrap();
    drop(s);

    let mut s = Server::open(tmp.path(), KEY, None, true).unwrap();
    let first = signin(&mut s, "admin", PASSWORD);
    s.require_unlocked(&first).unwrap();
    assert!(s.command(&first, "list_workspaces", json!({})).is_ok());
    let info = s.read(&first, "session").unwrap();
    assert!(info.get("login_envelope").is_none());
    assert!(s
        .command(&first, "unlock_after_account_login", json!({}))
        .is_err());
    s.command(&first, "lock_client", json!({"deep":true}))
        .unwrap();
    let second = signin(&mut s, "admin", PASSWORD);
    s.require_unlocked(&second).unwrap();
    assert!(s.require_unlocked(&first).is_err());
    let idle = s
        .core(&second, false)
        .unwrap()
        .get_security_status()
        .policy
        .auto_lock_idle_secs;
    assert!(idle > 0);
    s.sessions.get_mut(&second).unwrap().active -= Duration::from_secs(idle + 1);
    s.expire();
    assert!(s.require_unlocked(&second).is_err());
    assert!(s.command(&second, "list_workspaces", json!({})).is_err());
    s.command(&second, "unlock_with_pin", json!({"pin": PIN}))
        .unwrap();
    s.require_unlocked(&second).unwrap();
    assert!(s.require_unlocked(&first).is_err());

    let mut user = s.user(&second).unwrap().clone();
    user.change_password("Temporary-Pass-83", true).unwrap();
    assert!(user.login_envelope.is_none());
}

#[test]
fn authenticator_only_and_two_factor_login_open_after_final_verification() {
    let tmp = tempdir().unwrap();
    let mut s = Server::open(tmp.path(), KEY, Some(PASSWORD), true).unwrap();
    let token = signin(&mut s, "admin", PASSWORD);
    s.command(&token, "init_pin_security", init()).unwrap();
    let (secret, uri) = cn_core::new_totp("admin").unwrap();
    let app = TOTP::from_url(&uri).unwrap();
    let now = now_ms() as u64 / 1000;
    let (factor, _) = Factor::bind(secret, &app.generate(now - 30)).unwrap();
    let mut user = s.user(&token).unwrap().clone();
    user.factor = Some(factor);
    s.accounts.save(user).unwrap();
    let h = HeaderMap::new();
    let (pending, step) = s.credentials(&h, "admin", PASSWORD, None).unwrap();
    assert!(pending.is_none());
    let (cookie, _) = s
        .verify(
            &h,
            Verify {
                challenge: step["challenge"].as_str().unwrap().into(),
                code: app.generate(now),
                ..Verify::default()
            },
        )
        .unwrap();
    s.require_unlocked(&cookie.unwrap()).unwrap();
    let mut user = s.user(&token).unwrap().clone();
    user.login_methods = vec!["totp".into()];
    s.accounts.save(user).unwrap();
    let (cookie, _) = s
        .credentials(&h, "admin", "", Some(app.generate(now + 30)))
        .unwrap();
    let token = cookie.unwrap();
    s.require_unlocked(&token).unwrap();
    let log = s.read(&token, "account/security").unwrap();
    assert_eq!(log["events"][0]["event"], "Authenticator 登录");
    assert_eq!(log["events"][0]["login"], true);
    assert_eq!(log["events"][1]["event"], "密码 + Authenticator 登录");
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
    server.require_unlocked(&second).unwrap();
    server.command(&second, "lock_client", json!({"deep":true})).unwrap();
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
    s.require_unlocked(&other).unwrap();
    s.command(&other, "lock_client", json!({"deep":true})).unwrap();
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

#[test]
fn history_policy_requires_admin_password_persists_and_applies_to_live_workspaces() {
    let tmp = tempdir().unwrap();
    let mut s = Server::open(tmp.path(), KEY, Some(PASSWORD), true).unwrap();
    let owner = signin(&mut s, "admin", PASSWORD);
    let ws = s.command(&owner, "init_pin_security", init()).unwrap()["default_workspace_id"]
        .as_str().unwrap().to_owned();
    let core = s.core(&owner, false).unwrap();
    let page = core.create_page(cn_core::CreatePageInput {
        workspace_id: ws.clone(), parent_id: None, after_page_id: None,
        node_type: cn_core::NodeType::Document, title: "History".into(),
        icon: None, template_id: None, is_template: None,
    }).unwrap();
    for _ in 0..3 {
        core.create_page_snapshot(&ws, &page.id, None).unwrap();
    }
    let path = "admin/history";
    assert_eq!(s.read(&owner, path).unwrap()["limit"], Value::Null);
    assert!(s.write(&owner, path, json!({"limit":1,"password":"wrong"})).is_err());
    for invalid in [0, 1001] {
        assert!(s.write(&owner, path, json!({"limit":invalid,"password":PASSWORD})).is_err());
    }
    let body = json!({"limit":2,"password":PASSWORD});
    s.write(&owner, path, body.clone()).unwrap();
    assert_eq!(s.core(&owner, false).unwrap().list_page_snapshots(&ws, &page.id).unwrap().len(), 2);
    s.write(&owner, "admin/users/create", json!({"username":"Reader","password":PASSWORD,"quota_mb":0})).unwrap();
    let user = signin(&mut s, "Reader", PASSWORD);
    s.write(&user, "account/password", json!({"password":PASSWORD,"new_password":"Example-Reader-01"})).unwrap();
    assert!(s.read(&user, path).is_err());
    assert!(s.write(&user, path, json!({"limit":1,"password":"Example-Reader-01"})).is_err());
    drop(s);
    let s = Server::open(tmp.path(), KEY, None, true).unwrap();
    assert_eq!(s.backups.snapshot_limit(), Some(2));
}

#[test]
fn offline_access_requires_unlocked_account_and_does_not_extend_idle_timeout() {
    let tmp = tempdir().unwrap();
    let mut s = Server::open(tmp.path(), KEY, Some(PASSWORD), true).unwrap();
    let token = signin(&mut s, "admin", PASSWORD);
    assert!(s.read(&token, "account/offline").is_err());
    s.command(&token, "init_pin_security", init()).unwrap();
    let start = s.sessions[&token].active;
    let manifest = s.read(&token, "account/offline").unwrap();
    assert_eq!(manifest["user"]["session_id"], s.sessions[&token].id);
    assert!(manifest["user"].get("login_envelope").is_none());
    let ws = &manifest["workspaces"][0];
    assert_eq!(ws["local_path"], "");
    assert_eq!(manifest["factor"].as_array().unwrap().len(), 32);
    let history = json!({"workspaceId":ws["id"],"request":{"after":null,"upload":null}});
    s.command(&token, "offline_history", history.clone())
        .unwrap();
    assert_eq!(start, s.sessions[&token].active);
    s.command(&token, "lock_client", json!({"deep":true}))
        .unwrap();
    assert!(s.read(&token, "account/offline").is_err());
    assert!(s.command(&token, "offline_history", history).is_err());
    let next = signin(&mut s, "admin", PASSWORD);
    let other = s.read(&next, "account/offline").unwrap();
    assert_eq!(manifest["factor"], other["factor"]);
    assert_ne!(
        manifest["factor"],
        json!(*s.accounts.offline_factor("different-user").unwrap())
    );
}

#[test]
fn offline_replica_roundtrip_same_account_after_session_expiry() {
    use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
    use cn_core::{CreatePageInput, HlcClock, NodeType};
    use cn_storage::VaultDb;
    let tmp = tempdir().unwrap();
    let client = tempdir().unwrap();
    let mut server = Server::open(tmp.path(), KEY, Some(PASSWORD), true).unwrap();
    let token = signin(&mut server, "admin", PASSWORD);
    let init = server.command(&token, "init_pin_security", init()).unwrap();
    let ws = init["default_workspace_id"].as_str().unwrap();
    let local = VaultDb::open(client.path().join("vault.db"), ws, &[82; 32]).unwrap();
    let clock = HlcClock::new("local101");
    let exchange = |s: &mut Server, token: &str, repeat: bool| {
        for _ in 0..50 {
            let req = local.replica_request().unwrap();
            let args = json!({"workspaceId":ws,"request":req});
            if repeat && !req.ops.is_empty() {
                s.command(token, "offline_sync", args.clone()).unwrap();
            }
            let reply =
                serde_json::from_value(s.command(token, "offline_sync", args).unwrap()).unwrap();
            if !local.replica_accept(&req, &reply, &clock).unwrap() {
                return;
            }
        }
        panic!("initial pull did not converge");
    };
    let input = json!({"input":{"workspace_id":ws,"title":"Device tables","is_inline":false}});
    let db = server.command(&token, "create_database", input).unwrap();
    let database = &db["database"]["id"];
    let input =
        json!({"input":{"workspace_id":ws,"database_id":database,"title":"Before disconnect"}});
    server
        .command(&token, "create_database_row", input)
        .unwrap();
    let expected_table = server
        .command(
            &token,
            "get_database",
            json!({"workspaceId":ws,"databaseId":database}),
        )
        .unwrap();
    let expected = server
        .command(&token, "get_page_tree", json!({"workspaceId":ws}))
        .unwrap();
    let activity = server.sessions[&token].active;
    exchange(&mut server, &token, false);
    assert_eq!(activity, server.sessions[&token].active);
    assert_eq!(json!(local.get_page_tree().unwrap()), expected);
    assert_eq!(
        json!(local.get_database(database.as_str().unwrap()).unwrap()),
        expected_table
    );
    assert_eq!(local.count_unpushed_ops().unwrap(), 0);
    server.logout(&token);
    let page = local
        .create_page(
            &CreatePageInput {
                workspace_id: ws.into(),
                node_type: NodeType::Document,
                title: "Offline changes".into(),
                parent_id: None,
                after_page_id: None,
                template_id: None,
                icon: None,
                is_template: None,
            },
            &clock,
        )
        .unwrap();
    let sample = b"file added while offline";
    let cipher = cn_storage::CnCryptoBlobCipher::new(std::sync::Arc::new(
        cn_crypto::VaultKeys::from_dek(&[19; 32]).unwrap(),
    ));
    let file = local
        .ingest_attachment(
            client.path(),
            &cipher,
            &page.id,
            None,
            "offline.bin",
            None,
            sample,
            &clock,
        )
        .unwrap();
    let req = local.replica_request().unwrap();
    assert!(server
        .command(
            &token,
            "offline_sync",
            json!({"workspaceId":ws,"request":req})
        )
        .is_err());
    assert!(local.count_unpushed_ops().unwrap() > 0);
    let login = signin(&mut server, "admin", PASSWORD);
    let upload = json!({"input":{"workspace_id":ws,"blob_id":file.blob_id,"bytes_base64":BASE64.encode(sample)}});
    let read = json!({"input":{"workspace_id":ws,"blob_id":file.blob_id,"offset":0}});
    let activity = server.sessions[&login].active;
    server
        .command(&login, "offline_blob_upload", upload)
        .unwrap();
    assert!(server
        .command(&login, "offline_blob_read", read.clone())
        .unwrap()
        .is_null());
    exchange(&mut server, &login, true);
    let chunk = server
        .command(&login, "offline_blob_read", read.clone())
        .unwrap();
    assert_eq!(chunk["bytes_base64"], BASE64.encode(sample));
    assert_eq!(activity, server.sessions[&login].active);
    assert_eq!(local.count_unpushed_ops().unwrap(), 0);
    let args = json!({"workspaceId":ws,"pageId":page.id});
    assert_eq!(
        server
            .command(&login, "get_page_blocks", args.clone())
            .unwrap()["page"]["title"],
        "Offline changes"
    );
    server.command(&login, "trash_page", args).unwrap();
    exchange(&mut server, &login, false);
    assert!(local.get_page_meta(&page.id).unwrap().is_deleted);
    server
        .command(
            &login,
            "purge_trash",
            json!({"workspaceId":ws,"pageIds":[page.id]}),
        )
        .unwrap();
    exchange(&mut server, &login, false);
    assert!(server
        .command(&login, "offline_blob_read", read)
        .unwrap()
        .is_null());
    assert!(local.get_page_meta(&page.id).is_err());
}
