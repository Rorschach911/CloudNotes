use super::super::Login;
use super::*;
use cn_core::{LockState, PinFormat, SecurityPolicy, SecurityStatus, WorkspaceSummary};
use cn_security::MemoryKeyringStore;
use tempfile::tempdir;

const ADDRESS: &str = "https://notes.example.org";
const PIN: &str = "349761";

fn fixture() -> (Login, Access) {
    let login = Login {
        id: "test-session".into(),
        token: Zeroizing::new("9a".repeat(32)),
    };
    let workspace = WorkspaceSummary {
        id: "ws".into(),
        name: "secret-workspace-name".into(),
        icon: "".into(),
        accent_color: "".into(),
        local_path: String::new(),
        key_mode: KeyMode::SharedMaster,
        is_locked: false,
        is_encrypted: true,
        sync_provider: Default::default(),
        sync_state: Default::default(),
        disk_usage_bytes: 0,
        created_at: 1,
        updated_at: 2,
    };
    let mut private = workspace.clone();
    private.id = "independent".into();
    private.key_mode = KeyMode::IndependentPassword;
    let access = Access {
        factor: [54; 32],
        user: json!({"id":"private_account","session_id":login.id}),
        security: SecurityStatus {
            pin_only: true,
            initialized: true,
            lock_state: LockState::Unlocked,
            pin_enabled: true,
            pin_format: PinFormat::Digits6,
            biometric_available: false,
            lockout_until: None,
            failed_pin_attempts: 0,
            pin_disabled_require_master: false,
            active_workspace_id: Some("ws".into()),
            policy: SecurityPolicy::default(),
        },
        workspaces: vec![workspace, private],
        limit: Some(10),
    };
    (login, access)
}

fn mark_ready(cache: &Cache) {
    let mut vault = cache.vault.lock();
    vault.details.ready.push("ws".into());
    vault.save().unwrap();
}

#[test]
fn offline_restart_preserves_edits_and_excludes_private_spaces() {
    let root = tempdir().unwrap();
    let store = MemoryKeyringStore::new();
    let (login, access) = fixture();
    let vault = Vault::online(root.path(), &store, ADDRESS, &login, &access, Some(PIN)).unwrap();
    let id = vault.id.clone();
    let cache = Cache::new(vault, true).unwrap();
    assert_eq!(cache.spaces.read().len(), 1);
    assert!(cache.ready("independent").is_err());
    let input =
        json!({"input":{"workspace_id":"ws","node_type":"document","title":"unpublished-memo"}});
    assert!(rpc::dispatch(&cache, "create_page", input.clone()).is_err());
    assert_eq!(cache.pending().unwrap(), 0);
    mark_ready(&cache);
    let page = rpc::dispatch(&cache, "create_page", input).unwrap();
    let args = json!({"workspaceId":"ws","pageId":page["id"]});
    let block = json!({"input":{"workspace_id":"ws","page_id":page["id"],
        "expected_hlcs":{"abc":null},"mutations":[{"kind":"upsert_block","id":"abc","parent_id":null,
        "order_key":"V","block_type":"paragraph","plain_text":"orchard",
        "content_json":"[]","props_json":"{}"}]}});
    rpc::dispatch(&cache, "apply_checked_block_mutations", block).unwrap();
    rpc::dispatch(&cache, "create_page_snapshot", args.clone()).unwrap();
    rpc::dispatch(
        &cache,
        "create_database",
        json!({"input":{"workspace_id":"ws","title":"inventory","is_inline":false}}),
    )
    .unwrap();
    assert!(rpc::dispatch(&cache, "purge_trash", args.clone()).is_err());
    assert!(rpc::dispatch(
        &cache,
        "get_page_tree",
        json!({"workspaceId":"independent"})
    )
    .is_err());
    let pending = cache.pending().unwrap();
    assert!(pending >= 4);
    cache.close();
    assert!(cache.check().is_err());
    assert!(rpc::dispatch(&cache, "get_page_blocks", args.clone()).is_err());
    drop(cache);

    let dir = root.path().join(&id);
    for file in ["profile.enc", "space-ws/vault.db"] {
        let raw = std::fs::read(dir.join(file)).unwrap();
        let bytes = String::from_utf8_lossy(&raw);
        for secret in [
            "SQLite format",
            "private_account",
            "secret-workspace-name",
            "unpublished-memo",
            "orchard",
            login.token.as_str(),
        ] {
            assert!(!bytes.contains(secret));
        }
    }
    let vault = Vault::unlock(root.path(), &store, id.clone(), PIN).unwrap();
    assert_eq!(vault.login().unwrap().token, login.token);
    let cache = Cache::new(vault, false).unwrap();
    assert_eq!(cache.pending().unwrap(), pending);
    assert_eq!(
        rpc::dispatch(&cache, "get_page_blocks", args.clone()).unwrap()["blocks"][0]["plain_text"],
        "orchard"
    );
    let hits = rpc::dispatch(
        &cache,
        "search_workspace",
        json!({"query":{"query":"orchard","scope":"all"}}),
    )
    .unwrap();
    assert_eq!(hits[0]["page_id"], page["id"]);
    assert_eq!(
        rpc::dispatch(&cache, "list_databases", args.clone()).unwrap()[0]["title"],
        "inventory"
    );
    rpc::dispatch(&cache, "trash_page", args.clone()).unwrap();
    assert_eq!(
        rpc::dispatch(&cache, "list_trash", args.clone()).unwrap()[0]["id"],
        page["id"]
    );
    rpc::dispatch(&cache, "restore_page", args).unwrap();
    cache.close();
    drop(cache);
    let (mut login, mut next) = fixture();
    login.id = "fresh-session".into();
    next.user["session_id"] = json!(login.id);
    let vault = Vault::online(root.path(), &store, ADDRESS, &login, &next, None).unwrap();
    assert_eq!(vault.id, id);
    assert!(vault.has_pin());
    assert!(Cache::new(vault, true).unwrap().pending().unwrap() > pending);
}

