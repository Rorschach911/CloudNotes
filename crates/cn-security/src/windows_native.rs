//! Windows native security integrations (DESIGN-03 §5.4) with safe non-Windows fallbacks.
//!
//! Includes:
//! - `get_system_idle_secs()` via `GetLastInputInfo` + `GetTickCount64`
//! - `set_window_exclude_from_capture(hwnd, enable)` via `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)`
//! - `is_biometric_available()` & `verify_windows_hello(reason)` via WinRT `UserConsentVerifier`
//! - Session/power lock monitor (`WM_WTSSESSION_CHANGE` / `WM_POWERBROADCAST`)

use std::sync::Arc;

use cn_core::{AppError, AppResult};
use parking_lot::RwLock;

/// System-level triggers that should lock the client according to [`cn_core::SecurityPolicy`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemLockEvent {
    /// OS session locked (e.g. `Win+L` / `WTS_SESSION_LOCK`).
    SessionLock,
    /// OS user session logoff (`WTS_SESSION_LOGOFF`).
    SessionLogoff,
    /// System entering sleep / hibernate (`PBT_APMSUSPEND`).
    PowerSuspend,
    /// User idle time exceeded `auto_lock_idle_secs`.
    IdleTimeout,
    /// Application window minimized.
    Minimize,
    /// Explicit user lock request.
    Manual,
}

/// Abstraction over platform biometric verification (Windows Hello / Touch ID / BiometricPrompt).
pub trait BiometricVerifier: Send + Sync {
    fn is_available(&self) -> bool;
    fn verify(&self, reason: &str) -> AppResult<bool>;
}

/// 平台原生生物认证实现注册表（由桌面/移动端宿主在启动时注入 Touch ID / Face ID / BiometricPrompt）。
static PLATFORM_BIOMETRIC: RwLock<Option<Arc<dyn BiometricVerifier>>> = RwLock::new(None);

/// 注册当前运行平台的原生生物认证器（例如 macOS/iOS LAContext 或 Android BiometricPrompt）。
pub fn register_native_biometric_verifier(verifier: Arc<dyn BiometricVerifier>) {
    *PLATFORM_BIOMETRIC.write() = Some(verifier);
}

/// Production platform biometric verifier (优先使用宿主注册的跨平台实现，否则回退 Windows Hello).
#[derive(Debug, Default, Clone, Copy)]
pub struct NativeBiometricVerifier;

impl BiometricVerifier for NativeBiometricVerifier {
    fn is_available(&self) -> bool {
        if let Some(custom) = PLATFORM_BIOMETRIC.read().as_ref() {
            return custom.is_available();
        }
        is_biometric_available()
    }

    fn verify(&self, reason: &str) -> AppResult<bool> {
        if let Some(custom) = PLATFORM_BIOMETRIC.read().as_ref() {
            return custom.verify(reason);
        }
        verify_windows_hello(reason)
    }
}

/// Controllable mock biometric verifier for unit and integration tests.
#[derive(Debug, Clone, Copy)]
pub struct MockBiometricVerifier {
    pub available: bool,
    pub verified: bool,
}

impl BiometricVerifier for MockBiometricVerifier {
    fn is_available(&self) -> bool {
        self.available
    }

    fn verify(&self, _reason: &str) -> AppResult<bool> {
        if !self.available {
            return Err(AppError::InvalidInput(
                "biometric verifier is not available".to_string(),
            ));
        }
        Ok(self.verified)
    }
}

// Win32 message constants exposed cross-platform so tests and message routers work everywhere.
pub const WM_POWERBROADCAST: u32 = 0x0218;
pub const WM_WTSSESSION_CHANGE: u32 = 0x02B1;
pub const PBT_APMSUSPEND: usize = 0x0004;
pub const WTS_SESSION_LOGOFF: usize = 0x0006;
pub const WTS_SESSION_LOCK: usize = 0x0007;

