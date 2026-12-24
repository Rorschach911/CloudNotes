package app.cloudnotes.mobile.security

import android.app.Activity
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.view.WindowManager
import androidx.biometric.BiometricManager
import androidx.biometric.BiometricPrompt
import androidx.core.content.ContextCompat
import androidx.fragment.app.FragmentActivity
import androidx.lifecycle.DefaultLifecycleObserver
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.ProcessLifecycleOwner
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey

@InvokeArg
class SetFlagSecureArgs {
    var enabled: Boolean = true
}

@InvokeArg
class BackgroundGraceArgs {
    var graceSeconds: Long = 30
}

@InvokeArg
class BiometricPromptArgs {
    var title: String = "解锁 CloudNotes"
    var subtitle: String = "请验证指纹或人脸以解锁加密笔记库"
    var negativeText: String = "使用 PIN / 主密码"
}

/**
 * CloudNotes Android Native Security Bridge (DESIGN-03 §5.4).
 *
 * Implements:
 * 1. `WindowManager.LayoutParams.FLAG_SECURE` to blank recent-apps thumbnails & block screenshots.
 * 2. `BiometricPrompt` + Android Keystore hardware-backed StrongBox/TEE key verification.
 * 3. `Lifecycle.ON_STOP` background grace-period auto-lock trigger (`backgroundLockTriggered`).
 */
@TauriPlugin
class CloudNotesSecurityPlugin(private val activity: Activity) : Plugin(activity) {

    companion object {
        private const val KEYSTORE_PROVIDER = "AndroidKeyStore"
        private const val KEY_ALIAS = "cloudnotes_biometric_master_v1"
        private const val CIPHER_TRANSFORMATION =
            "${KeyProperties.KEY_ALGORITHM_AES}/${KeyProperties.BLOCK_MODE_GCM}/${KeyProperties.ENCRYPTION_PADDING_NONE}"
    }

    private val mainHandler = Handler(Looper.getMainLooper())
    private var backgroundGraceMs: Long = 30_000L
    private var pendingLockRunnable: Runnable? = null

    private val lifecycleObserver = object : DefaultLifecycleObserver {
        override fun onStop(owner: LifecycleOwner) {
            scheduleBackgroundLock()
        }

        override fun onStart(owner: LifecycleOwner) {
            cancelPendingBackgroundLock()
        }
    }

    override fun load(webView: android.webkit.WebView) {
        super.load(webView)
        // Enable FLAG_SECURE by default on launch per encrypted-by-default policy.
        applyFlagSecure(true)
        mainHandler.post {
            ProcessLifecycleOwner.get().lifecycle.addObserver(lifecycleObserver)
        }
    }

    @Command
    fun setFlagSecure(invoke: Invoke) {
        val args = invoke.parseArgs(SetFlagSecureArgs::class.java)
        applyFlagSecure(args.enabled)
        invoke.resolve()
    }

    @Command
    fun setBackgroundGraceSeconds(invoke: Invoke) {
        val args = invoke.parseArgs(BackgroundGraceArgs::class.java)
        backgroundGraceMs = (args.graceSeconds.coerceAtLeast(0L)) * 1000L
        invoke.resolve()
    }

    @Command
    fun isBiometricAvailable(invoke: Invoke) {
        val bm = BiometricManager.from(activity)
        val status = bm.canAuthenticate(BiometricManager.Authenticators.BIOMETRIC_STRONG)
        val ret = JSObject()
        ret.put("available", status == BiometricManager.BIOMETRIC_SUCCESS)
        ret.put("statusCode", status)
        invoke.resolve(ret)
    }

    @Command
    fun authenticateBiometric(invoke: Invoke) {
        val args = invoke.parseArgs(BiometricPromptArgs::class.java)
        val fragmentActivity = activity as? FragmentActivity
        if (fragmentActivity == null) {
            invoke.reject("CloudNotes host activity must extend FragmentActivity for BiometricPrompt")
            return
        }

        mainHandler.post {
            try {
                val cipher = initBiometricCipher()
                val executor = ContextCompat.getMainExecutor(fragmentActivity)
                val callback = object : BiometricPrompt.AuthenticationCallback() {
                    override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult) {
                        val ret = JSObject()
                        ret.put("verified", true)
                        invoke.resolve(ret)
                    }

                    override fun onAuthenticationError(errorCode: Int, errString: CharSequence) {
                        val ret = JSObject()
                        ret.put("verified", false)
                        ret.put("errorCode", errorCode)
                        ret.put("message", errString.toString())
                        invoke.resolve(ret)
                    }

                    override fun onAuthenticationFailed() {
                        // Prompt remains visible for retry until user cancels or locks out.
                    }
                }

                val promptInfo = BiometricPrompt.PromptInfo.Builder()
                    .setTitle(args.title)
                    .setSubtitle(args.subtitle)
                    .setNegativeButtonText(args.negativeText)
                    .setAllowedAuthenticators(BiometricManager.Authenticators.BIOMETRIC_STRONG)
                    .build()

                val prompt = BiometricPrompt(fragmentActivity, executor, callback)
                prompt.authenticate(promptInfo, BiometricPrompt.CryptoObject(cipher))
            } catch (ex: Exception) {
                invoke.reject("Biometric authentication failed: ${ex.message}")
            }
        }
    }

    private fun applyFlagSecure(enabled: Boolean) {
        activity.runOnUiThread {
            if (enabled) {
                activity.window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
            } else {
                activity.window.clearFlags(WindowManager.LayoutParams.FLAG_SECURE)
            }
        }
    }

    private fun scheduleBackgroundLock() {
        cancelPendingBackgroundLock()
        val runnable = Runnable {
            val payload = JSObject()
            payload.put("reason", "android_background_grace_expired")
            trigger("backgroundLockTriggered", payload)
        }
        pendingLockRunnable = runnable
        if (backgroundGraceMs == 0L) {
            runnable.run()
        } else {
            mainHandler.postDelayed(runnable, backgroundGraceMs)
        }
    }

    private fun cancelPendingBackgroundLock() {
        pendingLockRunnable?.let { mainHandler.removeCallbacks(it) }
        pendingLockRunnable = null
    }

    private fun initBiometricCipher(): Cipher {
        val keyStore = KeyStore.getInstance(KEYSTORE_PROVIDER).apply { load(null) }
        if (!keyStore.containsAlias(KEY_ALIAS)) {
            val keyGen = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, KEYSTORE_PROVIDER)
            val specBuilder = KeyGenParameterSpec.Builder(
                KEY_ALIAS,
                KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT
            )
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .setUserAuthenticationRequired(true)

            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                specBuilder.setUserAuthenticationParameters(0, KeyProperties.AUTH_BIOMETRIC_STRONG)
            }
            keyGen.init(specBuilder.build())
            keyGen.generateKey()
        }
        val secretKey = keyStore.getKey(KEY_ALIAS, null) as SecretKey
        return Cipher.getInstance(CIPHER_TRANSFORMATION).apply {
            init(Cipher.ENCRYPT_MODE, secretKey)
        }
    }
}
