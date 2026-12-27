//! Only signed desktop builds opt in. No endpoint, public key or installer
//! bytes are accepted from the webview.
use tauri::AppHandle;
#[cfg(desktop)]
use tauri::{Manager, Runtime};
#[cfg(desktop)]
use tauri_plugin_updater::{Update, UpdaterExt};

#[cfg(desktop)]
#[derive(Default)]
struct PendingUpdate(parking_lot::Mutex<Option<(Update, Vec<u8>)>>);

#[cfg(desktop)]
pub fn register_updater<R: Runtime>(app: &tauri::App<R>) -> tauri::Result<()> {
    if let Some(config) = app.config().plugins.0.get("updater") {
        if config.get("requireSignedVersion").and_then(|v| v.as_bool()) == Some(true)
            && config
                .get("pubkey")
                .and_then(|v| v.as_str())
                .is_some_and(|s| !s.trim().is_empty())
        {
            app.handle()
                .plugin(tauri_plugin_updater::Builder::new().build())?;
            app.manage(PendingUpdate::default());
        }
    }
    Ok(())
}

#[tauri::command]
pub fn desktop_updates_enabled(app: AppHandle) -> bool {
    #[cfg(desktop)]
    {
        app.try_state::<PendingUpdate>().is_some()
    }
    #[cfg(mobile)]
    {
        let _ = app;
        false
    }
}

#[cfg(desktop)]
async fn find_update(app: &AppHandle) -> Result<Option<Update>, String> {
    if !desktop_updates_enabled(app.clone()) {
        return Err("此版本未配置签名更新。".into());
    }
    let updater = app
        .updater_builder()
        .timeout(std::time::Duration::from_secs(120))
        .build()
        .map_err(|_| "更新配置无效。")?;
    let update = updater
        .check()
        .await
        .map_err(|_| "检查更新失败，请确认网络连接。")?;
    if update
        .as_ref()
        .is_some_and(|u| u.download_url.scheme() != "https")
    {
        return Err("更新地址必须使用 HTTPS。".into());
    }
    Ok(update)
}

#[tauri::command]
pub async fn check_desktop_update(app: AppHandle) -> Result<Option<String>, String> {
    #[cfg(desktop)]
    {
        Ok(find_update(&app).await?.map(|update| update.version))
    }
    #[cfg(mobile)]
    {
        let _ = app;
        Ok(None)
    }
}

#[tauri::command]
pub async fn download_desktop_update(app: AppHandle, version: String) -> Result<(), String> {
    #[cfg(desktop)]
    {
        let update = find_update(&app)
            .await?
            .filter(|u| u.version == version)
            .ok_or("可用版本已变化，请重新检查。")?;
        let bytes = update
            .download(|_, _| {}, || {})
            .await
            .map_err(|_| "更新下载或签名校验失败，已取消安装。")?;
        *app.state::<PendingUpdate>().0.lock() = Some((update, bytes));
        Ok(())
    }
    #[cfg(mobile)]
    {
        let _ = (app, version);
        Err("移动端请通过原安装渠道更新。".into())
    }
}

#[tauri::command]
pub async fn install_desktop_update(app: AppHandle, version: String) -> Result<(), String> {
    #[cfg(desktop)]
    {
        let (update, bytes) = app
            .try_state::<PendingUpdate>()
            .and_then(|s| s.0.lock().take())
            .filter(|(u, _)| u.version == version)
            .ok_or("请重新下载待安装的版本。")?;
        // install verifies the signature and bound version again. Windows
        // exits through the installer. macOS needs an explicit restart.
        update
            .install(bytes)
            .map_err(|_| "安装更新失败，请重试。")?;
        app.restart()
    }
    #[cfg(mobile)]
    {
        let _ = (app, version);
        Err("移动端请通过原安装渠道更新。".into())
    }
}
