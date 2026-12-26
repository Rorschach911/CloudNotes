package app.cloudnotes.mobile.network

import android.content.pm.PackageManager
import android.os.Build
import android.webkit.WebView
import androidx.activity.ComponentActivity
import androidx.activity.result.contract.ActivityResultContracts
import androidx.webkit.JavaScriptReplyProxy
import androidx.webkit.WebMessageCompat
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature

/** The bundled main document can request one permission. No host or credentials cross this bridge. */
class LocalNetworkPermission(private val activity: ComponentActivity) {
    private val permission = "android.permission.ACCESS_LOCAL_NETWORK"
    private var pending: JavaScriptReplyProxy? = null
    private val launcher = activity.registerForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        val reply = pending
        pending = null
        reply?.postMessage(if (granted) "granted" else "denied")
    }

    fun bind(webView: WebView) {
        if (Build.VERSION.SDK_INT < 37 || activity.applicationInfo.targetSdkVersion < 37) return
        if (!WebViewFeature.isFeatureSupported(WebViewFeature.WEB_MESSAGE_LISTENER)) return
        val origins = setOf("http://tauri.localhost", "https://tauri.localhost")
        WebViewCompat.addWebMessageListener(webView, "cloudNotesNetwork", origins) { _, message, origin, main, reply ->
            if (!main || origin.toString().trimEnd('/') !in origins ||
                message.type != WebMessageCompat.TYPE_STRING || message.data != "request"
            ) return@addWebMessageListener
            when {
                activity.checkSelfPermission(permission) == PackageManager.PERMISSION_GRANTED ->
                    reply.postMessage("granted")
                pending != null -> reply.postMessage("busy")
                else -> {
                    pending = reply
                    launcher.launch(permission)
                }
            }
        }
    }
}
