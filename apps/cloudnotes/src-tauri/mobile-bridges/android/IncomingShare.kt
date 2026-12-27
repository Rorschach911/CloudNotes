package app.cloudnotes.mobile.capture

import android.app.Activity
import android.app.PendingIntent
import android.appwidget.AppWidgetManager
import android.appwidget.AppWidgetProvider
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.provider.OpenableColumns
import android.util.Base64
import android.webkit.WebView
import android.widget.RemoteViews
import androidx.webkit.JavaScriptReplyProxy
import androidx.webkit.WebMessageCompat
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature
import org.json.JSONObject
import java.io.ByteArrayOutputStream
import java.util.ArrayDeque
import java.util.UUID

private const val CAPTURE = "app.cloudnotes.QUICK_CAPTURE"
private const val LIMIT = 8 * 1024 * 1024

/** Offers only data from OS share intents. The webview cannot supply a URI.
 * Keep files in the sender's provider until the user unlocks and accepts. */
class IncomingShare(private val activity: Activity) {
    private data class Offer(val id: String, val text: String, val uri: Uri?)
    private val queue = ArrayDeque<Offer>()
    private var listener: JavaScriptReplyProxy? = null
    private var reading = false

    fun bind(webView: WebView) {
        if (!WebViewFeature.isFeatureSupported(WebViewFeature.WEB_MESSAGE_LISTENER)) return
        val origins = setOf("https://tauri.localhost", "http://tauri.localhost")
        WebViewCompat.addWebMessageListener(webView, "cloudNotesShare", origins) { _, message, origin, main, reply ->
            if (!main || origin.toString().trimEnd('/') !in origins ||
                message.type != WebMessageCompat.TYPE_STRING) return@addWebMessageListener
            val current = queue.peek()
            when (message.data) {
                "watch" -> { listener = reply; notifyNext() }
                "pause" -> listener = null
                "done:${current?.id}" -> if (current != null) {
                    queue.remove()
                    notifyNext()
                }
                "read:${current?.id}" -> if (current?.uri != null && !reading) {
                    reading = true
                    Thread {
                        val result = try {
                            readFile(current.uri)
                        } catch (_: Exception) {
                            JSONObject().put("error", "无法读取分享文件，请确认读取权限及文件大小不超过 8 MB。")
                        }
                        activity.runOnUiThread {
                            reading = false
                            if (listener != null && queue.peek() == current) {
                                reply.postMessage(result.put("id", current.id).toString())
                            }
                        }
                    }.start()
                }
            }
        }
        offer(activity.intent)
    }

    @Suppress("DEPRECATION")
    fun offer(intent: Intent) {
        if (intent.action != Intent.ACTION_SEND && intent.action != CAPTURE) return
        if (intent.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY != 0) return
        val item = try {
            if (intent.action == CAPTURE) Offer(UUID.randomUUID().toString(), "", null)
            else {
                val text = intent.getCharSequenceExtra(Intent.EXTRA_TEXT)?.toString().orEmpty()
                val uri = intent.getParcelableExtra<Uri>(Intent.EXTRA_STREAM)
                if (text.length > 65536 || (text.isBlank() && uri == null)) return
                if (uri != null && (uri.scheme != "content" || uri.authority.isNullOrBlank() ||
                    intent.flags and Intent.FLAG_GRANT_READ_URI_PERMISSION == 0 ||
                    uri.authority!!.substringAfterLast('@').startsWith(activity.packageName))) return
                Offer(UUID.randomUUID().toString(), text, uri)
            }
        } catch (_: RuntimeException) { return }
        if (queue.size >= 8) return
        queue.add(item)
        if (queue.size == 1) notifyNext()
    }

    private fun notifyNext() {
        val item = queue.peek() ?: return
        listener?.postMessage(JSONObject().put("id", item.id).put("text", item.text)
            .put("file", item.uri != null).toString())
    }

    private fun readFile(uri: Uri): JSONObject {
        val resolver = activity.contentResolver
        val name = resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use {
            if (it.moveToFirst()) it.getString(0) else null
        } ?: "分享文件"
        val bytes = ByteArrayOutputStream()
        requireNotNull(resolver.openInputStream(uri)).use { stream ->
            val block = ByteArray(32768)
            while (true) {
                val length = stream.read(block)
                if (length < 0) break
                require(length > 0 && bytes.size() + length <= LIMIT)
                bytes.write(block, 0, length)
            }
        }
        return JSONObject().put("name", name.take(240))
            .put("mime", resolver.getType(uri) ?: "application/octet-stream")
            .put("data", Base64.encodeToString(bytes.toByteArray(), Base64.NO_WRAP))
    }
}

class CaptureWidget : AppWidgetProvider() {
    override fun onUpdate(context: Context, manager: AppWidgetManager, ids: IntArray) {
        val intent = context.packageManager.getLaunchIntentForPackage(context.packageName) ?: return
        intent.action = CAPTURE
        intent.addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP)
        val pending = PendingIntent.getActivity(context, 1, intent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
        val view = RemoteViews(context.packageName, app.cloudnotes.desktop.R.layout.capture_widget)
        view.setOnClickPendingIntent(app.cloudnotes.desktop.R.id.capture_note, pending)
        manager.updateAppWidget(ids, view)
    }
}
