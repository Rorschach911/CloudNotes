package app.cloudnotes.mobile.layout

import android.app.Activity
import android.view.View
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat

/** Keep the whole WebView, including fixed controls and dialogs, inside the usable window. */
object SafeArea {
    fun bind(activity: Activity) {
        // Wry calls onWebViewCreate before setContentView, so the WebView has no parent yet.
        val content = requireNotNull(activity.findViewById<View>(android.R.id.content))
        val types = WindowInsetsCompat.Type.systemBars() or
            WindowInsetsCompat.Type.displayCutout() or
            WindowInsetsCompat.Type.mandatorySystemGestures() or
            WindowInsetsCompat.Type.ime()
        ViewCompat.setOnApplyWindowInsetsListener(content) { view, insets ->
            // getInsets takes the maximum on each edge, including where IME and navigation overlap.
            val safe = insets.getInsets(types)
            view.setPadding(safe.left, safe.top, safe.right, safe.bottom)
            // The parent already resized the viewport. Do not apply the same insets again in CSS.
            WindowInsetsCompat.CONSUMED
        }
        ViewCompat.requestApplyInsets(content)
    }
}
