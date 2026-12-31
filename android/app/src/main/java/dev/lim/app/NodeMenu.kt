package dev.lim.app

// Everything that can be done to a node, and what is asked before some of it.

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

private val Colors = listOf("red", "green", "purple", "teal", "pink")
private val Emoji = listOf("\u2b50", "\ud83d\udd25", "\ud83d\ude80", "\ud83d\udca1", "\ud83d\udc1b", "\u23f8\ufe0f", "\u2753", "\u2705")

/** The sheet or dialog that is up, if any. */
@Composable
fun Overlays(store: Store) {
    val over = store.over ?: return
    val close = { store.over = null }
    if (over is Over.NewNote) {
        Prompt("New note", "", "Create", close) { title ->
            over.parent?.let(store::unfold)
            store.send(Commands.newNote(over.parent, title), created = store::open)
        }
        return
    }
    val id = when (over) {
        is Over.Menu -> over.node
        is Over.Rename -> over.node
        is Over.Move -> over.node
        is Over.Emoji -> over.node
        is Over.Model -> over.node
        is Over.Mode -> over.node
        is Over.Details -> over.node
        is Over.Delete -> over.node
        is Over.Archive -> over.node
        is Over.NewNote -> return
    }
    // Gone meanwhile, on another device.
    val node = store.node(id) ?: return
    Tinted(store.tint(id)) {
        when (over) {
            is Over.Menu -> NodeSheet(store, node, close)
            is Over.Move -> MoveSheet(store, node, close)
            is Over.Rename -> Prompt("Rename", node.title, "Save", close) { store.send(Commands.rename(id, it)) }
            is Over.Emoji -> Prompt("Mark with an emoji", "", "Mark", close) {
                store.send(Commands.setMark(id, node.markColor, it, node.done))
            }
            is Over.Model -> Choose("Model", node.models, node.model, close) { store.send(Commands.setModel(id, it)) }
            is Over.Mode -> Choose("Mode", node.modes, node.mode, close) { store.send(Commands.setMode(id, it)) }
            is Over.Details -> DetailsSheet(store, node, close)
            is Over.Delete -> {
                val inside = store.allRows.any { it.node.parent == id }
                Confirm(
                    "Delete “${node.title}”" + (if (inside) " and everything in it?" else "?"),
                    "This cannot be undone.", "Delete", close, bad = true,
                ) { store.delete(node) }
            }
            is Over.Archive -> Confirm(
                "Archive “${node.title}” and stop what is running?",
                "Undo brings it back, but does not start it again.", "Archive", close,
            ) { store.archiveNow(node) }
            is Over.NewNote -> {}
        }
    }
}

/** A title to type, or anything as short. */
@Composable
private fun Prompt(title: String, start: String, label: String, close: () -> Unit, done: (String) -> Unit) {
    var text by remember { mutableStateOf(TextFieldValue(start, TextRange(start.length))) }
    AlertDialog(
        onDismissRequest = close,
        title = { Text(title, style = MaterialTheme.typography.titleMedium) },
        text = { OutlinedTextField(text, { text = it }, focused(), singleLine = true) },
        confirmButton = {
            LinkButton({ close(); done(text.text.trim()) }, enabled = text.text.isNotBlank()) { Text(label) }
        },
        dismissButton = { LinkButton(close) { Text("Cancel") } },
    )
}

@Composable
fun Confirm(
    title: String, hint: String, label: String, close: () -> Unit, bad: Boolean = false, done: () -> Unit,
) {
    AlertDialog(
        onDismissRequest = close,
        title = { Text(title, style = MaterialTheme.typography.titleMedium) },
        text = { Text(hint) },
        confirmButton = {
            LinkButton({ close(); done() }) { Text(label, color = if (bad) LocalPalette.current.bad else Color.Unspecified) }
        },
        dismissButton = { LinkButton(close) { Text("Keep it") } },
    )
}

