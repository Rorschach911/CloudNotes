//! Android's credential store is reached from Rust only, never from the webview.
//! Tauri's Tao runtime owns the VM and the global application context reference.
use super::{CredentialStore, OsKeyringStore};
use cn_core::{AppError, AppResult};
use jni::errors::{Error, Result as JniResult};
use jni::objects::{JByteArray, JClass, JObject, JValue};
use jni::JavaVM;
use zeroize::Zeroizing;

impl CredentialStore for OsKeyringStore {
    fn set_secret(&self, account: &str, secret: &[u8]) -> AppResult<()> {
        self.access("set", account, secret).map(|_| ())
    }

    fn get_secret(&self, account: &str) -> AppResult<Option<Zeroizing<Vec<u8>>>> {
        self.access("get", account, &[])
    }

    fn delete_secret(&self, account: &str) -> AppResult<()> {
        self.access("delete", account, &[]).map(|_| ())
    }
}

fn keystore_error(_: Error) -> AppError {
    AppError::IoError("Android Keystore unavailable or credential damaged".into())
}

impl OsKeyringStore {
    fn access(
        &self,
        operation: &str,
        account: &str,
        value: &[u8],
    ) -> AppResult<Option<Zeroizing<Vec<u8>>>> {
        let context = ndk_context::android_context();
        // SAFETY: Tao initializes ndk-context with the process VM before app startup.
        let vm = unsafe { JavaVM::from_raw(context.vm().cast()) }.map_err(keystore_error)?;
        let mut env = vm.attach_current_thread().map_err(keystore_error)?;
        let result = env.with_local_frame(16, |env| -> JniResult<_> {
            // SAFETY: Context is a global reference owned by Tao. Make a new local
            // reference for this attached thread and let the frame release only it.
            let app = unsafe {
                let raw = env.get_native_interface();
                let local = (**raw).NewLocalRef.ok_or(Error::JNIEnvMethodNotFound("NewLocalRef"))?(
                    raw, context.context().cast(),
                );
                if local.is_null() {
                    return Err(Error::NullPtr("Android application context"));
                }
                JObject::from_raw(local)
            };
            // Rust worker threads need the application's class loader, not FindClass.
            let loader = env.call_method(&app, "getClassLoader", "()Ljava/lang/ClassLoader;", &[])?.l()?;
            let name = env.new_string("app.cloudnotes.mobile.security.CloudNotesCredentials")?;
            let class = JClass::from(env.call_method(loader, "loadClass",
                "(Ljava/lang/String;)Ljava/lang/Class;", &[JValue::Object(&name)])?.l()?);
            let action = env.new_string(operation)?;
            let namespace = env.new_string(self.service_name())?;
            let slot = env.new_string(account)?;
            let data = env.byte_array_from_slice(value)?;
            let output = env.call_static_method(class, "access",
                "(Landroid/content/Context;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;[B)[B",
                &[JValue::Object(&app), JValue::Object(&action), JValue::Object(&namespace),
                  JValue::Object(&slot), JValue::Object(&data)])?.l()?;
            if output.is_null() {
                return Ok(None);
            }
            let output = JByteArray::from(output);
            let secret = Zeroizing::new(env.convert_byte_array(&output)?);
            env.set_byte_array_region(&output, 0, &vec![0; secret.len()])?;
            Ok(Some(secret))
        });
        if result.is_err() {
            // Never leave a pending exception on a thread shared with Tauri.
            let _ = env.exception_clear();
        }
        result.map_err(keystore_error)
    }
}
