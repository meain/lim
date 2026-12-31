package dev.lim.app

// A note: reading, writing and margin comments.

import android.os.SystemClock
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.Checkbox
import androidx.compose.material3.FilterChip
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import kotlinx.coroutines.delay
import org.json.JSONObject
import uniffi.lim_ffi.NoteUnit
import uniffi.lim_ffi.UnitKind
import uniffi.lim_ffi.markdownUnit
import uniffi.lim_ffi.placeComment

/** Note text with its comments. Tap a paragraph to comment on it. */
@Composable
fun Note(store: Store, node: Node, detail: Detail) {
    val p = LocalPalette.current
    val note = detail.json.optJSONObject("note")
    if (note == null) {
        Dim(
            when {
                !detail.loaded -> "Loading…"
                node.type == "file" || node.type == "artifact" -> "The server sends no content for this."
                else -> "Empty."
            },
        )
        return
    }
    val markdown = note.getString("markdown")
    // Source files and plain text are shown as they are.
    val prose = when (node.type) {
        "file" -> node.kind.optString("path").endsWith(".md")
        "artifact" -> node.kind.optString("mime") == "text/markdown"
        else -> true
    }
    if (!prose) {
        SelectionContainer(Modifier.horizontalScroll(rememberScrollState())) {
            Text(markdown, style = Code, softWrap = false)
        }
        return
    }
    val writing = store.writing(node.id) ?: return
    // Read so that a change of the draft draws this again.
    var typed by remember(node.id) { mutableIntStateOf(0) }
    val view = remember(node.id, markdown, writing.version, typed) { writing.draft.view() }
    val text = remember(view) { writing.draft.text() }
    val editable = node.type == "note"
    val at = view.at?.toInt() ?: -1
    val comments = detail.json.optJSONArray("comments").objects().filter { !it.optBoolean("resolved") }
    var picked by rememberSaveable(node.id) { mutableIntStateOf(-1) }
    val placed = comments.groupBy { c ->
        val anchor = c.getJSONObject("anchor")
        placeComment(text, anchor.optString("quote"), anchor.optLong("start").toULong())?.toInt() ?: -1
    }
    // A second after the last change; Store saves again what came after that.
    LaunchedEffect(typed) {
        if (typed > 0) {
            delay(1000)
            store.save(node.id)
        }
    }
    // Leaving the app or the screen saves too.
    DisposableEffect(node.id) { onDispose { store.save(node.id) } }
    LifecycleEventEffect(Lifecycle.Event.ON_PAUSE) { store.save(node.id) }
    fun change(then: () -> Unit) {
        then()
        writing.version++
        typed++
    }
    fun write(i: Int) {
        picked = -1
        writing.draft.begin(i.toUInt())
        writing.version++
    }
    fun stop() {
        writing.composing = false
        writing.draft.leave()
        writing.version++
        store.save(node.id)
        store.catchUp(node.id)
    }
    BackHandler(at >= 0) { stop() }
    if (view.units.isEmpty() && editable) LinkButton({ write(0) }) { Text("Write") }
    view.units.forEachIndexed { i, unit ->
        if (i == at) {
            UnitField(writing, unit, { typed++ }) { stop() }
        } else {
            UnitView(
                unit,
                Modifier.fillMaxWidth().background(if (picked == i) p.sel else p.surface).clickable { picked = if (picked == i) -1 else i },
            ) {
                if (editable) {
                    change { writing.draft.tick(i.toUInt()) }
                    store.save(node.id)
                }
            }
        }
        view.clashes.forEachIndexed { n, clash ->
            if (clash.unit.toInt() == i) {
                Column(Modifier.fillMaxWidth().background(p.raised).padding(8.dp)) {
                    Dim(if (clash.theirs.isBlank()) "Someone else deleted this meanwhile" else "Meanwhile changed to")
                    if (clash.theirs.isNotBlank()) Text(clash.theirs)
                    Row {
                        LinkButton({ change { writing.draft.resolve(n.toUInt(), true) } }) { Text("Use theirs") }
                        LinkButton({ change { writing.draft.resolve(n.toUInt(), false) } }) { Text("Keep mine") }
                    }
                }
            }
        }
        placed[i]?.forEach { Comment(store, node.id, it) }
        if (picked == i && at < 0) {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                if (editable) FlatButton({ write(i) }) { Text("Edit") }
                CopyMenu(unit.source)
            }
            NewComment(store, node, note.getLong("revision"), unit) { picked = -1 }
        }
    }
    placed[-1]?.let { lost ->
        Dim("On text that has since changed")
        lost.forEach { Comment(store, node.id, it) }
    }
}

