package app.cloudnotes.mobile.security

import android.content.Context
import android.os.Handler
import android.os.Looper
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyPermanentlyInvalidatedException
import android.security.keystore.KeyProperties
import androidx.annotation.Keep
import androidx.biometric.BiometricManager
import androidx.biometric.BiometricPrompt
import androidx.core.content.ContextCompat
import androidx.fragment.app.FragmentActivity
import java.lang.ref.WeakReference
import java.security.KeyStore
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey

/**
 * CloudNotes Android 原生生物认证 JNI 入口。
 *
 * 通过 AndroidX BiometricPrompt + AndroidKeyStore 强生物认证硬件密钥实现：
 * - 仅接受 BIOMETRIC_STRONG（强指纹 / 强生物识别）；
 * - 硬件密钥启用 setInvalidatedByBiometricEnrollment(true)，系统增删指纹后自动作废旧绑定。
 */
@Keep
object CloudNotesBiometric {
    private const val KEYSTORE_PROVIDER = "AndroidKeyStore"
    private const val KEY_ALIAS = "cloudnotes_bio_guard_v1"
    private const val TRANSFORMATION =
        "${KeyProperties.KEY_ALGORITHM_AES}/${KeyProperties.BLOCK_MODE_GCM}/${KeyProperties.ENCRYPTION_PADDING_NONE}"

    private val mainHandler = Handler(Looper.getMainLooper())
    private val inFlight = AtomicBoolean(false)
    @Volatile
    private var activityRef: WeakReference<FragmentActivity>? = null

    @JvmStatic
    fun bind(activity: FragmentActivity) {
        activityRef = WeakReference(activity)
    }

    @JvmStatic
    fun isAvailable(context: Context): Boolean {
        val status = BiometricManager.from(context)
            .canAuthenticate(BiometricManager.Authenticators.BIOMETRIC_STRONG)
        return status == BiometricManager.BIOMETRIC_SUCCESS
    }

    @JvmStatic
    fun authenticate(title: String, subtitle: String, negativeText: String): String {
        val activity = activityRef?.get()
            ?: return "unavailable:Android 界面尚未就绪，请重试。"
        if (activity.isFinishing || activity.isDestroyed) {
            return "unavailable:Android 界面已关闭，请重试。"
        }
        if (!isAvailable(activity)) {
            return "unavailable:当前设备未录入或不支持强指纹 / 生物认证。"
        }
        // 防止连续重叠唤起 BiometricPrompt 导致系统回调丢失或界面无响应
        if (!inFlight.compareAndSet(false, true)) {
            return "canceled"
        }

        try {
            val cipher = try {
                prepareCipher()
            } catch (_: KeyPermanentlyInvalidatedException) {
                deleteGuardKey()
                return "invalidated"
            } catch (e: Exception) {
                return "error:无法初始化硬件生物认证密钥：${e.localizedMessage ?: "未知错误"}"
            }

            val latch = CountDownLatch(1)
            val outcome = AtomicReference("canceled")

            mainHandler.post {
                try {
                    val executor = ContextCompat.getMainExecutor(activity)
                    val prompt = BiometricPrompt(
                        activity,
                        executor,
                        object : BiometricPrompt.AuthenticationCallback() {
                            override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult) {
                                outcome.set("ok")
                                latch.countDown()
                            }

                            override fun onAuthenticationError(errorCode: Int, errString: CharSequence) {
                                outcome.set(
                                    when (errorCode) {
                                        BiometricPrompt.ERROR_USER_CANCELED,
                                        BiometricPrompt.ERROR_NEGATIVE_BUTTON,
                                        BiometricPrompt.ERROR_CANCELED -> "canceled"
                                        BiometricPrompt.ERROR_LOCKOUT,
                                        BiometricPrompt.ERROR_LOCKOUT_PERMANENT ->
                                            "error:生物认证尝试次数过多已被系统锁定，请改用密码或 PIN。"
                                        else -> "error:$errString"
                                    }
                                )
                                latch.countDown()
                            }

                            override fun onAuthenticationFailed() {
                                // 单次指纹未匹配由系统弹窗提示重试，不立即结束会话
                            }
                        }
                    )
                    val info = BiometricPrompt.PromptInfo.Builder()
                        .setTitle(title)
                        .setSubtitle(subtitle)
                        .setNegativeButtonText(negativeText)
                        .setAllowedAuthenticators(BiometricManager.Authenticators.BIOMETRIC_STRONG)
                        .build()
                    prompt.authenticate(info, BiometricPrompt.CryptoObject(cipher))
                } catch (e: Exception) {
                    outcome.set("error:无法唤起生物认证弹窗：${e.localizedMessage ?: "未知错误"}")
                    latch.countDown()
                }
            }

            return try {
                // 加入 120 秒兜底超时，防止系统异常销毁弹窗时永久阻塞
                if (latch.await(120, TimeUnit.SECONDS)) outcome.get() else "canceled"
            } catch (_: InterruptedException) {
                Thread.currentThread().interrupt()
                "canceled"
            }
        } finally {
            inFlight.set(false)
        }
    }

    @Synchronized
    private fun prepareCipher(): Cipher {
        val keyStore = KeyStore.getInstance(KEYSTORE_PROVIDER).apply { load(null) }
        var key = keyStore.getKey(KEY_ALIAS, null) as? SecretKey
        if (key == null) {
            key = generateGuardKey()
        }
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.ENCRYPT_MODE, key)
        return cipher
    }

    private fun generateGuardKey(): SecretKey {
        val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, KEYSTORE_PROVIDER)
        val spec = KeyGenParameterSpec.Builder(
            KEY_ALIAS,
            KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT
        )
            .setKeySize(256)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setUserAuthenticationRequired(true)
            .setInvalidatedByBiometricEnrollment(true)
            .build()
        generator.init(spec)
        return generator.generateKey()
    }

    private fun deleteGuardKey() {
        try {
            val keyStore = KeyStore.getInstance(KEYSTORE_PROVIDER).apply { load(null) }
            keyStore.deleteEntry(KEY_ALIAS)
        } catch (_: Exception) {
            // 忽略删除异常
        }
    }
}
