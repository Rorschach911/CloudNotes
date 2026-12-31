//! 跨平台原生生物认证适配层（macOS 触控 ID / iOS 面容与触控 ID / Android BiometricPrompt / Windows Hello）。
//!
//! 安全特性：
//! - 所有系统生物认证弹窗均由原生系统框架直接拉起，绝不经过 WebView 模拟；
//! - 支持系统生物特征变更检测（macOS/iOS `evaluatedPolicyDomainState`，Android Keystore `setInvalidatedByBiometricEnrollment`），
//!   一旦系统新增或删除指纹/面容，旧绑定自动失效。

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use cn_core::{AppError, AppResult};
use cn_security::{BiometricVerifier, CredentialStore, OsKeyringStore};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

/// 进程级防重入锁：防止并发竞态下在同一时间叠加拉起多个系统生物认证弹窗。
static AUTH_IN_FLIGHT: AtomicBool = AtomicBool::new(false);

struct AuthInFlightGuard;

impl AuthInFlightGuard {
    fn try_acquire() -> Option<Self> {
        AUTH_IN_FLIGHT
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .ok()
            .map(|_| Self)
    }
}

impl Drop for AuthInFlightGuard {
    fn drop(&mut self) {
        AUTH_IN_FLIGHT.store(false, Ordering::SeqCst);
    }
}

/// 暴露给前端的本机生物认证硬件能力信息。
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct BiometricCapability {
    pub available: bool,
    /// 认证类型：touch_id | face_id | fingerprint | biometric | none
    pub kind: String,
    /// 面向用户的中文显示名称：触控 ID | 面容 ID | 指纹 | 生物认证 | ""
    pub label: String,
    /// 当前操作系统平台：macos | ios | android | windows | linux
    pub platform: String,
}

/// 单次原生生物认证结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BiometricOutcome {
    /// 验证通过，并附带当前系统生物特征域状态指纹（若平台支持）。
    Verified { domain_state: Option<String> },
    /// 用户主动取消或选择改用密码/PIN。
    Canceled,
    /// 系统指纹或面容记录已变更，原绑定已失效。
    Invalidated,
    /// 当前设备不支持或未录入生物特征。
    Unavailable(String),
    /// 硬件认证失败（例如尝试次数过多被临时锁定）。
    Failed(String),
}

const LOCAL_DOMAIN_SLOT: &str = "biometric-local-domain-v1";

/// 检测当前设备是否支持硬件生物认证。
pub fn capability() -> BiometricCapability {
    imp::capability()
}

/// 发起一次系统原生生物认证弹窗（内置进程级防重入，避免并发叠加弹窗）。
pub fn authenticate(reason: &str) -> BiometricOutcome {
    let Some(_guard) = AuthInFlightGuard::try_acquire() else {
        return BiometricOutcome::Canceled;
    };
    imp::authenticate(reason)
}

/// 为当前平台生成默认可读设备名称（用于服务端生物认证设备列表展示）。
pub fn default_device_name() -> String {
    let cap = capability();
    match cap.platform.as_str() {
        "macos" => "Mac (macOS)".into(),
        "ios" => {
            if cap.kind == "face_id" {
                "iPhone / iPad (面容 ID)".into()
            } else {
                "iPhone / iPad (触控 ID)".into()
            }
        }
        "android" => "Android 设备".into(),
        "windows" => "Windows 设备".into(),
        _ => "CloudNotes 设备".into(),
    }
}

/// 计算平台生物特征域状态的固定长度摘要（不持久化原始系统字节）。
#[cfg(any(target_os = "macos", target_os = "ios", test))]
fn hash_domain_state(bytes: &[u8]) -> String {
    let digest = cn_crypto::hmac_sha256(b"cn-bio-domain-v1", bytes);
    URL_SAFE_NO_PAD.encode(digest)
}

/// 校验本次认证后的生物特征域状态是否与绑定时一致。
pub fn domain_state_matches(expected: Option<&str>, current: Option<&str>) -> bool {
    match (expected, current) {
        (Some(a), Some(b)) => a == b,
        (None, _) => true,
        (Some(_), None) => false,
    }
}

/// 保存本地保险库生物认证解锁对应的系统生物特征域状态。
pub fn save_local_domain_state(data_dir: &Path, domain_state: Option<&str>) -> AppResult<()> {
    let store = OsKeyringStore::for_data_dir(data_dir);
    match domain_state {
        Some(state) => store.set_secret(LOCAL_DOMAIN_SLOT, state.as_bytes()),
        None => store.delete_secret(LOCAL_DOMAIN_SLOT),
    }
}

