package dev.lim.app

// One open node: chat and review for agents, and a view for every other kind.

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Checkbox
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.foundation.layout.size
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.activity.compose.BackHandler
import androidx.compose.runtime.DisposableEffect
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import kotlinx.coroutines.delay
import android.os.SystemClock
import org.json.JSONObject
import uniffi.lim_ffi.NoteUnit
import uniffi.lim_ffi.UnitKind
import uniffi.lim_ffi.placeComment

@Composable
fun ColumnScope.NodeScreen(store: Store, id: String) {
    val node = store.node(id)
    val detail = store.details[id]
    TopBar(node?.title ?: "", { store.close(id) }) {
        if (!store.connected) Dim("Connecting…")
    }
    if (node == null || detail == null) return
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
private fun ColumnScope.Plain(store: Store, node: Node, detail: Detail) {
    Scroll {
        when (node.type) {
            "file" -> Text(node.kind.optString("path"), style = Code)
            "artifact" -> Dim(node.kind.optString("mime") + " · " + node.kind.optString("blob"))
        }
        Note(store, node, detail)
    }
}

@Composable
private fun ColumnScope.Scroll(content: @Composable ColumnScope.() -> Unit) {
    Column(
        Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState()).padding(12.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
        content = content,
    )
}

/** Note text with its comments. Tap a paragraph to comment on it. */
@Composable
private fun Note(store: Store, node: Node, detail: Detail) {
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
    if (view.units.isEmpty() && editable) TextButton({ write(0) }) { Text("Write") }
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
                        TextButton({ change { writing.draft.resolve(n.toUInt(), true) } }) { Text("Use theirs") }
                        TextButton({ change { writing.draft.resolve(n.toUInt(), false) } }) { Text("Keep mine") }
                    }
                }
            }
        }
        placed[i]?.forEach { Comment(store, node.id, it) }
        if (picked == i && at < 0) {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                if (editable) Button({ write(i) }) { Text("Edit") }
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
    val raw = unit.kind is UnitKind.Fence || unit.kind is UnitKind.Table || unit.kind is UnitKind.Code
    val type = MaterialTheme.typography
    val level = (unit.kind as? UnitKind.Heading)?.level?.toInt()
    val style = when {
        raw -> Code
        level == 1 -> type.titleLarge
        level != null -> type.titleMedium
        else -> type.bodyLarge
    }
    Column(Modifier.fillMaxWidth()) {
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
            Modifier.fillMaxWidth().focusRequester(focus),
            textStyle = style,
        )
        Button(done) { Text("Done") }
    }
}

/** One unit of a note. [tick] turns its checkbox over. */
@Composable
private fun UnitView(unit: NoteUnit, modifier: Modifier, tick: () -> Unit) {
    val source = unit.source.trimIndent()
    val done = unit.done
    Row(modifier.padding(start = (unit.depth.toInt() * 16).dp), verticalAlignment = Alignment.Top) {
        if (done != null) Checkbox(done, { tick() }, Modifier.size(32.dp))
        Column(Modifier.weight(1f).padding(top = if (done != null) 4.dp else 0.dp)) {
            when {
                done != null -> blocks(source.replaceFirst(BOX, "")).forEach { BlockView(it) }
                unit.kind is UnitKind.Table -> Text(source, Modifier.horizontalScroll(rememberScrollState()), style = Code, softWrap = false)
                unit.kind is UnitKind.Code -> BlockView(Block(BlockKind.Code, source, source, 0, 0))
                else -> blocks(source).forEach { BlockView(it) }
            }
        }
    }
}

/** What a checkbox stands for: the list marker and the brackets. */
private val BOX = Regex("""^\s*(?:[-*+]|\d+[.)])\s+\[[ xX]]\s*""")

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
private fun Comment(store: Store, node: String, comment: JSONObject) {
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
            TextButton({ replying = !replying }) { Text("Reply") }
            TextButton({ store.send(Commands.resolveComment(node, id)) }) { Text("Resolve") }
        }
        if (replying) Composer("Reply") { store.send(Commands.replyComment(node, id, it)); replying = false }
    }
}

