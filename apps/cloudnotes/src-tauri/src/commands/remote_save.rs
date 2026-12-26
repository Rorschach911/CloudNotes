//! Save native client downloads only to a location chosen in the OS picker.
use super::remote::{backup_response, RemoteState};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use std::io::{self, Cursor, Read, Write};
use tauri::{AppHandle, Manager, State};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_fs::{FsExt, OpenOptions};
use tokio::io::{AsyncSeekExt, AsyncWriteExt};

const MAX_EXPORT: usize = 64 * 1024 * 1024;
const STORAGE_ERROR: &str = "无法保存文件，请检查剩余空间和写入权限。";
const INCOMPLETE: &str = "备份未完整下载，请刷新列表后重试。";

async fn save(
    app: AppHandle,
    name: String,
    mut source: impl Read + Send + 'static,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let path = app
            .dialog()
            .file()
            .set_title("保存文件")
            .set_file_name(cn_port::sanitize_filename(&name, "download.bin"))
            .blocking_save_file()
            .ok_or_else(|| "已取消保存。".to_owned())?;
        let mut options = OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);

        // Keep the original FilePath so the plugin can open Android content URIs
        // and access iOS security-scoped file URLs.
        let result = app.fs().open(path.clone(), options).and_then(|mut file| {
            io::copy(&mut source, &mut file)?;
            file.flush()
        });
        #[cfg(target_os = "ios")]
        if matches!(&path, tauri_plugin_fs::FilePath::Url(_)) {
            let _ = app.fs().stop_accessing_security_scoped_resource(path);
        }
        result.map_err(|_| STORAGE_ERROR.to_owned())
    })
    .await
    .map_err(|_| STORAGE_ERROR.to_owned())?
}

fn decode_export(encoded: &str) -> Result<Vec<u8>, String> {
    let too_large = "文件超过 64 MiB 导出上限。";
    if encoded.len() > MAX_EXPORT.div_ceil(3) * 4 {
        return Err(too_large.into());
    }
    let bytes = BASE64.decode(encoded).map_err(|_| "文件编码无效。")?;
    if bytes.len() > MAX_EXPORT {
        return Err(too_large.into());
    }
    Ok(bytes)
}

#[tauri::command]
pub async fn remote_save_file(
    app: AppHandle,
    name: String,
    bytes_base64: String,
) -> Result<(), String> {
    let bytes = decode_export(&bytes_base64)?;
    drop(bytes_base64);
    save(app, name, Cursor::new(bytes)).await
}

fn backup_name(name: &str) -> bool {
    name.strip_prefix("cloudnotes-")
        .and_then(|s| s.strip_suffix(".cnserver"))
        .is_some_and(|ts| ts.len() == 13 && ts.bytes().all(|b| b.is_ascii_digit()))
}

#[tauri::command]
pub async fn remote_save_backup(
    app: AppHandle,
    state: State<'_, RemoteState>,
    session: String,
    name: String,
    expected_size: u64,
) -> Result<(), String> {
    if !backup_name(&name) || expected_size == 0 {
        return Err("无效的服务器备份。".into());
    }
    let mut response = backup_response(&state, &session, &name).await?;
    if response.status() != reqwest::StatusCode::OK
        || response
            .content_length()
            .is_some_and(|n| n != expected_size)
        || response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|h| h.to_str().ok())
            != Some("application/octet-stream")
    {
        return Err(INCOMPLETE.into());
    }
    // Stage the encrypted archive in an anonymous file. A dropped connection
    // must not truncate an older backup selected for replacement.
    let cache = app.path().app_cache_dir().map_err(|_| STORAGE_ERROR)?;
    tokio::fs::create_dir_all(&cache)
        .await
        .map_err(|_| STORAGE_ERROR)?;
    let file = tempfile::tempfile_in(cache).map_err(|_| STORAGE_ERROR)?;
    let mut tmp = tokio::fs::File::from_std(file);
    let mut remaining = expected_size;
    while let Some(chunk) = response.chunk().await.map_err(|_| INCOMPLETE)? {
        remaining = remaining
            .checked_sub(chunk.len() as u64)
            .ok_or(INCOMPLETE)?;
        tmp.write_all(&chunk).await.map_err(|_| STORAGE_ERROR)?;
    }
    if remaining != 0 {
        return Err(INCOMPLETE.into());
    }
    tmp.flush().await.map_err(|_| STORAGE_ERROR)?;
    tmp.rewind().await.map_err(|_| STORAGE_ERROR)?;
    save(app, name, tmp.into_std().await).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_server_snapshot_names() {
        assert!(backup_name("cloudnotes-1798224000000.cnserver"));
        for invalid in [
            "cloudnotes-123.cnserver",
            "../cloudnotes-1798224000000.cnserver",
            "cloudnotes-1798224000000.cnserver?x",
            "cloudnotes-1798224000xyz.cnserver",
        ] {
            assert!(!backup_name(invalid));
        }
    }

    #[test]
    fn checks_encoded_bytes_before_asking_for_a_destination() {
        assert_eq!(decode_export("AP8B").unwrap(), [0, 255, 1]);
        assert!(decode_export("not a file").is_err());
    }
}