/// 读取本地保险库保存的系统生物特征域状态。
pub fn load_local_domain_state(data_dir: &Path) -> AppResult<Option<String>> {
    let store = OsKeyringStore::for_data_dir(data_dir);
    match store.get_secret(LOCAL_DOMAIN_SLOT)? {
        Some(bytes) => Ok(String::from_utf8(bytes.to_vec()).ok()),
        None => Ok(None),
    }
}

/// 清除本地保险库保存的系统生物特征域状态。
pub fn clear_local_domain_state(data_dir: &Path) {
    let store = OsKeyringStore::for_data_dir(data_dir);
    let _ = store.delete_secret(LOCAL_DOMAIN_SLOT);
}

/// 将本模块的原生实现注入 `cn-security`，供本地模式 PIN 保险库解锁使用。
pub struct HostBiometricVerifier {
    data_dir: std::path::PathBuf,
}

impl HostBiometricVerifier {
    pub fn new(data_dir: std::path::PathBuf) -> Self {
        Self { data_dir }
    }
}

impl BiometricVerifier for HostBiometricVerifier {
    fn is_available(&self) -> bool {
        capability().available
    }

    fn verify(&self, reason: &str) -> AppResult<bool> {
        let expected = load_local_domain_state(&self.data_dir).unwrap_or(None);
        match authenticate(reason) {
            BiometricOutcome::Verified { domain_state } => {
                if !domain_state_matches(expected.as_deref(), domain_state.as_deref()) {
                    clear_local_domain_state(&self.data_dir);
                    return Err(AppError::InvalidInput(
                        "检测到系统指纹或面容记录已变更，请先使用 PIN 解锁并重新开启生物认证。"
                            .into(),
                    ));
                }
                Ok(true)
            }
            BiometricOutcome::Canceled => Ok(false),
            BiometricOutcome::Invalidated => {
                clear_local_domain_state(&self.data_dir);
                Err(AppError::InvalidInput(
                    "检测到系统指纹或面容记录已变更，请先使用 PIN 解锁并重新开启生物认证。".into(),
                ))
            }
            BiometricOutcome::Unavailable(msg) | BiometricOutcome::Failed(msg) => {
                Err(AppError::InvalidInput(msg))
            }
        }
    }
}