@Composable
private fun Widget(store: Store, node: Node) {
    val p = LocalPalette.current
    // Buttons prompt the agent that owns the widget: the nearest one above it.
    val owner = generateSequence(node.parent?.let(store::node)) { it.parent?.let(store::node) }
        .firstOrNull { it.type == "agent" }
    for (block in node.kind.optJSONArray("blocks").objects()) {
        when (block.getString("type")) {
            "markdown" -> Markdown(block.getString("text"))
            "metric" -> Column {
                Dim(block.getString("label"))
                Text(block.getString("value"), style = MaterialTheme.typography.titleLarge)
            }
            "progress" -> Column {
                Dim(block.getString("label"))
                val value = block.getDouble("value").toFloat()
                LinearProgressIndicator({ value }, Modifier.fillMaxWidth(), color = p.ink2)
            }
            "table" -> Column(Modifier.horizontalScroll(rememberScrollState())) {
                val headers = block.getJSONArray("headers").strings()
                val rows = block.getJSONArray("rows").let { r -> List(r.length()) { r.getJSONArray(it).strings() } }
                val lines = listOf(headers) + rows
                val widths = List(lines.maxOf { it.size }) { c -> lines.maxOf { it.getOrElse(c) { "" }.length } }
                lines.forEachIndexed { i, cells ->
                    Text(
                        cells.mapIndexed { c, cell -> cell.padEnd(widths[c]) }.joinToString("  "),
                        style = Code, color = if (i == 0) p.ink3 else p.ink, softWrap = false,
                    )
                }
            }
            "buttons" -> Row(horizontalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.horizontalScroll(rememberScrollState())) {
                for (button in block.getJSONArray("buttons").objects()) {
                    OutlinedButton(
                        { store.send(Commands.prompt(owner!!.id, button.getString("prompt"))) },
                        enabled = owner != null,
                    ) { Text(button.getString("label")) }
                }
            }
        }
    }
}

@Composable
private fun ColumnScope.Agent(store: Store, node: Node, detail: Detail) {
    val jobs = jobs(node.kind)
    var viewing by rememberSaveable(node.id) { mutableStateOf<String?>(null) }
    var reviewing by rememberSaveable(node.id) {
        mutableStateOf(false)
    }
    val status = node.status
    val usage = node.kind.optJSONObject("usage")
    Row(Modifier.fillMaxWidth().padding(horizontal = 8.dp), verticalAlignment = Alignment.CenterVertically) {
        FilterChip(!reviewing, { reviewing = false }, { Text("Chat") }, Modifier.padding(end = 6.dp))
        FilterChip(reviewing, { reviewing = true }, { Text("Review") })
        val used = usage?.str("context_used")?.toLongOrNull()
        val window = usage?.str("context_window")?.toLongOrNull()
        val meter = listOfNotNull(
            status,
            if (used != null && window != null && window > 0) "${used * 100 / window}% ctx" else null,
            usage?.str("cost_usd")?.toDoubleOrNull()?.let { "$" + "%.2f".format(it) },
        ).joinToString(" · ")
        Dim(meter, Modifier.weight(1f).padding(start = 8.dp))
        if (status == "running") TextButton({ store.send(Commands.interrupt(node.id)) }) { Text("Stop") }
        if (status == "interrupted") TextButton({ store.send(Commands.resume(node.id)) }) { Text("Resume") }
    }
    HorizontalDivider(color = LocalPalette.current.line)
    node.kind.optJSONObject("status")?.str("error")?.let {
        Text(it, Modifier.padding(12.dp), color = LocalPalette.current.bad)
    }
    val job = jobs.firstOrNull { it.id == viewing }
    when {
        job != null -> JobView(store, node, detail, jobs, job) { viewing = it }
        reviewing -> Review(store, node, detail)
        else -> Chat(store, node, detail, jobs) { viewing = it }
    }
}

@Composable
private fun ColumnScope.Chat(store: Store, node: Node, detail: Detail, jobs: List<Job>, view: (String) -> Unit) {
    val list = rememberLazyListState()
    val entries = entries(detail.items.map { it.second }, jobs)
    val newest = detail.items.lastOrNull()?.let { it.first to it.second.getJSONObject("body").optString("text").length }
    // Follow the stream, unless the reader has scrolled back.
    LaunchedEffect(newest) {
        val info = list.layoutInfo
        val last = info.visibleItemsInfo.lastOrNull()?.index ?: 0
        if (detail.items.isNotEmpty() && (last >= info.totalItemsCount - 3 || info.totalItemsCount == 0)) {
            list.scrollToItem(entries.size, Int.MAX_VALUE / 2)
        }
    }
    LazyColumn(Modifier.weight(1f).fillMaxWidth(), state = list) {
        item(key = "older") {
            if (detail.json.optBoolean("more_before")) TextButton({ store.page(node.id) }) { Text("Older messages") }
            else if (!detail.loaded) Dim("Loading…", Modifier.padding(12.dp))
        }
        items(entries, key = { it.key }) { Entry(it, jobs, view) }
    }
    if (jobs.isNotEmpty()) JobsBar(store, node, jobs, view)
    // Pinned above the composer.
    store.asks.filter { it.agent == node.id }.forEach { AskCard(store, it, header = false) }
    val slash = Slash(node.harness, node.cwd)
    MessageBox(store, slash, Modifier.padding(horizontal = 8.dp, vertical = 4.dp)) {
        store.send(Commands.prompt(node.id, it))
    }
}

