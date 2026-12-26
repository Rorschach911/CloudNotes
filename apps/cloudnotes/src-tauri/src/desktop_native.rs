//! Desktop native security & efficiency integrations (DESIGN-03 §5.4 & DESIGN-04):
//! - Window title privacy mask ("CloudNotes - 已锁定" vs "CloudNotes - <workspace>")
//! - Windows `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)` toggle
//! - Background idle & grace escalation monitor (`get_system_idle_secs` + `check_grace_escalation`)
//! - Windows `WM_WTSSESSION_CHANGE` / `WM_POWERBROADCAST` native session monitor
//! - Clipboard clearing on lock (`clear_clipboard_on_lock`)
//! - System tray (Show/Hide, Quick Capture, Lock Now, Quit) & global shortcuts (`Ctrl+Shift+L`, `Ctrl+Shift+N`)

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

static LAST_UNLOCK_EPOCH_SECS: AtomicU64 = AtomicU64::new(0);
static ALLOW_APP_EXIT: AtomicBool = AtomicBool::new(false);

pub fn is_exit_allowed() -> bool {
    ALLOW_APP_EXIT.load(Ordering::SeqCst)
}

pub fn request_clean_exit(app: &AppHandle, core: &AppCoreService) {
    ALLOW_APP_EXIT.store(true, Ordering::SeqCst);
    if let Some(mcp) = app.try_state::<Arc<cn_mcp::McpServerHandle>>() {
        mcp.stop();
    }
    core.close_all_dbs_and_wipe_temps();
    app.exit(0);
}

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Record that the user actively unlocked or initialized the vault so the idle monitor
/// never immediately relocks on stale OS idle counters.
pub fn mark_user_active_unlock() {
    LAST_UNLOCK_EPOCH_SECS.store(now_epoch_secs(), Ordering::SeqCst);
}

use cn_core::{
    LockState, PageTreeChangedEvent, SecurityLockChangedEvent, SyncProgressEvent,
    SyncProviderKind, SyncStateKind, EVENT_PAGE_TREE_CHANGED, EVENT_SECURITY_LOCK_CHANGED,
    EVENT_SYNC_PROGRESS,
};
use cn_security::{get_system_idle_secs, SystemLockEvent};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_clipboard_manager::ClipboardExt;

use crate::state::AppCoreService;

pub const EVENT_UI_OPEN_QUICK_CAPTURE: &str = "ui:open_quick_capture";
pub const LOCKED_WINDOW_TITLE: &str = "CloudNotes - 已锁定";

/// Synchronize main window title privacy mask and Windows anti-screen-capture affinity.
pub fn sync_window_privacy(app: &AppHandle, core: &AppCoreService) {
    let status = core.get_security_status();
    let title = match status.lock_state {
        LockState::Unlocked => match core.active_workspace_display_name() {
            Some(ws_name) if !ws_name.is_empty() => format!("CloudNotes - {ws_name}"),
            _ => "CloudNotes".to_string(),
        },
        LockState::QuickLocked | LockState::DeepLocked => LOCKED_WINDOW_TITLE.to_string(),
    };

    if let Some(window) = app.get_webview_window("main") {
        let _ = window.set_title(&title);

        #[cfg(windows)]
        {
            if let Ok(hwnd) = window.hwnd() {
                let _ = cn_security::set_window_exclude_from_capture(
                    hwnd.0 as isize,
                    status.policy.exclude_from_capture,
                );
            }
        }
    }
}

/// Clear OS clipboard when `policy.clear_clipboard_on_lock` is enabled.
pub fn maybe_clear_clipboard_on_lock(app: &AppHandle, core: &AppCoreService) {
    let status = core.get_security_status();
    if status.policy.clear_clipboard_on_lock {
        let _ = app.clipboard().clear();
    }
}

/// Broadcast a lock transition to frontend, apply title privacy mask, and clear clipboard if configured.
pub fn apply_lock_side_effects(
    app: &AppHandle,
    core: &AppCoreService,
    event: &SecurityLockChangedEvent,
) {
    core.on_lock_state_changed(event.lock_state);
    if event.lock_state != LockState::Unlocked {
        maybe_clear_clipboard_on_lock(app, core);
    }
    sync_window_privacy(app, core);
    let _ = app.emit(EVENT_SECURITY_LOCK_CHANGED, event);
}

