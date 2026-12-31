package dev.lim.app

// What is pinned, as cards: widgets drawn, the rest to be opened.

import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp

@Composable
fun ColumnScope.Dashboard(store: Store) {
    TopBar("Dashboard", { store.page = null }, trailing = { NeedsPill(store) { nextNeeding(store.asks, null)?.let(store::open) } })
    val pinned = store.rows.map { it.node }.filter { it.pinned }
    Column(
        Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState()).padding(12.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        if (pinned.isEmpty()) Dim("Nothing is pinned. Pin a widget from its ⋮ menu to have it here.")
        for (node in pinned) Tinted(store.tint(node.id)) { Card(store, node) }
    }
}

@Composable
private fun Card(store: Store, node: Node) {
    val p = LocalPalette.current
    Column(Modifier.fillMaxWidth().border(1.dp, p.edge, MaterialTheme.shapes.large).padding(12.dp)) {
        Row(
            Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Row(
                Modifier.weight(1f).clickable { store.open(node.id) }.padding(vertical = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Glyph(kindIcon(node), p.ink3, 16.dp)
                Text(
                    node.title, Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.Ellipsis,
                    style = MaterialTheme.typography.titleSmall,
                )
                widgetOwner(store.allRows, node.id)?.takeIf { it.id != node.id }?.let {
                    Text(it.title, color = p.ink3, maxLines = 1, style = MaterialTheme.typography.bodySmall)
                }
            }
            GlyphButton(R.drawable.ic_ellipsis_vertical, "Menu for ${node.title}", p.ink3, size = 16.dp) {
                store.over = Over.Menu(node.id)
            }
        }
        if (node.type == "widget") {
            Column(Modifier.padding(top = 8.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) { Widget(store, node) }
        } else {
            Text("Tap to open.", Modifier.clickable { store.open(node.id) }.padding(vertical = 6.dp), color = p.ink2)
        }
    }
}
