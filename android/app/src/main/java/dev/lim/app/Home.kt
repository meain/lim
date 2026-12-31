package dev.lim.app

// The home screen: what needs you, then the tree.

import androidx.activity.compose.BackHandler
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.draw.drawBehind
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.produceState
import androidx.compose.foundation.lazy.rememberLazyListState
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
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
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
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** A question: [header] is for the home screen, where it says who asks. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun AskCard(store: Store, ask: Ask, header: Boolean) {
    val p = LocalPalette.current
    Column(
        Modifier.fillMaxWidth().background(p.needBg)
            .drawBehind { if (!header) drawRect(p.needDot, size = Size(size.width, 3.dp.toPx())) }
            .padding(horizontal = 14.dp, vertical = 10.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        if (header) {
            Column(Modifier.fillMaxWidth().clickable { store.open(ask.agent) }) {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    StatusDot("waiting", needed = true)
                    Markup(ask.title, style = MaterialTheme.typography.bodyLarge.copy(fontWeight = FontWeight.Medium))
                }
                Text(
                    (store.node(ask.agent)?.title ?: "Agent") + ", " + age(ask.at, System.currentTimeMillis()),
                    Modifier.padding(start = 20.dp), color = p.ink2, maxLines = 1, overflow = TextOverflow.Ellipsis,
                    style = MaterialTheme.typography.bodySmall,
                )
            }
        } else {
            Markup(ask.title, style = MaterialTheme.typography.bodyLarge.copy(fontWeight = FontWeight.Medium))
        }
        ask.detail?.let { Text(it, style = Code, color = p.ink2, maxLines = 12, overflow = TextOverflow.Ellipsis) }
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            for (option in ask.options) {
                val press = { store.send(Commands.choose(ask.id, option.id)) }
                if (option.kind == "allow_once") FlatButton(press) { Text(option.label) }
                else SecondaryButton(press) { Text(option.label) }
            }
        }
        if (ask.freeText) Composer("Answer") { store.send(Commands.reply(ask.id, it)) }
    }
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
    val list = rememberLazyListState()
    val scope = rememberCoroutineScope()
    // Ages and the last hour move on by themselves.
    val now by produceState(System.currentTimeMillis(), store.rows) {
        while (true) {
            value = System.currentTimeMillis()
            delay(30_000)
        }
    }
    TopBar("Lim", null, trailing = { fg ->
        if (!store.connected) Dim("Connecting…")
        NeedsPill(store) { scope.launch { list.animateScrollToItem(0) } }
        LinkButton({ noting = true }) { Action(R.drawable.ic_notebook_pen, "Note", fg) }
        LinkButton({ store.starting = Starting(null, "") }) { Action(R.drawable.ic_plus, "Agent", fg) }
        Box {
            GlyphButton(R.drawable.ic_ellipsis_vertical, "Menu", p.ink2) { menu = true }
            Menu(menu, { menu = false }) {
                DropdownMenuItem({ Text("New terminal") }, { menu = false; opening = true })
                DropdownMenuItem({ Text("Settings for new agents") }, { menu = false; setting = true })
                DropdownMenuItem({ Text("Forget this server") }, { menu = false; store.unpair() })
            }
        }
    })
    val needed = store.asks.mapTo(HashSet()) { it.agent }
    fun state(node: Node) = stateOf(node, node.id in needed, store.unread(node))
    val parents = store.rows.mapNotNullTo(HashSet()) { it.node.parent }
    val done = done(store.rows)
    val visible = visible(store.rows, store.collapsed)
    val tree = visible.mapIndexed { i, row ->
        val id = row.node.id
        val folded = if (id in parents) id in store.collapsed else null
        // A folded row speaks for what it hides.
        val (hidden, inside) = if (folded == true) folded(store.rows, id, ::state) else 0 to null
        Shown(
            row, folded, listOfNotNull(state(row.node), inside).maxOrNull(), hidden, id in done,
            last = visible.getOrNull(i + 1)?.depth.let { it == null || it == 0 },
        )
    }
    LazyColumn(Modifier.fillMaxSize(), state = list) {
        item(key = "needs") {
            if (store.asks.isEmpty()) {
                Dim("Nothing needs you", Modifier.padding(horizontal = 16.dp, vertical = 10.dp))
                HorizontalDivider(color = p.line)
            }
        }
        items(store.asks, key = { "ask:" + it.id }) { AskCard(store, it, header = true) }
        val finished = store.finished().size
        if (finished > 0) item(key = "finished") { FinishedRow(store, finished) }
        items(tree, key = { it.row.node.id }) { TreeRow(store, it, now) }
        if (store.rows.isEmpty()) item { Dim("Nothing here yet.", Modifier.padding(16.dp)) }
    }
}

@Composable
private fun Action(icon: Int, label: String, color: Color) {
    Glyph(icon, color, 16.dp)
    Text(label, Modifier.padding(start = 4.dp), color = color)
}