/// Classify a Win32 window message `(msg, wparam)` into a [`SystemLockEvent`] if applicable.
///
/// Tauri window subclasses or background message-only windows can forward `WM_WTSSESSION_CHANGE`
/// and `WM_POWERBROADCAST` directly to this helper.
pub fn classify_win32_message(msg: u32, wparam: usize) -> Option<SystemLockEvent> {
    match msg {
        WM_WTSSESSION_CHANGE => match wparam {
            WTS_SESSION_LOCK => Some(SystemLockEvent::SessionLock),
            WTS_SESSION_LOGOFF => Some(SystemLockEvent::SessionLogoff),
            _ => None,
        },
        WM_POWERBROADCAST if wparam == PBT_APMSUSPEND => Some(SystemLockEvent::PowerSuspend),
        _ => None,
    }
}

// ============================================================================
// Windows Native Implementation
// ============================================================================

#[cfg(windows)]
mod imp {
    use super::*;
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicIsize, Ordering};
    use std::sync::mpsc;
    use std::thread::{self, JoinHandle};

    use windows::core::{w, HSTRING};
    use windows::Security::Credentials::UI::{
        UserConsentVerificationResult, UserConsentVerifier, UserConsentVerifierAvailability,
    };
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::RemoteDesktop::{
        WTSRegisterSessionNotification, WTSUnRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION,
    };
    use windows::Win32::System::SystemInformation::GetTickCount64;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
        GetWindowLongPtrW, PostMessageW, PostQuitMessage, RegisterClassW,
        SetWindowDisplayAffinity, SetWindowLongPtrW, TranslateMessage, CREATESTRUCTW, GWLP_USERDATA,
        HWND_MESSAGE, MSG, WDA_EXCLUDEFROMCAPTURE, WDA_NONE, WINDOW_EX_STYLE, WINDOW_STYLE,
        WM_CLOSE, WM_DESTROY, WM_NCCREATE, WNDCLASSW,
    };

    /// Return system-wide user idle time in seconds via `GetLastInputInfo` + `GetTickCount64`.
    pub fn get_system_idle_secs() -> u64 {
        let mut lii = LASTINPUTINFO {
            cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        // SAFETY: `cbSize` is properly initialized for `LASTINPUTINFO`.
        let ok = unsafe { GetLastInputInfo(&mut lii) }.as_bool();
        if !ok || lii.dwTime == 0 {
            return 0;
        }
        // SAFETY: `GetTickCount64` has no preconditions.
        let now_ms = unsafe { GetTickCount64() };
        let now_u32 = (now_ms & 0xFFFF_FFFF) as u32;
        // Guard against tick skew where `lii.dwTime` is slightly ahead of `now_u32`
        // (which would otherwise wrap around to ~49 days!).
        let signed_diff = now_u32.wrapping_sub(lii.dwTime) as i32;
        if signed_diff <= 0 {
            return 0;
        }
        (signed_diff as u64) / 1000
    }

    /// Enable or disable Windows anti-screen-capture affinity (`WDA_EXCLUDEFROMCAPTURE`) for `hwnd`.
    pub fn set_window_exclude_from_capture(hwnd_raw: isize, enable: bool) -> AppResult<()> {
        if hwnd_raw == 0 {
            return Err(AppError::InvalidInput("window handle (HWND) is null".to_string()));
        }
        let hwnd = HWND(hwnd_raw as *mut c_void);
        let affinity = if enable {
            WDA_EXCLUDEFROMCAPTURE
        } else {
            WDA_NONE
        };
        // SAFETY: Caller supplies a valid Win32 window handle from Tauri.
        unsafe { SetWindowDisplayAffinity(hwnd, affinity) }.map_err(|e| {
            AppError::IoError(format!("SetWindowDisplayAffinity failed: {e}"))
        })
    }

    /// Query Windows Hello (`UserConsentVerifier`) availability safely.
    /// Returns `false` instead of panicking on headless/CI/Server machines.
    pub fn is_biometric_available() -> bool {
        std::panic::catch_unwind(|| {
            let op = UserConsentVerifier::CheckAvailabilityAsync().ok()?;
            let status = op.get().ok()?;
            Some(status == UserConsentVerifierAvailability::Available)
        })
        .ok()
        .flatten()
        .unwrap_or(false)
    }

    /// Invoke Windows Hello biometric/device verification prompt with `reason`.
    pub fn verify_windows_hello(reason: &str) -> AppResult<bool> {
        let hreason = HSTRING::from(reason);
        let op = UserConsentVerifier::RequestVerificationAsync(&hreason).map_err(|e| {
            AppError::InvalidInput(format!("Windows Hello unavailable: {e}"))
        })?;
        let res = op.get().map_err(|e| {
            AppError::InvalidInput(format!("Windows Hello verification error: {e}"))
        })?;
        match res {
            UserConsentVerificationResult::Verified => Ok(true),
            UserConsentVerificationResult::Canceled
            | UserConsentVerificationResult::RetriesExhausted => Ok(false),
            other => Err(AppError::InvalidInput(format!(
                "Windows Hello not usable ({other:?})"
            ))),
        }
    }

    /// Register an existing Win32 window handle (e.g. Tauri main window) for `WM_WTSSESSION_CHANGE`.
    pub fn register_session_notification(hwnd_raw: isize) -> AppResult<()> {
        if hwnd_raw == 0 {
            return Err(AppError::InvalidInput("window handle (HWND) is null".to_string()));
        }
        let hwnd = HWND(hwnd_raw as *mut c_void);
        // SAFETY: Valid HWND and standard `NOTIFY_FOR_THIS_SESSION` flag.
        unsafe { WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) }.map_err(|e| {
            AppError::IoError(format!("WTSRegisterSessionNotification failed: {e}"))
        })
    }

    /// Unregister an existing Win32 window handle from `WM_WTSSESSION_CHANGE`.
    pub fn unregister_session_notification(hwnd_raw: isize) -> AppResult<()> {
        if hwnd_raw == 0 {
            return Ok(());
        }
        let hwnd = HWND(hwnd_raw as *mut c_void);
        // SAFETY: Valid HWND.
        unsafe { WTSUnRegisterSessionNotification(hwnd) }.map_err(|e| {
            AppError::IoError(format!("WTSUnRegisterSessionNotification failed: {e}"))
        })
    }

    struct CallbackBox {
        callback: Arc<dyn Fn(SystemLockEvent) + Send + Sync>,
    }

    /// Handle for a background Win32 hidden message-only window monitoring `Win+L` & sleep events.
    /// Dropping the handle posts `WM_CLOSE` and joins the monitor thread cleanly.
    pub struct SessionMonitorHandle {
        hwnd: AtomicIsize,
        thread: Option<JoinHandle<()>>,
    }

    impl SessionMonitorHandle {
        pub fn stop(mut self) {
            self.shutdown_inner();
        }

        fn shutdown_inner(&mut self) {
            let raw = self.hwnd.swap(0, Ordering::SeqCst);
            if raw != 0 {
                let hwnd = HWND(raw as *mut c_void);
                // SAFETY: `hwnd` was created on the monitor thread and accepts `WM_CLOSE`.
                let _ = unsafe { PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0)) };
            }
            if let Some(handle) = self.thread.take() {
                let _ = handle.join();
            }
        }
    }

    impl Drop for SessionMonitorHandle {
        fn drop(&mut self) {
            self.shutdown_inner();
        }
    }

    unsafe extern "system" fn session_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_NCCREATE {
            let cs = &*(lparam.0 as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }

        if let Some(event) = classify_win32_message(msg, wparam.0) {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const CallbackBox;
            if !ptr.is_null() {
                let cb = &*ptr;
                (cb.callback)(event);
            }
            return LRESULT(0);
        }

        match msg {
            WM_CLOSE => {
                let _ = WTSUnRegisterSessionNotification(hwnd);
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }
            WM_DESTROY => {
                let ptr = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) as *mut CallbackBox;
                if !ptr.is_null() {
                    drop(Box::from_raw(ptr));
                }
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    /// Spawn a lightweight hidden Win32 message-only window (`HWND_MESSAGE`) that listens for
    /// `WM_WTSSESSION_CHANGE` (`Win+L` / logoff) and `WM_POWERBROADCAST` (sleep/hibernate).
    pub fn start_session_monitor(
        callback: Arc<dyn Fn(SystemLockEvent) + Send + Sync>,
    ) -> AppResult<SessionMonitorHandle> {
        let (tx, rx) = mpsc::channel::<AppResult<isize>>();

        let thread = thread::Builder::new()
            .name("cn-win32-session-monitor".to_string())
            .spawn(move || {
                let class_name = w!("CloudNotesSessionMonitorClass");
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(session_wnd_proc),
                    lpszClassName: class_name,
                    ..Default::default()
                };
                // Registering an already-registered class is harmless.
                unsafe { RegisterClassW(&wc) };

                let boxed = Box::into_raw(Box::new(CallbackBox { callback }));
                let hwnd_res = unsafe {
                    CreateWindowExW(
                        WINDOW_EX_STYLE(0),
                        class_name,
                        w!("CloudNotesSessionMonitor"),
                        WINDOW_STYLE(0),
                        0,
                        0,
                        0,
                        0,
                        HWND_MESSAGE,
                        None,
                        None,
                        Some(boxed as *const c_void),
                    )
                };

                let hwnd = match hwnd_res {
                    Ok(h) => h,
                    Err(e) => {
                        // SAFETY: Window was not created, so `WM_DESTROY` will never free `boxed`.
                        unsafe { drop(Box::from_raw(boxed)) };
                        let _ = tx.send(Err(AppError::IoError(format!(
                            "CreateWindowExW failed for session monitor: {e}"
                        ))));
                        return;
                    }
                };

                if let Err(e) = unsafe { WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) } {
                    tracing::warn!("WTSRegisterSessionNotification failed (continuing with power events): {e}");
                }

                let _ = tx.send(Ok(hwnd.0 as isize));

                let mut msg = MSG::default();
                unsafe {
                    while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
            })
            .map_err(|e| AppError::IoError(format!("failed to spawn session monitor thread: {e}")))?;

        let hwnd_raw = rx.recv().map_err(|_| {
            AppError::IoError("session monitor thread terminated before startup".to_string())
        })??;

        Ok(SessionMonitorHandle {
            hwnd: AtomicIsize::new(hwnd_raw),
            thread: Some(thread),
        })
    }
}