/** The unit being written in, as its source. */
@Composable
private fun UnitField(writing: Writing, unit: NoteUnit, typed: () -> Unit, done: () -> Unit) {
    val draft = writing.draft
    fun now() = TextFieldValue(draft.value(), TextRange(draft.caret().toInt()))
    var field by remember(writing.version) { mutableStateOf(now()) }
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { focus.requestFocus() }
    // The field alone scrolls above the keyboard; the buttons under it must too.
    val whole = remember { BringIntoViewRequester() }
    val keyboard = WindowInsets.ime.getBottom(LocalDensity.current)
    LaunchedEffect(keyboard, field.text) {
        delay(100)
        whole.bringIntoView()
    }
    val raw = unit.kind is UnitKind.Fence || unit.kind is UnitKind.Table || unit.kind is UnitKind.Code
    val type = MaterialTheme.typography
    val level = (unit.kind as? UnitKind.Heading)?.level?.toInt()
    /** A change made by a button: the field takes the draft's text and caret. */
    fun press(change: () -> Unit) {
        change()
        writing.composing = false
        writing.version++
        typed()
    }
    fun caret() = field.selection.end.toUInt()
    val style = when {
        raw -> Code
        level == 1 -> type.titleLarge
        level == 2 -> type.titleMedium
        level != null -> type.titleSmall
        else -> type.bodyLarge
    }
    Column(Modifier.fillMaxWidth().bringIntoViewRequester(whole)) {
        OutlinedTextField(
            field,
            { next ->
                val before = field
                field = next
                writing.composing = next.composition != null
                if (next.text != before.text) {
                    val caret = next.selection.end
                    val newline = next.text.length == before.text.length + 1 && next.text.getOrNull(caret - 1) == '\n'
                    if (!newline || !draft.enter((caret - 1).toUInt())) {
                        draft.typed(next.text, caret.toUInt(), SystemClock.uptimeMillis().toULong())
                    }
                    // A new paragraph or item: the field moves there.
                    if (draft.value() != next.text) {
                        writing.composing = false
                        writing.version++
                    }
                    typed()
                }
            },
            Modifier.fillMaxWidth().focusRequester(focus)
                // Of a keyboard that sends keys; the button below is for the rest.
                .onPreviewKeyEvent {
                    val join = it.type == KeyEventType.KeyDown && it.key == Key.Backspace &&
                        field.selection.collapsed && field.selection.start == 0
                    if (join) press { draft.backspace(0u) }
                    join
                },
            textStyle = style,
        )
        val tint = LocalPalette.current.ink2
        Row(verticalAlignment = Alignment.CenterVertically) {
            GlyphButton(R.drawable.ic_undo_2, "Undo", tint) { press { draft.undo() } }
            GlyphButton(R.drawable.ic_redo_2, "Redo", tint) { press { draft.redo() } }
            if (unit.kind is UnitKind.Item) {
                GlyphButton(R.drawable.ic_list_indent_decrease, "Outdent", tint) { press { draft.indent(caret(), true) } }
                GlyphButton(R.drawable.ic_list_indent_increase, "Indent", tint) { press { draft.indent(caret(), false) } }
            }
            GlyphButton(R.drawable.ic_delete, "Join with the one above", tint) { press { draft.backspace(0u) } }
            Spacer(Modifier.weight(1f))
            FlatButton(done) { Text("Done") }
        }
    }
}

/** One unit of a note. [tick] turns its checkbox over. */
@Composable
private fun UnitView(unit: NoteUnit, modifier: Modifier, tick: () -> Unit) {
    val done = unit.done
    Row(modifier.padding(start = (unit.depth.toInt() * 20).dp, top = 2.dp, bottom = 2.dp), verticalAlignment = Alignment.Top) {
        if (done != null) Checkbox(done, { tick() }, Modifier.size(32.dp))
        Column(Modifier.weight(1f).padding(top = if (done != null) 4.dp else 0.dp)) {
            if (unit.kind is UnitKind.Code) {
                CodeView("", unit.source.trimIndent())
            } else {
                val blocks = remember(unit.source, unit.number) { markdownUnit(unit.source, unit.number) }
                // The checkbox stands where the marker would.
                Blocks(
                    if (done == null) blocks
                    else blocks.map { it.copy(marker = null, depth = if (it.depth > 0u) it.depth - 1u else 0u) },
                )
            }
        }
    }
}

@Composable
private fun NewComment(store: Store, node: Node, revision: Long, block: NoteUnit, close: () -> Unit) {
    val agents = store.rows.map { it.node }.filter { it.type == "agent" }
    // The likely reader: an agent under the note, else one beside it.
    var to by rememberSaveable {
        val likely = agents.firstOrNull { it.parent == node.id }
            ?: agents.firstOrNull { node.parent != null && it.parent == node.parent }
        mutableStateOf(likely?.id)
    }
    Column {
        Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            FilterChip(to == null, { to = null }, { Text("No agent") })
            agents.forEach { a -> FilterChip(to == a.id, { to = a.id }, { Text(a.title) }) }
        }
        Composer("Comment", "Add") {
            store.send(Commands.comment(node.id, revision, block, it, to))
            close()
        }
    }
}

@Composable
fun Comment(store: Store, node: String, comment: JSONObject) {
    val p = LocalPalette.current
    val id = comment.getString("id")
    var replying by rememberSaveable(id) { mutableStateOf(false) }
    fun who(o: JSONObject) = o.getJSONObject("author").let { a ->
        a.str("node")?.let { store.node(it)?.title ?: "Agent" } ?: if (a.optString("type") == "user") "You" else "Lim"
    }
    Column(Modifier.fillMaxWidth().padding(start = 16.dp).background(p.raised).padding(8.dp)) {
        for (entry in listOf(comment) + comment.optJSONArray("replies").objects()) {
            val queued = entry === comment && unsent(listOf(comment)).isNotEmpty()
            Dim(who(entry) + if (queued) " · not yet sent" else "")
            Text(entry.getString("text"))
        }
        Row {
            LinkButton({ replying = !replying }) { Text("Reply") }
            LinkButton({ store.send(Commands.resolveComment(node, id)) }) { Text("Resolve") }
        }
        if (replying) Composer("Reply") { store.send(Commands.replyComment(node, id, it)); replying = false }
    }
}
