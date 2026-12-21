use cn_core::{AppResult, LockState, PinFormat, SecurityPolicy, SecurityStatus};
use specta_typescript::{BigIntExportBehavior, Typescript};
use tauri_specta::{collect_commands, Builder};

#[tauri::command]
#[specta::specta]
fn get_security_status() -> AppResult<SecurityStatus> {
    Ok(SecurityStatus {
        initialized: false,
        lock_state: LockState::DeepLocked,
        pin_enabled: false,
        pin_format: PinFormat::Digits6,
        biometric_available: false,
        lockout_until: None,
        failed_pin_attempts: 0,
        pin_disabled_require_master: false,
        active_workspace_id: None,
        policy: SecurityPolicy::default(),
    })
}

pub fn build_specta_builder() -> Builder<tauri::Wry> {
    Builder::<tauri::Wry>::new().commands(collect_commands![get_security_status])
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = build_specta_builder();

    #[cfg(debug_assertions)]
    {
        let ts = Typescript::default().bigint(BigIntExportBehavior::Number);
        let _ = builder.export(ts, "../src/lib/bindings.ts");
    }

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .invoke_handler(builder.invoke_handler())
        .setup(move |app| {
            builder.mount_events(app);
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running CloudNotes Tauri application");
}