/** One item, or a run folded behind a line saying what it did. */
@Composable
fun Entry(entry: Entry, jobs: List<Job>, view: (String) -> Unit) {
    @Composable
    fun show(item: JSONObject) = Item(item, jobs.firstOrNull { it.item == item.getString("id") }, view)
    if (entry.items.size == 1) return show(entry.items[0])
    val failed = failures(entry.items, jobs)
    Column(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 4.dp)) {
        Fold(summary(entry.items), bad = if (failed > 0) "$failed failed" else null) {
            entry.items.forEach { show(it) }
        }
    }
}

/** [job] is what this line started, and [view] opens it. */
@Composable
fun Item(item: JSONObject, job: Job?, view: (String) -> Unit) {
    val p = LocalPalette.current
    val body = item.getJSONObject("body")
    val pad = Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 4.dp)
    when (body.getString("type")) {
        "message" -> if (body.optString("role") == "user") {
            Markdown(body.getString("text"), pad.background(p.chrome).padding(8.dp))
        } else {
            Column(pad) {
                Markdown(body.getString("text"))
                CopyMenu(body.getString("text"))
            }
        }
        "thought" -> Column(pad) { Fold("Thought") { Dim(body.getString("text")) } }
        "tool" -> Column(pad) {
            val failed = body.optString("status") == "failed"
            val running = body.optString("status") == "running"
            val mark = when {
                // Its call is over long before the job is.
                job != null && job.state != "done" -> "  · " + job.state
                failed -> "  × failed"
                running -> "  …"
                else -> ""
            }
            Fold(body.getString("title") + mark) {
                for (content in body.optJSONArray("content").objects()) {
                    when (content.getString("type")) {
                        "text" -> SelectionContainer { Text(content.getString("text"), style = Code) }
                        "command" -> SelectionContainer {
                            val exit = content.str("exit_code")?.let { "\nexit $it" } ?: ""
                            Text("$ " + content.getString("command") + "\n" + content.getString("output") + exit, style = Code)
                        }
                        "diff" -> Diff(content)
                    }
                }
            }
            if (job != null) TextButton({ view(job.id) }) { Text("View " + job.kind) }
        }
    }
}

@Composable
private fun Lines(lines: List<JSONObject>) {
    val p = LocalPalette.current
    Column(Modifier.horizontalScroll(rememberScrollState())) {
        for (line in lines) {
            val (mark, tint) = when (line.getString("kind")) {
                "add" -> "+ " to p.add
                "remove" -> "- " to p.del
                else -> "  " to p.surface
            }
            Text(mark + line.getString("text"), Modifier.background(tint), style = Code, softWrap = false)
        }
    }
}

@Composable
private fun Diff(file: JSONObject) {
    Fold(file.getString("path") + " · " + file.getString("change")) {
        val hunks = file.optJSONArray("hunks").objects()
        if (hunks.isEmpty()) Dim("Binary file")
        for (hunk in hunks) {
            Dim("@@ -${hunk.getInt("old_start")} +${hunk.getInt("new_start")}")
            Lines(hunk.getJSONArray("lines").objects())
        }
    }
}

private fun marked(o: JSONObject, tint: androidx.compose.ui.graphics.Color): AnnotatedString = buildAnnotatedString {
    append(o.getString("prefix"))
    withStyle(SpanStyle(background = tint)) { append(o.getString("mark")) }
    append(o.getString("suffix"))
}