/// Start background idle + grace-escalation monitor and native Windows session/power monitor.
pub fn start_security_monitors(app: AppHandle, core: Arc<AppCoreService>) {
    // 1. Background 1s idle & grace-period escalation loop.
    let app_idle = app.clone();
    let core_idle = Arc::clone(&core);
    std::thread::Builder::new()
        .name("cn-idle-monitor".to_string())
        .spawn(move || loop {
            std::thread::sleep(Duration::from_secs(1));

            if let Some(ev) = core_idle.poll_grace_escalation() {
                apply_lock_side_effects(&app_idle, &core_idle, &ev);
                continue;
            }

            let status = core_idle.get_security_status();
            if status.initialized
                && status.lock_state == LockState::Unlocked
                && status.policy.auto_lock_idle_secs > 0
            {
                let since_unlock = now_epoch_secs()
                    .saturating_sub(LAST_UNLOCK_EPOCH_SECS.load(Ordering::SeqCst));
                let idle_secs = get_system_idle_secs();
                if since_unlock >= status.policy.auto_lock_idle_secs
                    && idle_secs >= status.policy.auto_lock_idle_secs
                {
                    if let Some(ev) = core_idle.handle_system_lock_event(SystemLockEvent::IdleTimeout)
                    {
                        apply_lock_side_effects(&app_idle, &core_idle, &ev);
                    }
                }
            }
        })
        .ok();

    // 2. Native OS session lock (`Win+L`) & power suspend (`WM_POWERBROADCAST`) monitor.
    let app_sess = app.clone();
    let core_sess = Arc::clone(&core);
    if let Ok(handle) = cn_security::start_session_monitor(Arc::new(move |sys_ev| {
        if let Some(lock_ev) = core_sess.handle_system_lock_event(sys_ev) {
            apply_lock_side_effects(&app_sess, &core_sess, &lock_ev);
        }
    })) {
        // Keep handle alive for the entire application lifetime.
        app.manage(handle);
    }
}

/// Periodically run encrypted WebDAV/S3 incremental sync in the background for unlocked workspaces.
pub fn start_background_auto_sync(app: AppHandle, core: Arc<AppCoreService>) {
    tauri::async_runtime::spawn(async move {
        let mut last_attempt: HashMap<String, u64> = HashMap::new();
        loop {
            tokio::time::sleep(Duration::from_secs(20)).await;

            let bg = core.get_background_config();
            if !bg.background_auto_sync {
                continue;
            }
            if core.get_security_status().lock_state != LockState::Unlocked {
                continue;
            }

            let workspaces = match core.list_workspaces() {
                Ok(list) => list,
                Err(_) => continue,
            };
            let now = now_epoch_secs();

            for ws in workspaces {
                if ws.is_locked || ws.sync_provider == SyncProviderKind::None {
                    continue;
                }
                let (db, keys, ws_dir) = match core.get_or_open_db(&ws.id) {
                    Ok(v) => v,
                    Err(_) => continue,
                };
                let cfg = match cn_sync::load_sync_config(&db, &keys) {
                    Ok(Some(c)) if c.provider != SyncProviderKind::None && c.auto_sync_interval_secs > 0 => c,
                    _ => continue,
                };
                let prev = last_attempt.get(&ws.id).copied().unwrap_or(0);
                if now.saturating_sub(prev) < (cfg.auto_sync_interval_secs as u64).max(15) {
                    continue;
                }
                last_attempt.insert(ws.id.clone(), now);

                let engine = match cn_sync::SyncEngine::from_config(
                    &cfg,
                    &ws_dir,
                    core.hlc_clock().device_id(),
                    keys,
                ) {
                    Ok(e) => e,
                    Err(_) => continue,
                };

                if let Ok(report) = engine.push_and_pull(&db, core.hlc_clock()).await {
                    let final_state = if report.conflicts.is_empty() {
                        SyncStateKind::Idle
                    } else {
                        SyncStateKind::ConflictDetected
                    };
                    core.sync_states().write().insert(ws.id.clone(), final_state);
                    let _ = app.emit(
                        EVENT_SYNC_PROGRESS,
                        SyncProgressEvent {
                            workspace_id: ws.id.clone(),
                            state: final_state,
                            pushed_ops: report.pushed_ops,
                            pulled_ops: report.pulled_ops,
                            uploaded_blobs: report.uploaded_blobs,
                            conflicts_count: report.conflicts.len() as u32,
                            message: "后台自动同步完成".to_string(),
                        },
                    );
                    if report.pulled_ops > 0 {
                        let _ = app.emit(
                            EVENT_PAGE_TREE_CHANGED,
                            PageTreeChangedEvent {
                                workspace_id: ws.id.clone(),
                                affected_page_ids: Vec::new(),
                            },
                        );
                    }
                }
            }
        }
    });
}