@Composable
private fun Choose(title: String, choices: List<Option>, picked: String?, close: () -> Unit, pick: (String) -> Unit) {
    AlertDialog(
        onDismissRequest = close,
        title = { Text(title, style = MaterialTheme.typography.titleMedium) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState())) {
                choices.forEach {
                    Entry(it.label, if (it.id == picked) R.drawable.ic_check else null) { close(); pick(it.id) }
                }
            }
        },
        confirmButton = {},
        dismissButton = { LinkButton(close) { Text("Cancel") } },
    )
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun Sheet(title: String, close: () -> Unit, content: @Composable () -> Unit) {
    val p = LocalPalette.current
    ModalBottomSheet(
        onDismissRequest = close,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        shape = MaterialTheme.shapes.extraLarge,
        containerColor = p.surface,
        tonalElevation = 0.dp,
        dragHandle = null,
    ) {
        Text(
            title, Modifier.padding(horizontal = 16.dp, vertical = 12.dp), maxLines = 2,
            overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.titleSmall,
        )
        HorizontalDivider(color = p.line)
        Column(Modifier.verticalScroll(rememberScrollState()).padding(bottom = 8.dp)) { content() }
    }
}

@Composable
private fun Entry(label: String, icon: Int?, bad: Boolean = false, press: () -> Unit) {
    val p = LocalPalette.current
    Row(
        Modifier.fillMaxWidth().clickable(onClick = press).heightIn(min = 44.dp).padding(horizontal = 16.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Box(Modifier.size(18.dp)) { if (icon != null) Glyph(icon, if (bad) p.bad else p.ink2, 18.dp) }
        Text(label, color = if (bad) p.bad else p.ink, style = MaterialTheme.typography.bodyLarge)
    }
}

@Composable
private fun Divide() = HorizontalDivider(Modifier.padding(vertical = 4.dp), color = LocalPalette.current.line)

/** The row menu of the desktop, with what it offers on a row's "+". */
@Composable
private fun NodeSheet(store: Store, node: Node, close: () -> Unit) {
    val id = node.id
    // Some entries close the sheet, others open the next thing.
    fun then(action: () -> Unit) = { close(); action() }
    fun ask(over: Over) = { store.over = over }
    Sheet(node.title, close) {
        Entry("Rename", R.drawable.ic_pencil, press = ask(Over.Rename(id)))
        Entry("Move to…", R.drawable.ic_folder_input, press = ask(Over.Move(id)))
        // These stay up, to be pressed again.
        if (moveIndex(store.allRows, id, true, store.showArchived) != null) {
            Entry("Move up", R.drawable.ic_arrow_up) { store.move(node, up = true) }
        }
        if (moveIndex(store.allRows, id, false, store.showArchived) != null) {
            Entry("Move down", R.drawable.ic_arrow_down) { store.move(node, up = false) }
        }
        if (node.pinned) Entry("Unpin", R.drawable.ic_pin_off, press = then { store.send(Commands.setPinned(id, false)) })
        else Entry("Pin to dashboard", R.drawable.ic_pin, press = then { store.send(Commands.setPinned(id, true)) })
        val archived = id in archivedIds(store.allRows)
        if (holdsNodes(node) && !archived) {
            Divide()
            Entry("New note inside", R.drawable.ic_notebook_text, press = ask(Over.NewNote(id)))
            Entry("Start an agent inside", R.drawable.ic_bot, press = then {
                store.unfold(id)
                store.starting = Starting(id, "")
            })
            Entry("New terminal inside", R.drawable.ic_square_terminal, press = then {
                store.unfold(id)
                store.shell = NewShell(id)
            })
        }
        val ended = node.type == "terminal" && endedTag(node) != null
        if (node.type == "agent" && !archived || ended) {
            Divide()
            if (node.type == "agent") {
                if (canStop(node.status)) Entry("Stop the agent", R.drawable.ic_square, press = then { store.send(Commands.interrupt(id)) })
                if (canResume(node.status)) Entry("Resume the agent", R.drawable.ic_play, press = then { store.send(Commands.resume(id)) })
                if (node.models.isNotEmpty()) Entry("Change model", R.drawable.ic_cpu, press = ask(Over.Model(id)))
                if (node.modes.isNotEmpty()) {
                    Entry("Change mode", R.drawable.ic_sliders_horizontal, press = ask(Over.Mode(id)))
                }
            }
            if (ended) Entry("Start again", R.drawable.ic_refresh_cw, press = then { store.send(Commands.restartTerminal(id)) })
        }
        Divide()
        Marks(store, node, close)
        Divide()
        Entry(if (node.done) "Not done" else "Mark done", R.drawable.ic_check, press = then {
            store.send(Commands.setMark(id, node.markColor, node.markEmoji, !node.done))
        })
        // What is inside something archived comes back with it, not by itself.
        if (node.archived) Entry("Restore", R.drawable.ic_archive_restore, press = then { store.restore(node) })
        else if (!archived) Entry("Archive", R.drawable.ic_archive, press = then { store.archive(node) })
        Entry("Delete", R.drawable.ic_trash, bad = true, press = ask(Over.Delete(id)))
    }
}

/** What runs an agent, where, and what it has used. Model and mode change from here. */
@Composable
private fun DetailsSheet(store: Store, node: Node, close: () -> Unit) {
    val p = LocalPalette.current
    @Composable
    fun Line(name: String, value: String, press: (() -> Unit)? = null) {
        Row(
            Modifier.fillMaxWidth().then(if (press != null) Modifier.clickable(onClick = press) else Modifier)
                .heightIn(min = 44.dp).padding(horizontal = 16.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text(name, Modifier.width(72.dp), color = p.ink3, style = MaterialTheme.typography.bodySmall)
            Text(value, Modifier.weight(1f), style = MaterialTheme.typography.bodyLarge)
            if (press != null) Glyph(R.drawable.ic_chevron_right, p.ink3, 16.dp)
        }
    }
    val spent = store.allRows.sumOf { it.node.cost ?: 0.0 }
    Sheet(node.title, close) {
        Line("Agent", node.harnessLabel)
        if (node.models.isNotEmpty() || node.model != null) {
            Line(
                "Model", node.model?.let { labelOf(node.models, it) } ?: "Its own",
                if (node.models.isEmpty()) null else ({ store.over = Over.Model(node.id) }),
            )
        }
        if (node.modes.isNotEmpty() || node.mode != null) {
            Line(
                "Mode", node.mode?.let { labelOf(node.modes, it) } ?: "Its own",
                if (node.modes.isEmpty()) null else ({ store.over = Over.Mode(node.id) }),
            )
        }
        node.effort?.let { Line("Effort", labelOf(node.efforts, it)) }
        Line("Folder", node.cwd)
        node.contextUsed?.let { Line("Context", "$it% used") }
        node.cost?.let { Line("Cost", dollars(it)) }
        if (spent > 0) Line("All agents", dollars(spent))
    }
}

/** The swatches and emoji; a colour leaves the emoji, and clearing takes both. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun Marks(store: Store, node: Node, close: () -> Unit) {
    val p = LocalPalette.current
    fun mark(color: String?, emoji: String?) {
        close()
        store.send(Commands.setMark(node.id, color, emoji, node.done))
    }
    @Composable
    fun Cell(says: String, picked: Boolean, press: () -> Unit, content: @Composable () -> Unit) {
        Box(
            Modifier.size(42.dp).clip(Flat).background(if (picked) p.sel else Color.Transparent)
                .clickable(onClickLabel = says, onClick = press),
            contentAlignment = Alignment.Center,
        ) { content() }
    }
    Column(Modifier.padding(horizontal = 10.dp)) {
        FlowRow {
            for (color in Colors) {
                Cell("Mark $color", node.markColor == color, { mark(color, node.markEmoji) }) {
                    Box(Modifier.size(18.dp).background(p.mark(color)!!, CircleShape))
                }
            }
            Cell("Clear the mark", false, { mark(null, null) }) { Glyph(R.drawable.ic_x, p.ink3, 18.dp) }
        }
        FlowRow {
            for (emoji in Emoji) {
                Cell("Mark $emoji", node.markEmoji == emoji, { mark(node.markColor, emoji) }) { Text(emoji, fontSize = 18.sp) }
            }
            Cell("Another emoji", false, { store.over = Over.Emoji(node.id) }) { Glyph(R.drawable.ic_ellipsis_vertical, p.ink2, 18.dp) }
        }
    }
}

/** Where to move it to. */
@Composable
private fun MoveSheet(store: Store, node: Node, close: () -> Unit) {
    var query by remember { mutableStateOf("") }
    val targets = moveTargets(store.allRows, node.id)
    val shown = if (query.isBlank()) targets else search(targets, query)
    fun to(parent: String?) {
        close()
        store.moveUnder(node, parent)
    }
    Sheet("Move “${node.title}” to", close) {
        OutlinedTextField(
            query, { query = it }, Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp),
            placeholder = { Text("Search") }, singleLine = true,
        )
        if (query.isBlank()) Entry("Top level", if (node.parent == null) R.drawable.ic_check else null) { to(null) }
        for ((depth, target) in shown) {
            Box(Modifier.padding(start = (14 * depth).dp)) {
                Entry(target.title, if (node.parent == target.id) R.drawable.ic_check else kindIcon(target)) { to(target.id) }
            }
        }
    }
}
