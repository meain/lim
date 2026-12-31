package dev.lim.app

// HTML pages, drawn by a WebView under the same rules as on the desktop: script
// runs and loads over https; plain http, sockets, frames and form posts do not.

import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.webkit.WebResourceRequest
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.Toast
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.content.FileProvider
import java.io.File

private const val POLICY =
    "default-src https: data: blob: 'unsafe-inline' 'unsafe-eval'; " +
        "frame-src 'none'; object-src 'none'; form-action 'none'; base-uri 'none'"

/** The page with its policy ahead of anything it loads, and its doctype still first. */
fun withPolicy(html: String): String {
    val doctype = Regex("^\\s*<!doctype[^>]*>", RegexOption.IGNORE_CASE).find(html)?.value.orEmpty()
    return doctype + "<meta http-equiv=\"Content-Security-Policy\" content=\"$POLICY\">" + html.substring(doctype.length)
}

/** A page, with ways to load it again, read its source and open it elsewhere. */
@Composable
fun ColumnScope.Page(title: String, html: String) {
    val context = LocalContext.current
    var source by rememberSaveable { mutableStateOf(false) }
    var loads by remember { mutableIntStateOf(0) }
    Row(Modifier.fillMaxWidth().padding(horizontal = 4.dp), horizontalArrangement = Arrangement.End) {
        LinkButton({ source = !source }) { Labelled(R.drawable.ic_code, if (source) "Page" else "Source") }
        LinkButton({ loads++ }, enabled = !source) { Labelled(R.drawable.ic_refresh_cw, "Reload") }
        LinkButton({ openInBrowser(context, title, html) }) { Labelled(R.drawable.ic_external_link, "Browser") }
    }
    HorizontalDivider(color = LocalPalette.current.line)
    if (source) {
        // A piece at a time, as a page can be very long.
        val lines = remember(html) { html.lines().flatMap { it.chunked(2000).ifEmpty { listOf("") } } }
        SelectionContainer(Modifier.weight(1f).fillMaxWidth()) {
            LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(12.dp)) {
                items(lines.size) { Text(lines[it], style = Code) }
            }
        }
    } else {
        key(loads) { PageView(html, Modifier.weight(1f).fillMaxWidth()) }
    }
}

/** Hands the page to a browser as a file, under the same policy. */
private fun openInBrowser(context: Context, title: String, html: String) {
    val dir = File(context.cacheDir, "pages").apply { mkdirs() }
    val name = title.replace(Regex("[^A-Za-z0-9._-]+"), "-").take(40).ifEmpty { "page" }
    val file = File(dir, "$name.html").apply { writeText(withPolicy(html)) }
    val uri = FileProvider.getUriForFile(context, context.packageName + ".files", file)
    val view = Intent(Intent.ACTION_VIEW).setDataAndType(uri, "text/html")
        .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
    try {
        context.startActivity(view)
    } catch (_: ActivityNotFoundException) {
        Toast.makeText(context, "No app opens this page", Toast.LENGTH_SHORT).show()
    }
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