#[test]
fn offline_envelopes_bind_account_origin_and_device_and_throttle_restarts() {
    let directory = tempdir().unwrap();
    let root = directory.path();
    let store = MemoryKeyringStore::new();
    let (login, access) = fixture();
    let vault = Vault::online(root, &store, ADDRESS, &login, &access, None).unwrap();
    let id = vault.id.clone();
    assert_ne!(id, vault::cache_id(&[2; 32], ADDRESS));
    assert_ne!(
        id,
        vault::cache_id(&access.factor, "https://other.example.org")
    );
    assert!(!allowed("http://192.168.1.3"));
    assert!(allowed("https://192.168.1.3"));
    assert!(allowed("http://[::1]:8080"));
    assert!(Vault::unlock(root, &store, id.clone(), PIN).is_err());
    assert!(Vault::unlock(root, &store, "../outside".into(), PIN).is_err());
    let mut vault = Vault::online(root, &store, ADDRESS, &login, &access, None).unwrap();
    vault.configure_pin(PIN).unwrap();
    assert_eq!(
        vault::list(root, &store).unwrap(),
        json!([{"id":id,"address":ADDRESS,"pin":true,"biometric":false}])
    );
    // 验证离线缓存生物认证封装、解锁与指纹变更检测
    vault
        .configure_biometric(&store, true, Some("domain-v1"))
        .unwrap();
    assert_eq!(
        vault::list(root, &store).unwrap(),
        json!([{"id":id,"address":ADDRESS,"pin":true,"biometric":true}])
    );
    drop(vault);
    let reopened = Vault::unlock_biometric(root, &store, id.clone(), Some("domain-v1")).unwrap();
    assert!(reopened.has_biometric());
    drop(reopened);
    // 系统指纹/面容记录变更后自动作废离线生物认证绑定
    assert!(Vault::unlock_biometric(root, &store, id.clone(), Some("domain-v2")).is_err());
    assert_eq!(
        vault::list(root, &store).unwrap(),
        json!([{"id":id,"address":ADDRESS,"pin":true,"biometric":false}])
    );
    assert!(Vault::unlock(root, &MemoryKeyringStore::new(), id.clone(), PIN).is_err());
    for _ in 0..4 {
        assert!(matches!(
            Vault::unlock(root, &store, id.clone(), "201992"),
            Err(AppError::InvalidCredentials { .. })
        ));
    }
    assert!(matches!(
        Vault::unlock(root, &store, id.clone(), "201992"),
        Err(AppError::LockoutCooldown { .. })
    ));
    assert!(matches!(
        Vault::unlock(root, &store, id.clone(), PIN),
        Err(AppError::LockoutCooldown { .. })
    ));
    let vault = Vault::online(root, &store, ADDRESS, &login, &access, None).unwrap();
    let path = vault.dir.join("profile.enc");
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[15] ^= 1;
    std::fs::write(&path, bytes).unwrap();
    assert!(Vault::unlock(root, &store, id.clone(), PIN).is_err());
    assert!(Vault::online(root, &store, ADDRESS, &login, &access, None).is_err());
    vault.erase(&store).unwrap();
    assert!(!path.exists());
    assert!(vault::list(root, &store)
        .unwrap()
        .as_array()
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn loopback_retry_after_lost_reply_and_logout_guard() {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    let dir = tempdir().unwrap();
    let store = MemoryKeyringStore::new();
    let (login, access) = fixture();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let server = Arc::new(VaultDb::open(dir.path().join("origin.db"), "ws", &[15; 32]).unwrap());
    let remote = server.clone();
    let worker = tokio::spawn(async move {
        let clock = HlcClock::new("host");
        for step in 0..5 {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut reader = BufReader::new(&mut socket);
            let mut headers = String::new();
            while !headers.ends_with("\r\n\r\n") {
                assert_ne!(reader.read_line(&mut headers).await.unwrap(), 0);
            }
            let headers = headers.to_lowercase();
            assert!(headers.contains("cookie: cn_session="));
            assert!(headers.contains("x-cloudnotes-session: test-session"));
            let size: usize = headers
                .lines()
                .find_map(|x| x.strip_prefix("content-length: "))
                .unwrap()
                .parse()
                .unwrap();
            let mut body = vec![0; size];
            reader.read_exact(&mut body).await.unwrap();
            let mut args: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(args["workspaceId"], "ws");
            let request = args["request"].take();
            let reply = if headers.starts_with("post /api/rpc/offline_sync ") {
                let request = serde_json::from_value(request).unwrap();
                json!(remote.replica_exchange(&request, &clock).unwrap())
            } else {
                assert!(headers.starts_with("post /api/rpc/offline_history "));
                let request = serde_json::from_value(request).unwrap();
                json!(remote.history_exchange(&request).unwrap())
            };
            if step == 2 {
                continue;
            }
            let body = reply.to_string();
            let message=format!("HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",body.len());
            socket.write_all(message.as_bytes()).await.unwrap();
        }
    });
    let root = dir.path().join("client");
    let vault = Vault::online(&root, &store, &address, &login, &access, None).unwrap();
    let cache = Cache::new(vault, true).unwrap();
    let endpoint = Endpoint {
        client: Endpoint::client(true, reqwest::Client::builder(), None).unwrap(),
        origin: address,
        session: Mutex::new(Some(login)),
        cache: Mutex::new(Some(cache.clone())),
        generation: Default::default(),
        sealed: Default::default(),
    };
    let mut changed = vec![];
    assert!(!cache.exchange(&endpoint, &mut changed).await.unwrap());
    assert_eq!(changed, ["ws"]);
    rpc::dispatch(
        &cache,
        "create_page",
        json!({"input":{
            "workspace_id":"ws","title":"pending until acknowledged","node_type":"document"
        }}),
    )
    .unwrap();
    assert!(cache.exchange(&endpoint, &mut changed).await.is_err());
    assert!(cache.pending().unwrap() > 0);
    assert!(forget(&endpoint, &cache, &store).is_err());
    assert!(cache.ready("ws").is_ok());
    assert!(!cache.exchange(&endpoint, &mut changed).await.unwrap());
    worker.await.unwrap();
    assert_eq!(server.get_page_tree().unwrap().len(), 1);
    assert_eq!(cache.pending().unwrap(), 0);
    forget(&endpoint, &cache, &store).unwrap();
    assert!(!root.join(&cache.id).exists());
    assert!(cache.ready("ws").is_err());
    assert!(endpoint
        .request("account/offline", None, Some(&cache.session))
        .await
        .is_err());
}

#[test]
fn offline_lock_does_not_leak_private_titles_or_extend_idle_from_status_reads() {
    let dir = tempdir().unwrap();
    let store = MemoryKeyringStore::new();
    let (login, mut access) = fixture();
    access.workspaces[1].name = "classified".to_owned();
    let vault = Vault::online(dir.path(), &store, ADDRESS, &login, &access, Some(PIN)).unwrap();
    let cache = Cache::new(
        Vault::unlock(dir.path(), &store, vault.id.clone(), PIN).unwrap(),
        false,
    )
    .unwrap();
    let status = cache.status(&[], false, None).unwrap();
    assert!(!status.to_string().contains("classified"));
    assert!(status["workspaces"][1]["is_locked"].as_bool().unwrap());
    let idle = access.security.policy.auto_lock_idle_secs;
    *cache.last_input.lock() = Instant::now() - Duration::from_secs(idle + 31);
    cache.activity(Some("wrong-session"));
    assert_eq!(cache.status(&[], false, None).unwrap_err(), LOCKED);
    cache.activity(Some(&login.id));
    assert!(cache.check().is_err());
}
