package dev.lim.app

// Going through what agents finished, one at a time, and what a row's menu does.

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay

/** The agents that finished and were not looked at, the postponed ones last. */
@Composable
fun ColumnScope.CatchUp(store: Store) {
    val left = store.finished()
    BackHandler { store.catchUp(false) }
    TopBar("Finished", { store.catchUp(false) }) {
        if (!store.connected) Dim("Connecting…") else Dim("${left.size} left", Modifier.padding(end = 12.dp))
    }
    // This one and the next, so that going on does not wait.
    val near = left.take(2).map { it.id }
    LaunchedEffect(near) { store.peek(near) }
    DisposableEffect(Unit) { onDispose { store.peek(emptyList()) } }
    val node = left.firstOrNull()
    if (node == null) {
        val busy = store.rows.count { it.node.status == "running" }
        val working = when (busy) {
            0 -> ""
            1 -> " One agent is still working."
            else -> " $busy agents are still working."
        }
        Text("All read.$working", Modifier.padding(16.dp))
        return
    }
    key(node.id, node.turnsEnded) { Card(store, node) }
}

@Composable
private fun ColumnScope.Card(store: Store, node: Node) {
    val p = LocalPalette.current
    val detail = store.details[node.id]
    var replying by rememberSaveable { mutableStateOf(false) }
    Column(
        Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState()).padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Text(
            node.title, Modifier.fillMaxWidth().clickable { store.open(node.id) },
            style = MaterialTheme.typography.titleLarge,
        )
        if (detail == null || !detail.loaded) {
            Dim("Loading…")
        } else {
            val came = outcome(detail.json, detail.items.map { it.second })
            Dim(came.about)
            came.asked?.let {
                Text(
                    it, Modifier.fillMaxWidth().background(p.raised).padding(10.dp),
                    maxLines = 6, overflow = TextOverflow.Ellipsis,
                )
            }
            came.said?.let { Markdown(it) }
        }
        node.error?.let { Text(it, color = p.bad) }
    }
    HorizontalDivider(color = p.edge)
    if (replying) {
        BackHandler { replying = false }
        MessageBox(store, Slash(node.harness, node.cwd), Modifier.padding(8.dp)) {
            store.send(Commands.prompt(node.id, it))
            store.seen(node)
        }
        return
    }
    Row(Modifier.fillMaxWidth().padding(8.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Button({ store.archive(node) }, Modifier.weight(1f)) { Text("Archive") }
        OutlinedButton({ replying = true }, Modifier.weight(1f)) { Text("Reply") }
        OutlinedButton({ store.later(node) }, Modifier.weight(1f)) { Text("Later") }
    }
    TextButton({ store.seen(node) }, Modifier.fillMaxWidth()) { Text("Mark as read and go on") }
}

/** The row on the home screen that leads there. */
@Composable
fun FinishedRow(store: Store, count: Int) {
    val p = LocalPalette.current
    Row(
        Modifier.fillMaxWidth().clickable { store.catchUp(true) }.heightIn(min = 44.dp).padding(horizontal = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        StatusDot("idle", needed = false, unread = true)
        Text("$count finished", Modifier.weight(1f), style = MaterialTheme.typography.labelLarge)
        Dim("Go through them ›")
    }
    HorizontalDivider(color = p.edge)
}

/** ⋮ at the end of a row. */
@Composable
fun RowMenu(store: Store, node: Node) {
    var open by remember { mutableStateOf(false) }
    var naming by remember { mutableStateOf(false) }
    var choosing by remember { mutableStateOf(false) }
    val models = node.models
    Box {
        Box(
            Modifier.size(44.dp, 40.dp).clickable(onClickLabel = "Menu for ${node.title}") { open = true },
            contentAlignment = Alignment.Center,
        ) { Text("⋮", color = MaterialTheme.colorScheme.primary) }
        DropdownMenu(open, { open = false }) {
            DropdownMenuItem({ Text("Archive") }, { open = false; store.archive(node) })
            DropdownMenuItem({ Text("Rename") }, { open = false; naming = true })
            if (models.isNotEmpty()) {
                DropdownMenuItem({ Text("Change model") }, { open = false; choosing = true })
            }
        }
    }
    if (naming) {
        var name by remember { mutableStateOf(TextFieldValue(node.title, TextRange(node.title.length))) }
        AlertDialog(
            onDismissRequest = { naming = false },
            title = { Text("Rename") },
            text = { OutlinedTextField(name, { name = it }, focused(), singleLine = true) },
            confirmButton = {
                TextButton(
                    { naming = false; store.send(Commands.rename(node.id, name.text.trim())) },
                    enabled = name.text.isNotBlank(),
                ) { Text("Save") }
            },
            dismissButton = { TextButton({ naming = false }) { Text("Cancel") } },
        )
    }
    if (choosing) {
        AlertDialog(
            onDismissRequest = { choosing = false },
            title = { Text("Model") },
            text = {
                Column(Modifier.verticalScroll(rememberScrollState())) {
                    models.forEach {
                        TextButton({ choosing = false; store.send(Commands.setModel(node.id, it.id)) }) {
                            Text(it.label + if (it.id == node.model) "  ✓" else "")
                        }
                    }
                }
            },
            confirmButton = {},
            dismissButton = { TextButton({ choosing = false }) { Text("Cancel") } },
        )
    }
}

/** At the bottom for a few seconds after archiving. */
@Composable
fun UndoBar(store: Store) {
    val gone = store.archived ?: return
    val p = LocalPalette.current
    LaunchedEffect(gone) {
        delay(6000)
        store.forgetArchived(gone)
    }
    Row(
        Modifier.padding(12.dp).fillMaxWidth().background(p.ink).padding(start = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            "Archived “${gone.title}”", Modifier.weight(1f), color = p.surface,
            maxLines = 1, overflow = TextOverflow.Ellipsis,
        )
        TextButton({ store.restore(gone) }) { Text("Undo", color = p.surface) }
    }
}

/** A note that lands where the desktop's quick notes do. */
@Composable
fun QuickNote(store: Store, close: () -> Unit) {
    var text by rememberSaveable { mutableStateOf("") }
    TopBar("Quick note", close)
    Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        OutlinedTextField(text, { text = it }, focused().fillMaxWidth(), minLines = 6, maxLines = 14)
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Button({ store.send(Commands.quickNote(text.trim())); close() }, enabled = text.isNotBlank()) { Text("Save") }
            OutlinedButton(
                {
                    val note = text.trim()
                    store.send(Commands.quickNote(note)) { store.starting = Starting(it, note) }
                    close()
                },
                enabled = text.isNotBlank(),
            ) { Text("Save and start an agent") }
        }
    }
}

/** For a field that is written in as soon as it shows. */
@Composable
private fun focused(): Modifier {
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { focus.requestFocus() }
    return Modifier.focusRequester(focus)
}
