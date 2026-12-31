package dev.lim.app

// The home screen: what needs you, then the tree.

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.Button
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun AskCard(store: Store, ask: Ask, header: Boolean) {
    val p = LocalPalette.current
    Column(
        Modifier.fillMaxWidth().background(p.needBg).padding(horizontal = 12.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        if (header) {
            Text(
                store.node(ask.agent)?.title ?: "Agent",
                Modifier.fillMaxWidth().clickable { store.open(ask.agent) },
                color = p.need, style = MaterialTheme.typography.labelLarge,
            )
        }
        Markup(ask.title)
        ask.detail?.let { Text(it, style = Code, color = p.ink2) }
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                for (option in ask.options) {
                    val press = { store.send(Commands.choose(ask.id, option.id)) }
                    if (option.kind == "allow_once") {
                        Button(press, contentPadding = PaddingValues(horizontal = 12.dp)) { Text(option.label) }
                    } else {
                        OutlinedButton(press, contentPadding = PaddingValues(horizontal = 12.dp)) { Text(option.label) }
                    }
                }
        }
        if (ask.freeText) Composer("Answer") { store.send(Commands.reply(ask.id, it)) }
    }
    HorizontalDivider(color = p.edge)
}

@Composable
fun Home(store: Store) {
    var noting by rememberSaveable { mutableStateOf(false) }
    var opening by rememberSaveable { mutableStateOf(false) }
    var menu by remember { mutableStateOf(false) }
    var setting by rememberSaveable { mutableStateOf(false) }
    val p = LocalPalette.current
    store.starting?.let { asked ->
        BackHandler { store.starting = null }
        StartAgent(store, asked) { store.starting = null }
        return
    }
    if (setting) {
        BackHandler { setting = false }
        Settings(store) { setting = false }
        return
    }
    if (noting) {
        BackHandler { noting = false }
        QuickNote(store) { noting = false }
        return
    }
    if (opening) {
        BackHandler { opening = false }
        NewTerminal(store) { opening = false }
        return
    }
    TopBar("Lim", null) {
        if (!store.connected) Dim("Connecting…")
        TextButton({ noting = true }) { Text("+ Note") }
        TextButton({ store.starting = Starting(null, "") }) { Text("+ Agent") }
        Box {
            TextButton({ menu = true }) { Text("⋮") }
            DropdownMenu(menu, { menu = false }) {
                DropdownMenuItem({ Text("New terminal") }, { menu = false; opening = true })
                DropdownMenuItem({ Text("Settings for new agents") }, { menu = false; setting = true })
                DropdownMenuItem({ Text("Forget this server") }, { menu = false; store.unpair() })
            }
        }
    }
    val needed = store.asks.mapTo(HashSet()) { it.agent }
    LazyColumn(Modifier.fillMaxSize()) {
        if (store.asks.isNotEmpty()) {
            item(key = "needs") {
                Text(
                    "Needs you · ${store.asks.size}",
                    Modifier.fillMaxWidth().background(p.needBg).padding(horizontal = 12.dp, vertical = 6.dp),
                    color = p.need, style = MaterialTheme.typography.labelLarge,
                )
            }
            items(store.asks, key = { "ask:" + it.id }) { AskCard(store, it, header = true) }
        }
        val finished = store.finished().size
        if (finished > 0) item(key = "finished") { FinishedRow(store, finished) }
        val parents = store.rows.mapNotNullTo(HashSet()) { it.node.parent }
        items(visible(store.rows, store.collapsed), key = { it.node.id }) { (depth, node) ->
            Row(
                Modifier.fillMaxWidth().clickable { store.open(node.id) }.heightIn(min = 40.dp)
                    .padding(start = (4 + depth * 16).dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Box(
                    Modifier.size(32.dp, 36.dp).clickable(enabled = node.id in parents) { store.toggle(node.id) },
                    contentAlignment = Alignment.Center,
                ) {
                    if (node.id in parents) Dim(if (node.id in store.collapsed) "▸" else "▾")
                }
                val mark = p.mark(node.markColor)
                Text(node.markEmoji ?: icon(node.type), Modifier.width(22.dp), color = mark ?: p.ink3)
                Text(
                    node.title, Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.Ellipsis,
                    color = mark ?: Color.Unspecified,
                    fontWeight = if (store.unread(node)) FontWeight.SemiBold else null,
                )
                if (node.type == "terminal") endedTag(node)?.let { Dim(it) }
                else StatusDot(node.status, node.id in needed, store.unread(node))
                RowMenu(store, node)
            }
        }
        if (store.rows.isEmpty()) item { Dim("Nothing here yet.", Modifier.padding(16.dp)) }
    }
}