// ============================================================================
// Non-Windows Safe Fallbacks
// ============================================================================

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub fn get_system_idle_secs() -> u64 {
        0
    }

    pub fn set_window_exclude_from_capture(hwnd_raw: isize, _enable: bool) -> AppResult<()> {
        if hwnd_raw == 0 {
            return Err(AppError::InvalidInput("window handle (HWND) is null".to_string()));
        }
        Ok(())
    }

    pub fn is_biometric_available() -> bool {
        false
    }

    pub fn verify_windows_hello(_reason: &str) -> AppResult<bool> {
        Err(AppError::InvalidInput(
            "Windows Hello is only available on Windows".to_string(),
        ))
    }

    pub fn register_session_notification(_hwnd_raw: isize) -> AppResult<()> {
        Ok(())
    }

    pub fn unregister_session_notification(_hwnd_raw: isize) -> AppResult<()> {
        Ok(())
    }

    pub struct SessionMonitorHandle;

    impl SessionMonitorHandle {
        pub fn stop(self) {}
    }

    pub fn start_session_monitor(
        _callback: Arc<dyn Fn(SystemLockEvent) + Send + Sync>,
    ) -> AppResult<SessionMonitorHandle> {
        Ok(SessionMonitorHandle)
    }
}

pub use imp::{
    get_system_idle_secs, is_biometric_available, register_session_notification,
    set_window_exclude_from_capture, start_session_monitor, unregister_session_notification,
    verify_windows_hello, SessionMonitorHandle,
};
