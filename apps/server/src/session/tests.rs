use super::*;
use crate::accounts::FILE;
use std::fs;
use tempfile::tempdir;
use totp_rs::TOTP;

const PASSWORD: &str = "Example-Pass-42";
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
                code
            }
        )
        .is_err());
    let code = recovery["recovery_codes"][0].as_str().unwrap().to_string();
    s.verify(
        &headers,
        Verify {
            challenge: challenge.clone(),
            code: code.clone(),
        },
    )
    .unwrap();
    assert!(s
        .verify(
            &headers,
            Verify {
                challenge,
                code: code.clone()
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
    json!({"input":{"master_password":"Vault-Owner-01","enable_biometric":false,"enable_keychain":false}})
}

#[test]
fn migrate_legacy_vault_isolate_accounts_revoke_devices_and_restore() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let legacy = "aaaabbbbccccdddd111122223333444455556666";
    let core = AppCoreService::open_web(root.into(), KEY).unwrap();
    let ws = rpc::dispatch(&core, "init_master_security", init()).unwrap()["default_workspace_id"]
        .clone();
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
    s.command(
        &a,
        "unlock_with_password",
        json!({"masterPassword":"Vault-Owner-01"}),
    )
    .unwrap();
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
    s.command(&b, "init_master_security", init()).unwrap();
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
        .command(
            &login,
            "unlock_with_password",
            json!({"masterPassword":"Vault-Owner-01"}),
        )
        .unwrap();
    assert_eq!(restored.user(&login).unwrap().id, user);
    let admin = signin(&mut restored, "admin", PASSWORD);
    restored
        .command(
            &admin,
            "unlock_with_password",
            json!({"masterPassword":"Vault-Owner-01"}),
        )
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