// ============================================================================
// macOS & iOS 原生实现（LocalAuthentication.framework LAContext）
// ============================================================================
#[cfg(any(target_os = "macos", target_os = "ios"))]
mod imp {
    use super::*;
    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject, Bool};
    use objc2::msg_send;
    use objc2_foundation::{NSData, NSError, NSString};

    #[link(name = "LocalAuthentication", kind = "framework")]
    extern "C" {}

    // LAPolicyDeviceOwnerAuthenticationWithBiometrics = 1
    const POLICY_BIOMETRICS: isize = 1;
    // LABiometryType 枚举值
    const BIOMETRY_TOUCH_ID: isize = 1;
    const BIOMETRY_FACE_ID: isize = 2;

    fn platform_name() -> String {
        if cfg!(target_os = "ios") {
            "ios".into()
        } else {
            "macos".into()
        }
    }

    fn new_context() -> Option<Retained<AnyObject>> {
        let cls = AnyClass::get(c"LAContext")?;
        // SAFETY: LAContext 是系统 LocalAuthentication 框架的标准 Objective-C 类。
        let ctx: Option<Retained<AnyObject>> = unsafe { msg_send![cls, new] };
        ctx
    }

    fn read_domain_state(ctx: &AnyObject) -> Option<String> {
        // SAFETY: evaluatedPolicyDomainState 返回可选的 NSData。
        let data: Option<Retained<NSData>> = unsafe { msg_send![ctx, evaluatedPolicyDomainState] };
        data.map(|d| hash_domain_state(&d.to_vec()))
    }

    pub fn capability() -> BiometricCapability {
        let platform = platform_name();
        let Some(ctx) = new_context() else {
            return BiometricCapability {
                available: false,
                kind: "none".into(),
                label: String::new(),
                platform,
            };
        };
        let mut err: *mut NSError = std::ptr::null_mut();
        // SAFETY: 传入标准 LAPolicy 與可空 NSError 指针。
        let can: Bool =
            unsafe { msg_send![&ctx, canEvaluatePolicy: POLICY_BIOMETRICS, error: &mut err] };
        let bio_type: isize = unsafe { msg_send![&ctx, biometryType] };
        let (kind, label) = match bio_type {
            BIOMETRY_FACE_ID => ("face_id", "面容 ID"),
            BIOMETRY_TOUCH_ID => ("touch_id", "触控 ID"),
            _ if can.as_bool() => ("biometric", "生物认证"),
            _ => ("none", ""),
        };
        BiometricCapability {
            available: can.as_bool(),
            kind: kind.into(),
            label: label.into(),
            platform,
        }
    }

    pub fn authenticate(reason: &str) -> BiometricOutcome {
        let Some(ctx) = new_context() else {
            return BiometricOutcome::Unavailable("当前设备不支持生物认证。".into());
        };
        let mut err: *mut NSError = std::ptr::null_mut();
        // SAFETY: 先检查策略可用性，同时填充 biometryType 与 evaluatedPolicyDomainState。
        let can: Bool =
            unsafe { msg_send![&ctx, canEvaluatePolicy: POLICY_BIOMETRICS, error: &mut err] };
        if !can.as_bool() {
            let code = if err.is_null() {
                None
            } else {
                // SAFETY: Objective-C 在返回 false 时写入有效的 NSError 指针。
                Some(unsafe { (&*err).code() })
            };
            return match code {
                Some(-8) => BiometricOutcome::Failed(
                    "生物认证尝试次数过多已被系统锁定，请先使用密码或 PIN 解锁。".into(),
                ),
                _ => BiometricOutcome::Unavailable(
                    "当前设备未开启或不支持触控 ID / 面容 ID。".into(),
                ),
            };
        }

        let fallback = NSString::from_str("使用密码 / PIN");
        let reason_ns = NSString::from_str(reason);
        // SAFETY: 设置系统弹窗的回退按钮标题。
        let _: () = unsafe { msg_send![&ctx, setLocalizedFallbackTitle: &*fallback] };

        let (tx, rx) = std::sync::mpsc::sync_channel::<(bool, Option<isize>)>(1);
        let block = RcBlock::new(move |success: Bool, error: *mut NSError| {
            let code = if error.is_null() {
                None
            } else {
                // SAFETY: LocalAuthentication 回调保证 error 指针在回调期间有效。
                Some(unsafe { (&*error).code() })
            };
            let _ = tx.send((success.as_bool(), code));
        });

        // SAFETY: evaluatePolicy 异步回调至上面的 RcBlock，在同步通道等待结果返回。
        let _: () = unsafe {
            msg_send![&ctx, evaluatePolicy: POLICY_BIOMETRICS, localizedReason: &*reason_ns, reply: &*block]
        };

        match rx.recv() {
            Ok((true, _)) => BiometricOutcome::Verified {
                domain_state: read_domain_state(&ctx),
            },
            Ok((false, Some(-2 | -3 | -4 | -9))) => BiometricOutcome::Canceled,
            Ok((false, Some(-8))) => BiometricOutcome::Failed(
                "生物认证尝试次数过多已被系统锁定，请改用密码或 PIN。".into(),
            ),
            Ok((false, _)) => BiometricOutcome::Failed("生物认证未通过，请重试或改用密码 / PIN。".into()),
            Err(_) => BiometricOutcome::Failed("生物认证已中断，请重试。".into()),
        }
    }
}

// ============================================================================
// Android 原生实现（JNI -> CloudNotesBiometric.kt BiometricPrompt + Keystore）
// ============================================================================
#[cfg(target_os = "android")]
mod imp {
    use super::*;
    use jni::errors::{Error, Result as JniResult};
    use jni::objects::{JClass, JObject, JString, JValue};
    use jni::JavaVM;

    fn call_android<T>(
        f: impl FnOnce(&mut jni::JNIEnv, JObject, JClass) -> JniResult<T>,
    ) -> Result<T, String> {
        let context = ndk_context::android_context();
        // SAFETY: Tao 运行时在启动前已通过 ndk-context 注册 JVM 与全局 Application Context。
        let vm = unsafe { JavaVM::from_raw(context.vm().cast()) }
            .map_err(|_| "Android 生物认证组件不可用。".to_string())?;
        let mut env = vm
            .attach_current_thread()
            .map_err(|_| "无法附着 Android 线程。".to_string())?;
        let result = env.with_local_frame(16, |env| -> JniResult<T> {
            // SAFETY: Context 为 Tao 持有的全局引用，为其创建当前局部帧内的局部引用。
            let app = unsafe {
                let raw = env.get_native_interface();
                let local = (**raw)
                    .NewLocalRef
                    .ok_or(Error::JNIEnvMethodNotFound("NewLocalRef"))?(
                    raw,
                    context.context().cast(),
                );
                if local.is_null() {
                    return Err(Error::NullPtr("Android application context"));
                }
                JObject::from_raw(local)
            };
            let loader = env
                .call_method(&app, "getClassLoader", "()Ljava/lang/ClassLoader;", &[])?
                .l()?;
            let name = env.new_string("app.cloudnotes.mobile.security.CloudNotesBiometric")?;
            let class = JClass::from(
                env.call_method(
                    loader,
                    "loadClass",
                    "(Ljava/lang/String;)Ljava/lang/Class;",
                    &[JValue::Object(&name)],
                )?
                .l()?,
            );
            f(env, app, class)
        });
        if result.is_err() {
            let _ = env.exception_clear();
        }
        result.map_err(|_| "Android 生物认证组件调用失败。".to_string())
    }

