package dev.lim.app

// One open node: a view for each kind.

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp

@Composable
fun ColumnScope.NodeScreen(store: Store, id: String) = Tinted(store.tint(id)) {
    val node = store.node(id)
    val detail = store.details[id]
    TopBar(
        node?.title ?: "", { store.close(id) }, filled = true,
        sub = node?.takeIf { it.type == "agent" }?.let { n -> n.models.firstOrNull { it.id == n.model }?.label ?: n.model },
        lead = { fg ->
            if (node?.type == "agent") StatusDot(node.status, store.asks.any { it.agent == id }, store.unread(node), fg)
            else if (node != null) Glyph(kindIcon(node), fg, 16.dp)
        },
        trailing = { fg ->
            if (!store.connected) Text("Connecting…", color = fg, style = MaterialTheme.typography.bodySmall)
            NeedsPill(store) { nextNeeding(store.asks, id)?.let(store::open) }
            if (node != null) GlyphButton(R.drawable.ic_ellipsis_vertical, "Menu", fg) { store.over = Over.Menu(id) }
        },
    )
    if (node == null || detail == null) return@Tinted
    when (node.type) {
        "agent" -> Agent(store, node, detail)
        "widget" -> Scroll { Widget(store, node) }
        "terminal" -> Terminal(store, node, detail)
        // A page scrolls itself. Until its text is here, it is shown like the rest.
        else -> if (node.isPage && detail.json.optJSONObject("note") != null) {
            PageView(detail.json.getJSONObject("note").getString("markdown"), Modifier.weight(1f).fillMaxWidth())
        } else {
            Plain(store, node, detail)
        }
    }
}

@Composable
fun ColumnScope.Plain(store: Store, node: Node, detail: Detail) {
    Scroll {
        when (node.type) {
            "file" -> Text(node.kind.optString("path"), style = Code)
            "artifact" -> Dim(node.kind.optString("mime") + " · " + node.kind.optString("blob"))
        }
        Note(store, node, detail)
    }
}

@Composable
fun ColumnScope.Scroll(content: @Composable ColumnScope.() -> Unit) {
    Column(
        Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState()).padding(12.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
        content = content,
    )
}
