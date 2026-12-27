use super::*;
use lettre::transport::stub::AsyncStubTransport;
use tempfile::tempdir;

const KEY: [u8; 32] = [61; 32];
const ADMIN: &str = "Local-Admin-42";
const SMTP: &str = "demo-smtp-credential";

fn settings() -> Value {
    json!({
        "password": ADMIN,
        "host":"smtp.example.test", "port":587, "tls":"starttls",
        "from":"sender@example.test", "username":"test-account", "smtp_password":SMTP
    })
}

#[test]
fn save_is_encrypted_redacted_and_not_in_backups() {
    let dir = tempdir().unwrap();
    let mut s = Server::open(dir.path(), KEY, Some(ADMIN), false).unwrap();
    let previous = s.smtp_info();
    let info = s.save_smtp(&settings()).unwrap();
    assert_eq!(
        info,
        json!({
            "source":"saved", "host":"smtp.example.test", "port":587, "tls":"starttls",
            "from":"sender@example.test", "username":"test-account", "has_password":true
        })
    );
    let path = dir.path().join("smtp.enc");
    let encrypted = fs::read(&path).unwrap();
    for value in [SMTP, ADMIN, "smtp.example.test"] {
        assert!(!encrypted
            .windows(value.len())
            .any(|v| v == value.as_bytes()));
    }
    let decrypted = decrypt_aead_packed(&s.mail.smtp.key, &encrypted, DOMAIN).unwrap();
    assert!(!decrypted
        .windows(ADMIN.len())
        .any(|v| v == ADMIN.as_bytes()));
    assert!(Store::open(dir.path(), &[12; 32]).is_err());

    let name = s.backups.create().unwrap().backups.remove(0).name;
    let target = tempdir().unwrap();
    crate::backup::restore(
        &dir.path().join("backups-web").join(name),
        target.path(),
        KEY,
    )
    .unwrap();
    assert!(!target.path().join("smtp.enc").exists());
    drop(s);

    let mut reopened = Server::open(dir.path(), KEY, None, false).unwrap();
    assert_eq!(reopened.smtp_info(), info);
    assert!(reopened.mail.smtp.saved.as_ref().unwrap().smtp_password == SMTP);
    let reverted = reopened.save_smtp(&json!({"reset":true})).unwrap();
    assert!(reverted == previous);
    assert!(!path.exists());
    assert!(Store::open(dir.path(), &KEY).unwrap().saved.is_none());
}

#[test]
fn changing_smtp_identity_never_forwards_the_previous_password() {
    let dir = tempdir().unwrap();
    let mut store = Store::open(dir.path(), &KEY).unwrap();
    let mut body = settings();
    store.update(&body).unwrap();
    body.as_object_mut().unwrap().remove("smtp_password");
    body["from"] = json!("new@example.test");
    store.update(&body).unwrap();
    let snapshot = store.snapshot().unwrap();
    assert!(snapshot.smtp_password == SMTP);

    for (field, value) in [
        ("host", json!("smtp.other.test")),
        ("port", json!(465)),
        ("tls", json!("tls")),
        ("username", json!("other")),
        ("smtp_password", Value::Null),
        ("smtp_password", json!("")),
    ] {
        let mut change = body.clone();
        change[field] = value;
        assert!(store.update(&change).is_err());
        assert!(Arc::ptr_eq(&snapshot, &store.snapshot().unwrap()));
    }
    body["smtp_password"] = json!("new-credential");
    body["host"] = json!("smtp.other.test");
    body["port"] = json!(465);
    body["tls"] = json!("tls");
    store.update(&body).unwrap();
    assert!(store.snapshot().unwrap().smtp_password == "new-credential");
    assert!(Config::transport(store.snapshot()).is_ok());
    body["smtp_password"] = json!("");
    body["username"] = json!("");
    store.update(&body).unwrap();
    assert!(store.snapshot().unwrap().smtp_password.is_empty());
    for (field, value) in [
        ("host", json!("smtp://host.example.test:587")),
        ("port", json!(65536)),
        ("port", json!(0)),
        ("tls", json!("plaintext")),
        (
            "from",
            json!("user@example.test\r\nBcc: victim@example.test"),
        ),
    ] {
        let mut change = body.clone();
        change[field] = value;
        assert!(store.update(&change).is_err());
    }
}

#[tokio::test]
async fn admin_only_reauthentication_and_test_mail_using_a_stub_relay() {
    let dir = tempdir().unwrap();
    let mut s = Server::open(dir.path(), KEY, Some(ADMIN), false).unwrap();
    let h = HeaderMap::new();
    let admin = s.issue(&h, OWNER).unwrap().0.unwrap();
    let mut account = s.user(&admin).unwrap().clone();
    account.id = cn_core::new_id();
    account.username = "reader".into();
    s.accounts.save(account.clone()).unwrap();
    let reader = s.issue(&h, &account.id).unwrap().0.unwrap();
    let recipient = json!({"password":ADMIN,"to":"owner@example.test"});
    assert!(s.read(&reader, "admin/smtp").is_err());
    assert!(s.write(&reader, "admin/smtp", settings()).is_err());
    assert!(matches!(
        s.smtp_test_request(&h, &reader, &recipient),
        Err(AppError::InvalidInput(_))
    ));
    assert!(matches!(
        s.smtp_test_request(&h, &admin, &recipient),
        Err(AppError::ClientLocked { .. })
    ));
    s.command(
        &admin,
        "init_pin_security",
        json!({"input":{"pin":"682951"}}),
    )
    .unwrap();

    let mut wrong = settings();
    wrong["password"] = json!("wrong");
    assert!(s.write(&admin, "admin/smtp", wrong).is_err());
    assert!(s.mail.smtp.saved.is_none());
    let saved = s.write(&admin, "admin/smtp", settings()).unwrap();
    assert_eq!(saved, s.read(&admin, "admin/smtp").unwrap());
    assert!(s
        .smtp_test_request(
            &h,
            &admin,
            &json!({"password":"wrong","to":"owner@example.test"})
        )
        .is_err());
    assert!(s.prepare_smtp_test(&json!({"to":"invalid"})).is_err());
    let delivery = s.smtp_test_request(&h, &admin, &recipient).unwrap();
    let (_, from) = Config::transport(delivery.saved.clone()).unwrap();
    let relay = AsyncStubTransport::new_ok();
    let state = Arc::new(Mutex::new(s));
    assert_eq!(
        delivery
            .deliver_with(state.clone(), &relay, from)
            .await
            .unwrap(),
        json!({})
    );
    let messages = relay.messages().await;
    assert_eq!(messages.len(), 1);
    let (envelope, body) = &messages[0];
    assert_eq!(
        envelope.from(),
        Some(&address("sender@example.test").unwrap())
    );
    assert_eq!(envelope.to(), &[address("owner@example.test").unwrap()]);
    let s = state.lock().await;
    let events = s.read(&admin, "admin/logs").unwrap().to_string();
    for secret in [ADMIN, SMTP] {
        assert!(!events.contains(secret));
        assert!(!body.contains(secret));
    }
    assert!(s.mail.bindings.is_empty() && s.mail.resets.is_empty());
    s.user(&admin).unwrap().check(ADMIN).unwrap();
}