    pub fn capability() -> BiometricCapability {
        let available = call_android(|env, app, class| {
            let ok = env
                .call_static_method(
                    class,
                    "isAvailable",
                    "(Landroid/content/Context;)Z",
                    &[JValue::Object(&app)],
                )?
                .z()?;
            Ok(ok)
        })
        .unwrap_or(false);
        BiometricCapability {
            available,
            kind: if available {
                "fingerprint".into()
            } else {
                "none".into()
            },
            label: if available {
                "指纹 / 生物认证".into()
            } else {
                String::new()
            },
            platform: "android".into(),
        }
    }

    pub fn authenticate(reason: &str) -> BiometricOutcome {
        let res = call_android(|env, _app, class| {
            let title = env.new_string("CloudNotes 生物认证")?;
            let subtitle = env.new_string(reason)?;
            let negative = env.new_string("使用密码 / PIN")?;
            let obj = env
                .call_static_method(
                    class,
                    "authenticate",
                    "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
                    &[
                        JValue::Object(&title),
                        JValue::Object(&subtitle),
                        JValue::Object(&negative),
                    ],
                )?
                .l()?;
            if obj.is_null() {
                return Ok("error:系统未返回认证结果".to_string());
            }
            let jstr = JString::from(obj);
            let out: String = env.get_string(&jstr)?.into();
            Ok(out)
        });

        match res {
            Ok(s) if s == "ok" => BiometricOutcome::Verified { domain_state: None },
            Ok(s) if s == "canceled" => BiometricOutcome::Canceled,
            Ok(s) if s == "invalidated" => BiometricOutcome::Invalidated,
            Ok(s) if s.starts_with("unavailable:") => {
                BiometricOutcome::Unavailable(s.trim_start_matches("unavailable:").into())
            }
            Ok(s) => BiometricOutcome::Failed(s.trim_start_matches("error:").into()),
            Err(msg) => BiometricOutcome::Unavailable(msg),
        }
    }
}

// ============================================================================
// Windows / Linux 回退实现
// ============================================================================
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "android")))]
mod imp {
    use super::*;

    pub fn capability() -> BiometricCapability {
        let available = cn_security::is_biometric_available();
        let platform = if cfg!(windows) { "windows" } else { "linux" };
        BiometricCapability {
            available,
            kind: if available {
                "biometric".into()
            } else {
                "none".into()
            },
            label: if available && cfg!(windows) {
                "Windows Hello".into()
            } else if available {
                "生物认证".into()
            } else {
                String::new()
            },
            platform: platform.into(),
        }
    }

    pub fn authenticate(reason: &str) -> BiometricOutcome {
        if !cn_security::is_biometric_available() {
            return BiometricOutcome::Unavailable("当前设备不支持生物认证。".into());
        }
        match cn_security::verify_windows_hello(reason) {
            Ok(true) => BiometricOutcome::Verified { domain_state: None },
            Ok(false) => BiometricOutcome::Canceled,
            Err(err) => BiometricOutcome::Failed(err.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn domain_state_detection_catches_biometric_enrollment_changes() {
        let s1 = hash_domain_state(b"fingerprint-set-1");
        let s2 = hash_domain_state(b"fingerprint-set-2");
        assert_ne!(s1, s2);
        assert!(domain_state_matches(Some(&s1), Some(&s1)));
        assert!(!domain_state_matches(Some(&s1), Some(&s2)));
        assert!(!domain_state_matches(Some(&s1), None));
        assert!(domain_state_matches(None, Some(&s1)));
    }

    #[test]
    fn auth_in_flight_guard_prevents_concurrent_prompts() {
        let first = AuthInFlightGuard::try_acquire();
        assert!(first.is_some());
        assert!(AuthInFlightGuard::try_acquire().is_none());
        drop(first);
        assert!(AuthInFlightGuard::try_acquire().is_some());
    }
}
