package dev.lim.app

// HTML pages, drawn by a WebView under the same rules as on the desktop: script
// runs and loads over https; plain http, sockets, frames and form posts do not.

import android.content.Intent
import android.webkit.WebResourceRequest
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.viewinterop.AndroidView

private const val POLICY =
    "default-src https: data: blob: 'unsafe-inline' 'unsafe-eval'; " +
        "frame-src 'none'; object-src 'none'; form-action 'none'; base-uri 'none'"

/** The page with its policy ahead of anything it loads, and its doctype still first. */
fun withPolicy(html: String): String {
    val doctype = Regex("^\\s*<!doctype[^>]*>", RegexOption.IGNORE_CASE).find(html)?.value.orEmpty()
    return doctype + "<meta http-equiv=\"Content-Security-Policy\" content=\"$POLICY\">" + html.substring(doctype.length)
}

@Composable
fun PageView(html: String, modifier: Modifier) {
    AndroidView(
        factory = { context ->
            WebView(context).apply {
                settings.javaScriptEnabled = true
                settings.allowFileAccess = false
                settings.allowContentAccess = false
                webViewClient = object : WebViewClient() {
                    // A page stays where it is; a tapped link opens outside the app.
                    override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean {
                        val url = request.url
                        if (request.hasGesture() && url.scheme in listOf("https", "http", "mailto")) {
                            runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, url)) }
                        }
                        return true
                    }
                }
            }
        },
        update = { view ->
            // Only a new page is loaded, or its state would be lost on every redraw.
            if (view.tag != html) {
                view.tag = html
                view.loadDataWithBaseURL(null, withPolicy(html), "text/html", "utf-8", null)
            }
        },
        onRelease = { it.destroy() },
        modifier = modifier,
    )
}
