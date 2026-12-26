use super::*;
use cn_core::PageNode;
use std::collections::HashSet;
use tools::visible;

#[test]
fn excludes_locked_or_deleted_subtrees_and_unresolvable_ancestors() {
    let node = |id: &str, parent: Option<&str>| PageNode {
        id: id.into(),
        parent_id: parent.map(String::from),
        title: id.into(),
        order_key: "a".into(),
        node_type: cn_core::NodeType::Document,
        icon: None,
        is_favorite: false,
        is_template: false,
        is_node_locked: id == "lock",
        is_deleted: id == "trash",
        deleted_at: None,
        updated_at: 0,
    };
    let tree = [
        node("open", None),
        node("ok", Some("open")),
        node("lock", None),
        node("locked_child", Some("lock")),
        node("trash", None),
        node("trashed_child", Some("trash")),
        node("orphan", Some("bad")),
        node("a", Some("b")),
        node("b", Some("a")),
    ];
    assert_eq!(visible(&tree), HashSet::from(["open", "ok"]));
}

const KEY: [u8; 32] = [21; 32];
const PASSWORD: &str = "Personal-Mcp-123";

fn signin(s: &mut Server, name: &str) -> String {
    s.credentials(&HeaderMap::new(), name, PASSWORD, None)
        .unwrap()
        .0
        .unwrap()
}