@Composable
private fun ColumnScope.Review(store: Store, node: Node, detail: Detail) {
    val p = LocalPalette.current
    // Generates it if there is none for the current diff.
    LaunchedEffect(node.id, store.connected) {
        if (store.connected) store.send(Commands.openReview(node.id))
    }
    val review = detail.json.optJSONObject("review")
    val progress = review?.getJSONObject("progress")
    val state = progress?.optString("state")
    val turns = detail.json.optJSONArray("turns").objects()
    val changes = detail.json.optJSONObject("changes")
    val comments = detail.json.optJSONArray("comments").objects()
    val waiting = unsent(comments)
    Scroll {
        when (state) {
            null -> Dim("No review yet.")
            "generating" -> Dim("Writing the review…")
            "failed" -> Text("No summary: " + progress.getString("error"), color = p.bad)
            "ready" -> {
                val doc = progress.getJSONObject("doc")
                Text(doc.getString("title"), style = MaterialTheme.typography.titleMedium)
                Text(doc.getString("lead"), style = MaterialTheme.typography.titleLarge)
                for (example in doc.getJSONArray("examples").objects()) {
                    HorizontalDivider(color = p.line)
                    val tested = example.getJSONObject("evidence").getString("type") == "tested"
                    Text(example.getString("input"), style = Code)
                    Dim(if (tested) "tested" else "inferred")
                    Text(AnnotatedString("Before: ") + marked(example.getJSONObject("before"), p.del))
                    Text(AnnotatedString("After: ") + marked(example.getJSONObject("after"), p.add))
                    val code = example.getJSONArray("code").objects()
                    if (code.isNotEmpty()) Fold("Code: " + example.getString("input")) { Lines(code) }
                }
                for ((title, key) in listOf("Unchanged" to "unchanged", "Not sure" to "unsure")) {
                    val points = doc.getJSONArray(key).strings()
                    if (points.isNotEmpty()) {
                        Text(title, style = MaterialTheme.typography.titleMedium)
                        points.forEach { Text("•  $it") }
                    }
                }
                doc.getJSONArray("steps").objects().forEachIndexed { i, step ->
                    Fold("${i + 1}. ${step.getString("title")}") {
                        Dim(step.getString("reason"))
                        step.getJSONArray("files").objects().forEach { Diff(it) }
                    }
                }
            }
        }
        if (changes != null) Changes(store, node, detail, changes, comments)
        // The turns are the plain diff when there is no summary.
        turns.forEachIndexed { i, turn ->
            Fold("Turn ${i + 1}: " + (turn.str("summary") ?: turn.getString("prompt")).take(80), start = false) {
                if (!turn.isNull("shared_with") && turn.getJSONArray("shared_with").length() > 0) {
                    Dim("Other agents share this directory; some edits may be theirs.")
                }
                val files = turn.optJSONArray("files").objects()
                if (files.isEmpty()) Dim("No files changed.")
                files.forEach { Diff(it) }
            }
        }
    }
    val verdict = review?.str("verdict")
    val changed = changes?.optJSONArray("files").objects().isNotEmpty()
    if (verdict != null) {
        Dim(if (verdict == "accepted") "Accepted" else "Sent back", Modifier.padding(12.dp))
    } else if (state == "ready" || state == "failed" || changed) {
        var note by rememberSaveable { mutableStateOf("") }
        var accepting by rememberSaveable { mutableStateOf(false) }
        // The snapshot on screen, so that nothing unseen is accepted.
        val end = changes?.str("end")
        fun decide(accept: Boolean, send: List<String>? = null) =
            store.send(Commands.decide(node.id, accept, note.ifBlank { null }, end, send))
        Column(Modifier.fillMaxWidth().padding(8.dp)) {
            if (waiting.isNotEmpty()) Dim("${waiting.size} comments not yet sent")
            OutlinedTextField(note, { note = it }, Modifier.fillMaxWidth(), placeholder = { Text("Note for the agent") }, maxLines = 4)
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Button({ if (waiting.isEmpty()) decide(true) else accepting = true }) { Text("Accept") }
                OutlinedButton({ decide(false) }) { Text("Send back") }
            }
        }
        if (accepting) AlertDialog(
            onDismissRequest = { accepting = false },
            text = { Text("Accept with ${waiting.size} unsent comments?") },
            confirmButton = { TextButton({ decide(true, waiting); accepting = false }) { Text("Send them") } },
            dismissButton = { TextButton({ decide(true, emptyList()); accepting = false }) { Text("Drop them") } },
        )
    }
}

