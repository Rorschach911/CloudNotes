//! A private App Group inbox shared with the iOS Share and Widget extensions.
//! No paths, server RPCs or general file-system handles cross this boundary.

#[tauri::command]
pub async fn ios_share_message(
    window: tauri::WebviewWindow,
    message: String,
) -> Result<Option<String>, String> {
    #[cfg(target_os = "ios")]
    {
        use objc2_foundation::{NSFileManager, NSString};
        use tauri::Manager;
        let url = window.url().map_err(|_| "无法验证分享来源。")?;
        if window.label() != "main"
            || url.scheme() != "tauri"
            || url.host_str() != Some("localhost")
        {
            return Err("请在本机应用中打开分享。".into());
        }
        let active = window
            .state::<super::RemoteState>()
            .share_session_active()
            .unwrap_or_else(|| {
                window
                    .state::<std::sync::Arc<crate::state::AppCoreService>>()
                    .get_security_status()
                    .lock_state
                    == cn_core::LockState::Unlocked
            });
        if !active {
            return Err("请先解锁 CloudNotes。".into());
        }
        let group = NSString::from_str(&format!(
            "group.{}",
            window.app_handle().config().identifier
        ));
        let path = NSFileManager::defaultManager()
            .containerURLForSecurityApplicationGroupIdentifier(&group)
            .and_then(|url| url.path())
            .ok_or("iOS 分享权限未配置。")?;
        let inbox = std::path::PathBuf::from(path.to_string()).join("CloudNotesShare");
        tauri::async_runtime::spawn_blocking(move || queue::dispatch(&inbox, &message))
            .await
            .map_err(|_| "无法读取分享。")?
    }
    #[cfg(not(target_os = "ios"))]
    {
        let _ = (window, message);
        Ok(None)
    }
}

#[cfg(any(test, target_os = "ios"))]
mod queue {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use serde::Deserialize;
    use serde_json::json;
    use std::{fs, path::Path, time::Duration};

    const LIMIT: u64 = 8 * 1024 * 1024;
    const FAILURE: &str = "无法读取分享内容，请在解锁后重试。";
    #[derive(Deserialize)]
    struct Metadata {
        text: String,
        name: Option<String>,
        mime: Option<String>,
    }

    fn uuid(id: &str) -> bool {
        id.len() == 36
            && id.bytes().enumerate().all(|(i, b)| {
                if matches!(i, 8 | 13 | 18 | 23) {
                    b == b'-'
                } else {
                    b.is_ascii_hexdigit()
                }
            })
    }

    fn read(path: &Path, max: u64) -> Result<Vec<u8>, String> {
        let metadata = fs::symlink_metadata(path).map_err(|_| FAILURE)?;
        if !metadata.is_file() || metadata.len() > max {
            return Err("分享文件无效或过大。".into());
        }
        fs::read(path).map_err(|_| FAILURE.into())
    }

    pub fn dispatch(root: &Path, message: &str) -> Result<Option<String>, String> {
        if !root.try_exists().map_err(|_| FAILURE)? {
            return Ok(None);
        }
        if !fs::symlink_metadata(root).map_err(|_| FAILURE)?.is_dir() {
            return Err(FAILURE.into());
        }
        let quick = root.join("quick");
        if message == "done:quick" {
            fs::remove_file(quick).map_err(|_| FAILURE)?;
            return Ok(None);
        }
        let requested = if message == "watch" {
            if quick.is_file() {
                return Ok(Some(
                    json!({"id":"quick","text":"","file":false}).to_string(),
                ));
            }
            None
        } else {
            let (action, id) = message.split_once(':').ok_or(FAILURE)?;
            if !matches!(action, "read" | "done") || !uuid(id) {
                return Err(FAILURE.into());
            }
            Some((action, id))
        };
        let mut offers = vec![];
        for entry in fs::read_dir(root).map_err(|_| FAILURE)? {
            let entry = entry.map_err(|_| FAILURE)?;
            let id = entry.file_name().to_string_lossy().into_owned();
            if !uuid(&id) || !entry.file_type().map_err(|_| FAILURE)?.is_dir() {
                continue;
            }
            let time = entry
                .metadata()
                .and_then(|m| m.modified())
                .map_err(|_| FAILURE)?;
            if time
                .elapsed()
                .is_ok_and(|age| age > Duration::from_secs(86400))
            {
                fs::remove_dir_all(entry.path()).map_err(|_| FAILURE)?;
                continue;
            }
            offers.push((time, id));
        }
        offers.sort();
        let Some((_, id)) = offers.first() else {
            return if requested.is_some() {
                Err(FAILURE.into())
            } else {
                Ok(None)
            };
        };
        let dir = root.join(id);
        if let Some((action, target)) = requested {
            if target != id {
                return Err(FAILURE.into());
            }
            if action == "done" {
                fs::remove_dir_all(dir).map_err(|_| FAILURE)?;
                return Ok(None);
            }
        }
        let metadata: Metadata =
            serde_json::from_slice(&read(&dir.join("offer.json"), 512 * 1024)?)
                .map_err(|_| FAILURE)?;
        let reply = if requested.is_none() {
            json!({"id":id,"text":metadata.text,"file":metadata.name.is_some()})
        } else {
            let name = metadata.name.ok_or(FAILURE)?;
            let mime = metadata
                .mime
                .unwrap_or_else(|| "application/octet-stream".into());
            let data = STANDARD.encode(read(&dir.join("data"), LIMIT)?);
            json!({"id":id,"name":name,"mime":mime,"data":data})
        };
        Ok(Some(reply.to_string()))
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        const ID: &str = "AC1D02B9-46A4-41AA-8AFA-42B1B4FE7966";

        #[test]
        fn accepts_only_current_offer_and_defers_bytes_until_confirmed() {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path();
            let dir = root.join(ID);
            fs::create_dir(&dir).unwrap();
            fs::write(
                dir.join("offer.json"),
                br#"{"text":"photo","name":"note.png","mime":"image/png"}"#,
            )
            .unwrap();
            fs::write(dir.join("data"), b"abc").unwrap();
            let item = dispatch(root, "watch").unwrap().unwrap();
            assert!(item.contains(ID) && !item.contains("data"));
            assert!(dispatch(root, "done:../").is_err());
            assert!(dispatch(root, &format!("done:{}", ID.replace("AC1D", "FFFF"))).is_err());
            let read = dispatch(root, &format!("read:{ID}")).unwrap().unwrap();
            assert!(read.contains("YWJj"));
            fs::File::create(dir.join("data"))
                .unwrap()
                .set_len(LIMIT + 1)
                .unwrap();
            assert!(dispatch(root, &format!("read:{ID}")).is_err());
            dispatch(root, &format!("done:{ID}")).unwrap();
            assert_eq!(dispatch(root, "watch").unwrap(), None);
        }

        #[test]
        fn widget_and_shared_text_survive_pauses_until_acknowledged() {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path();
            let dir = root.join(ID);
            fs::create_dir(&dir).unwrap();
            fs::write(dir.join("offer.json"), br#"{"text":"hello"}"#).unwrap();
            fs::write(root.join("quick"), []).unwrap();
            assert!(dispatch(root, "watch").unwrap().unwrap().contains("quick"));
            dispatch(root, "done:quick").unwrap();
            assert!(dispatch(root, "watch").unwrap().unwrap().contains("hello"));
            assert!(dispatch(root, &format!("read:{ID}")).is_err());
            assert_eq!(
                dispatch(root, "watch").unwrap(),
                dispatch(root, "watch").unwrap()
            );
        }
    }
}
