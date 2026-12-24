//! Desktop native security & efficiency integrations (DESIGN-03 §5.4 & DESIGN-04):
//! - Window title privacy mask ("CloudNotes - 已锁定" vs "CloudNotes - <workspace>")
//! - Windows `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)` toggle
//! - Background idle & grace escalation monitor (`get_system_idle_secs` + `check_grace_escalation`)
//! - Windows `WM_WTSSESSION_CHANGE` / `WM_POWERBROADCAST` native session monitor
//! - Clipboard clearing on lock (`clear_clipboard_on_lock`)
//! - System tray (Show/Hide, Quick Capture, Lock Now, Quit) & global shortcuts (`Ctrl+Shift+L`, `Ctrl+Shift+N`)

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

static LAST_UNLOCK_EPOCH_SECS: AtomicU64 = AtomicU64::new(0);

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

use cn_core::{LockState, SecurityLockChangedEvent, EVENT_SECURITY_LOCK_CHANGED};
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

/// Setup desktop System Tray (Show/Hide, Quick Capture, Lock Now, Quit).
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub fn setup_system_tray(app: &AppHandle, core: Arc<AppCoreService>) -> tauri::Result<()> {
    use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
    use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

    let show_item = MenuItem::with_id(app, "tray_show", "显示 / 隐藏 CloudNotes", true, None::<&str>)?;
    let capture_item = MenuItem::with_id(app, "tray_capture", "闪念速记 (Ctrl+Shift+N)", true, None::<&str>)?;
    let lock_item = MenuItem::with_id(app, "tray_lock", "立即锁定 (Ctrl+Shift+L)", true, None::<&str>)?;
    let sep = PredefinedMenuItem::separator(app)?;
    let quit_item = MenuItem::with_id(app, "tray_quit", "退出 CloudNotes", true, None::<&str>)?;

    let menu = Menu::with_items(app, &[&show_item, &capture_item, &lock_item, &sep, &quit_item])?;

    let mut builder = TrayIconBuilder::with_id("cloudnotes-tray")
        .menu(&menu)
        .tooltip("CloudNotes - 默认全库加密云笔记");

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
                core_menu.close_all_dbs_and_wipe_temps();
                app.exit(0);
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

fn show_and_focus_main(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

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