fn workspace(s: &mut Server, token: &str) -> String {
    let init = json!({"input":{"master_password":"Vault-test-personal1",
        "enable_biometric":false,"enable_keychain":false}});
    s.command(token, "init_master_security", init).unwrap()["default_workspace_id"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn issue(s: &mut Server, session: &str, ws: &str, scopes: &[&str]) -> String {
    let value = s
        .write(
            session,
            "account/mcp/enable",
            json!({"workspace_id":ws, "permissions":scopes, "ttl_minutes": MAX_MINUTES}),
        )
        .unwrap();
    let status = s.read(session, "account/mcp").unwrap();
    assert_eq!(status["active"], true);
    assert_eq!(status["available"], true);
    assert_eq!(status["ttl_minutes"], 525600);
    assert_eq!(status["permissions"], json!(scopes));
    assert!(status.get("token").is_none());
    value["token"].as_str().unwrap().to_owned()
}

fn rpc_request(method: &str, params: Value) -> Value {
    json!({"jsonrpc":"2.0","id":1,"method":method,"params":params})
}

async fn response(s: &mut Server, bearer: &str, request: Value) -> Value {
    let r = s.mcp(bearer, request);
    assert_eq!(r.status(), 200);
    serde_json::from_slice(&axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap()).unwrap()
}

async fn call(s: &mut Server, bearer: &str, tool: &str, args: Value) -> Result<Value, Value> {
    let r = response(
        s,
        bearer,
        rpc_request("tools/call", json!({"name":tool,"arguments":args})),
    )
    .await;
    if r.get("error").is_some() {
        return Err(r["error"].clone());
    }
    Ok(serde_json::from_str(r["result"]["content"][0]["text"].as_str().unwrap()).unwrap())
}

#[test]
fn custom_grants_reject_out_of_range_or_ambiguous_permissions() {
    let parse = |minutes: Value, permissions: Value| {
        RequestGrant::parse(
            json!({"workspace_id":"w","ttl_minutes":minutes,"permissions":permissions}),
        )
    };
    let old = RequestGrant::parse(json!({"workspace_id":"w"})).unwrap();
    assert_eq!(old.ttl_minutes, 30);
    assert_eq!(old.permissions, vec![Permission::Read]);
    for minutes in [
        json!(0),
        json!(525601),
        json!(-1),
        json!(2.5),
        json!("60"),
        Value::Null,
    ] {
        assert!(parse(minutes, json!(["read"])).is_err());
    }
    for scopes in [
        json!([]),
        json!(["admin"]),
        json!(["write", "write"]),
        json!(["read", "system"]),
        json!("read"),
        Value::Null,
    ] {
        assert!(parse(json!(60), scopes).is_err());
    }
    assert!(RequestGrant::parse(json!({"workspace_id":"w","user_id":OWNER})).is_err());
    for minutes in [1, 97, 525600] {
        for scopes in [
            json!(["write"]),
            json!(["export"]),
            json!(["read", "write", "export"]),
        ] {
            assert_eq!(parse(json!(minutes), scopes).unwrap().ttl_minutes, minutes);
        }
    }
}

#[tokio::test]
async fn server_grant_outlives_all_clients_and_restart_until_revoked() {
    let tmp = tempfile::tempdir().unwrap();
    let mut s = Server::open(tmp.path(), KEY, Some(PASSWORD), false).unwrap();
    let owner = signin(&mut s, "admin");
    let ws = workspace(&mut s, &owner);
    let bearer = issue(&mut s, &owner, &ws, &["read", "write", "export"]);
    let stored = fs::read(tmp.path().join(FILE)).unwrap();
    for private in [bearer.as_bytes(), ws.as_bytes()] {
        assert!(!stored.windows(private.len()).any(|w| w == private));
    }
    let grant = &s.grants.by_user[OWNER];
    let db = grant.open_db(OWNER, &bearer, &s.accounts, false).unwrap();
    assert_eq!(db.workspace_id(), ws);
    assert!(db.set_kv("readonly", "1", &s.grants.clock).is_err());
    drop(db);
    assert!(grant
        .open_db(OWNER, &hex::encode(grant.digest), &s.accounts, false)
        .is_err());
    let mut changed = grant.clone();
    changed.permissions.pop();
    assert!(changed.open_db(OWNER, &bearer, &s.accounts, false).is_err());
    s.logout(&owner);
    assert!(s.sessions.is_empty());
    let created = call(
        &mut s,
        &bearer,
        "create_page",
        json!({"title":"Offline note"}),
    )
    .await
    .unwrap();
    let id = created["page_id"].as_str().unwrap();
    drop(s);

    let mut s = Server::open(tmp.path(), KEY, None, false).unwrap();
    assert!(s.sessions.is_empty());
    call(
        &mut s,
        &bearer,
        "append_text",
        json!({"page_id":id,"text":"Plain text after restart"}),
    )
    .await
    .unwrap();
    for name in ["read_page", "export_page"] {
        let v = call(&mut s, &bearer, name, json!({"page_id":id}))
            .await
            .unwrap();
        assert!(v.to_string().contains("Plain text after restart"));
    }
    assert!(s.sessions.is_empty());
    let owner = signin(&mut s, "admin");
    assert!(s.sessions[&owner].core.is_none());
    s.write(&owner, "account/mcp/revoke", json!({})).unwrap();
    drop(s);
    let mut s = Server::open(tmp.path(), KEY, None, false).unwrap();
    assert_eq!(
        s.mcp(&bearer, rpc_request("tools/list", json!({})))
            .status(),
        401
    );
}

#[tokio::test]
async fn personal_mcp_restricts_each_permission_and_rejects_system_tools() {
    let tmp = tempfile::tempdir().unwrap();
    let mut s = Server::open(tmp.path(), KEY, Some(PASSWORD), false).unwrap();
    let owner = signin(&mut s, "admin");
    let ws = workspace(&mut s, &owner);
    let write = issue(&mut s, &owner, &ws, &["write"]);
    let list = rpc_request("tools/list", json!({}));
    let discovery = response(&mut s, &write, list.clone()).await;
    assert_eq!(discovery["result"]["tools"].as_array().unwrap().len(), 2);
    let created = call(&mut s, &write, "create_page", json!({"title":"Draft"}))
        .await
        .unwrap();
    let page = json!({"page_id":created["page_id"]});
    for name in ["list_pages", "search_notes", "read_page", "export_page"] {
        assert!(call(&mut s, &write, name, page.clone()).await.is_err());
    }
    let export = issue(&mut s, &owner, &ws, &["export"]);
    assert_eq!(s.mcp(&write, list.clone()).status(), 401);
    assert!(call(&mut s, &export, "export_page", page.clone())
        .await
        .is_ok());
    assert!(call(&mut s, &export, "read_page", page.clone())
        .await
        .is_err());
    assert!(
        call(&mut s, &export, "create_page", json!({"title":"Denied"}))
            .await
            .is_err()
    );
    let all = issue(&mut s, &owner, &ws, &["read", "write", "export"]);
    for name in [
        "exec",
        "shell",
        "system",
        "run_command",
        "delete_page",
        "admin/users",
        "read_file",
        "fetch_url",
    ] {
        assert!(call(&mut s, &all, name, json!({})).await.is_err());
    }
    for args in [
        json!({"page_id":created["page_id"],"path":"notes.md"}),
        json!({"page_id":created["page_id"],"command":"dummy"}),
    ] {
        assert!(call(&mut s, &all, "export_page", args).await.is_err());
    }
    assert_eq!(
        response(&mut s, &all, rpc_request("system/exec", json!({}))).await["error"]["code"],
        -32601
    );
    s.grants.by_user.get_mut(OWNER).unwrap().expires_at = now_ms();
    assert_eq!(s.mcp(&all, list.clone()).status(), 401);
    assert_eq!(s.read(&owner, "account/mcp").unwrap()["active"], false);
    let read = issue(&mut s, &owner, &ws, &["read"]);
    s.write(
        &owner,
        "account/password",
        json!({"password":PASSWORD,"new_password":"Other-Account-123"}),
    )
    .unwrap();
    assert_eq!(s.mcp(&read, list).status(), 401);
}

#[tokio::test]
async fn even_an_owner_grant_cannot_cross_accounts_or_select_a_different_workspace() {
    let tmp = tempfile::tempdir().unwrap();
    let mut s = Server::open(tmp.path(), KEY, Some(PASSWORD), false).unwrap();
    let owner = signin(&mut s, "admin");
    let owner_ws = workspace(&mut s, &owner);
    let scopes = ["read", "write", "export"];
    let a = issue(&mut s, &owner, &owner_ws, &scopes);
    s.write(
        &owner,
        "admin/users/create",
        json!({"username":"river","password":PASSWORD,"quota_mb":128}),
    )
    .unwrap();
    let other = signin(&mut s, "river");
    s.write(
        &other,
        "account/password",
        json!({"password":PASSWORD,"new_password":"River-Account-53"}),
    )
    .unwrap();
    let id = s.user(&other).unwrap().id.clone();
    let other_ws = workspace(&mut s, &other);
    let b = issue(&mut s, &other, &other_ws, &scopes);
    assert!(s
        .write(
            &owner,
            "account/mcp/enable",
            json!({"workspace_id":other_ws})
        )
        .is_err());
    assert!(s.accounts.mcp_database(OWNER, &other_ws).is_err());
    assert!(s.accounts.mcp_database(&id, &owner_ws).is_err());
    assert!(s.accounts.mcp_database(&id, "../").is_err());
    let first = call(&mut s, &a, "create_page", json!({"title":"Owner only"}))
        .await
        .unwrap();
    let second = call(&mut s, &b, "create_page", json!({"title":"River only"}))
        .await
        .unwrap();
    for (key, other_page, foreign_ws, foreign_user, hidden) in [
        (&a, &second, &other_ws, id.as_str(), "River only"),
        (&b, &first, &owner_ws, OWNER, "Owner only"),
    ] {
        let visible = call(&mut s, key, "list_pages", json!({}))
            .await
            .unwrap()
            .to_string();
        assert!(!visible.contains(hidden));
        let page_id = other_page["page_id"].as_str().unwrap();
        for name in ["read_page", "export_page"] {
            assert!(call(&mut s, key, name, json!({"page_id":page_id}))
                .await
                .is_err());
        }
        assert!(call(
            &mut s,
            key,
            "append_text",
            json!({"page_id":page_id,"text":"Denied"})
        )
        .await
        .is_err());
        assert!(call(
            &mut s,
            key,
            "create_page",
            json!({"workspace_id":foreign_ws,"title":"Denied"})
        )
        .await
        .is_err());
        assert!(
            call(&mut s, key, "list_pages", json!({"user_id":foreign_user}))
                .await
                .is_err()
        );
    }
    s.write(
        &owner,
        "admin/users/update",
        json!({"id":id,"disabled":true}),
    )
    .unwrap();
    s.write(
        &owner,
        "admin/users/update",
        json!({"id":id,"disabled":false}),
    )
    .unwrap();
    assert_eq!(
        s.mcp(&b, rpc_request("tools/list", json!({}))).status(),
        401
    );
    assert!(call(&mut s, &a, "list_pages", json!({})).await.is_ok());
}