/// Setup desktop System Tray (Show/Hide, Quick Capture, Sync Now, Lock Now, Quit).
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub fn setup_system_tray(app: &AppHandle, core: Arc<AppCoreService>) -> tauri::Result<()> {
    use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
    use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

    let show_item = MenuItem::with_id(app, "tray_show", "显示 / 隐藏主窗口", true, None::<&str>)?;
    let capture_item = MenuItem::with_id(app, "tray_capture", "闪念速记 (Ctrl+Shift+N)", true, None::<&str>)?;
    let lock_item = MenuItem::with_id(app, "tray_lock", "立即锁定 (Ctrl+Shift+L)", true, None::<&str>)?;
    let sep = PredefinedMenuItem::separator(app)?;
    let quit_item = MenuItem::with_id(app, "tray_quit", "彻底退出 CloudNotes", true, None::<&str>)?;

    let menu = Menu::with_items(app, &[&show_item, &capture_item, &lock_item, &sep, &quit_item])?;

    let mut builder = TrayIconBuilder::with_id("cloudnotes-tray")
        .menu(&menu)
        .tooltip("CloudNotes - 后台加密运行中（单击显示窗口）");

    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }

    let core_menu = Arc::clone(&core);
    builder
        .on_menu_event(move |app, event| match event.id.as_ref() {
            "tray_show" => toggle_main_window(app),
            "tray_capture" => {
                show_and_focus_main(app);
                let _ = app.emit(EVENT_UI_OPEN_QUICK_CAPTURE, serde_json::json!({}));
            }
            "tray_lock" => {
                let (ev, _) = core_menu.lock_client(false, "tray_lock");
                apply_lock_side_effects(app, &core_menu, &ev);
            }
            "tray_quit" => {
                request_clean_exit(app, &core_menu);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_and_focus_main(tray.app_handle());
            }
        })
        .build(app)?;

    Ok(())
}

/// Register global desktop shortcuts: `Ctrl+Shift+L` (Lock Now) and `Ctrl+Shift+N` (Quick Capture).
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub fn setup_global_shortcuts(app: &AppHandle, core: Arc<AppCoreService>) {
    use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};

    let lock_shortcut = Shortcut::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::KeyL);
    let capture_shortcut = Shortcut::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::KeyN);

    let core_lock = Arc::clone(&core);
    let _ = app.global_shortcut().on_shortcut(lock_shortcut, move |app, _shortcut, event| {
        if event.state == ShortcutState::Pressed {
            let (ev, _) = core_lock.lock_client(false, "global_shortcut");
            apply_lock_side_effects(app, &core_lock, &ev);
        }
    });

    let _ = app.global_shortcut().on_shortcut(capture_shortcut, move |app, _shortcut, event| {
        if event.state == ShortcutState::Pressed {
            show_and_focus_main(app);
            let _ = app.emit(EVENT_UI_OPEN_QUICK_CAPTURE, serde_json::json!({}));
        }
    });
}

#[cfg(desktop)]
fn show_and_focus_main(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

#[cfg(desktop)]
fn toggle_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        if window.is_visible().unwrap_or(false) {
            let _ = window.hide();
        } else {
            let _ = window.unminimize();
            let _ = window.show();
            let _ = window.set_focus();
        }
    }
}