/** Everything changed since the last accept, a fold per file. */
@Composable
private fun Changes(store: Store, node: Node, detail: Detail, changes: JSONObject, comments: List<JSONObject>) {
    val files = changes.optJSONArray("files").objects()
    val viewed = detail.json.optJSONArray("viewed").objects().associate { it.getString("path") to it.getString("hash") }
    val open = comments.filter { it.getJSONObject("anchor").getString("type") == "line" && !it.optBoolean("resolved") }
    fun seen(file: JSONObject) = file.optString("hash").let { it.isNotEmpty() && viewed[file.getString("path")] == it }
    Text("Changes", style = MaterialTheme.typography.titleMedium)
    Dim("${files.count(::seen)} of ${files.size} files viewed")
    val placed = mutableSetOf<String>()
    for (file in files) {
        val path = file.getString("path")
        val hunks = remember(file.toString()) { codeLines(file) }
        val here = open.filter { it.getJSONObject("anchor").getString("path") == path }
        // Under which line of the file, counting across hunks, each goes.
        val all = hunks.flatten()
        val at = here.mapNotNull { c -> placeOf(c.getJSONObject("anchor"), all)?.let { it to c } }
        placed += at.map { it.second.getString("id") }
        val added = all.count { it.kind == "add" }
        val removed = all.count { it.kind == "remove" }
        Row(verticalAlignment = Alignment.Top) {
            Checkbox(
                seen(file),
                { store.send(Commands.setViewed(node.id, path, if (it) file.getString("hash") else null)) },
                enabled = file.optString("hash").isNotEmpty(),
            )
            Column(Modifier.weight(1f)) {
                Fold("$path  +$added −$removed" + if (here.isEmpty()) "" else "  · ${here.size} comments") {
                    if (hunks.isEmpty()) Dim("Binary file")
                    FileLines(store, node.id, path, hunks, at.groupBy({ it.first }, { it.second }))
                }
            }
        }
    }
    val lost = open.filter { it.getString("id") !in placed }
    if (lost.isNotEmpty()) {
        Dim("Comments on lines not in this diff")
        for (comment in lost) {
            val anchor = comment.getJSONObject("anchor")
            Text(anchor.getString("path") + ":" + anchor.getInt("line") + "\n" + anchor.getString("quote"), style = Code)
            Comment(store, node.id, comment)
        }
    }
}

/** A step of lines at a time: a generated file can be thousands long. */
private const val LINES = 400

/** Numbered lines. Tap one to comment on it or ask about it. */
@Composable
private fun FileLines(
    store: Store, node: String, path: String, hunks: List<List<CodeLine>>, comments: Map<Int, List<JSONObject>>,
) {
    val p = LocalPalette.current
    var shown by rememberSaveable(path) { mutableIntStateOf(LINES) }
    var picked by rememberSaveable(path) { mutableIntStateOf(-1) }
    var index = 0
    for (hunk in hunks) {
        if (index >= shown) break
        hunk.firstOrNull()?.let { Dim("@@ -${it.old ?: 0} +${it.new ?: 0}") }
        for (line in hunk) {
            val i = index++
            if (i >= shown) break
            val (mark, tint) = when (line.kind) {
                "add" -> "+" to p.add
                "remove" -> "-" to p.del
                else -> " " to p.surface
            }
            Text(
                "${line.number.toString().padStart(4)} $mark ${line.text}",
                Modifier.fillMaxWidth().background(if (picked == i) p.sel else tint)
                    .clickable { picked = if (picked == i) -1 else i },
                style = Code,
            )
            comments[i]?.forEach { Comment(store, node, it) }
            if (picked == i) LineComposer { text, ask ->
                store.send(Commands.lineComment(node, path, line, text, ask))
                picked = -1
            }
        }
    }
    val more = hunks.sumOf { it.size } - shown
    if (more > 0) TextButton({ shown += LINES }) { Text("$more more lines") }
}

@Composable
private fun LineComposer(send: (String, Boolean) -> Unit) {
    var text by rememberSaveable { mutableStateOf("") }
    Column(Modifier.fillMaxWidth()) {
        OutlinedTextField(text, { text = it }, Modifier.fillMaxWidth(), placeholder = { Text("Comment on this line") }, maxLines = 6)
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            OutlinedButton({ send(text.trim(), false) }, enabled = text.isNotBlank()) { Text("Add to review") }
            Button({ send(text.trim(), true) }, enabled = text.isNotBlank()) { Text("Ask now") }
        }
    }
}
