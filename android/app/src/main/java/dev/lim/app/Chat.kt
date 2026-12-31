package dev.lim.app

// An agent: its transcript and the message to it.

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import org.json.JSONObject
import uniffi.lim_ffi.markdownInline
import uniffi.lim_ffi.messageText
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.rememberScrollState
import androidx.compose.runtime.derivedStateOf

@Composable
fun ColumnScope.Agent(store: Store, node: Node, detail: Detail) {
    val jobs = jobs(node.kind)
    var viewing by rememberSaveable(node.id) { mutableStateOf<String?>(null) }
    var reviewing by rememberSaveable(node.id) {
        mutableStateOf(false)
    }
    Row(Modifier.fillMaxWidth().padding(horizontal = 8.dp), verticalAlignment = Alignment.CenterVertically) {
        FilterChip(!reviewing, { reviewing = false }, { Text("Chat") }, Modifier.padding(end = 6.dp))
        FilterChip(reviewing, { reviewing = true }, { Text("Review") })
        val meter = listOfNotNull(
            node.mode?.let { labelOf(node.modes, it) },
            node.contextUsed?.let { "$it% ctx" },
            node.cost?.let(::dollars),
        ).joinToString(" · ")
        // Opens the details, where the model and the mode are changed.
        Row(
            Modifier.weight(1f).heightIn(min = 44.dp).clickable(onClickLabel = "Details") {
                store.over = Over.Details(node.id)
            }.padding(start = 8.dp, end = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp, Alignment.End),
        ) {
            Text(
                meter, Modifier.weight(1f, fill = false), color = LocalPalette.current.ink3, maxLines = 1,
                overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodySmall,
            )
            Glyph(R.drawable.ic_sliders_horizontal, LocalPalette.current.ink2, 16.dp, label = "Details")
        }
    }
    HorizontalDivider(color = LocalPalette.current.line)
    val job = jobs.firstOrNull { it.id == viewing }
    when {
        job != null -> JobView(store, node, detail, jobs, job) { viewing = it }
        reviewing -> Review(store, node, detail)
        else -> Chat(store, node, detail, jobs, review = { reviewing = true }) { viewing = it }
    }
    // The chat has it above its message box.
    if (job != null || reviewing) ActivityLine(store, node)
}

/** What the agent is doing, or why it is not, with the way to stop or go on. */
@Composable
private fun ActivityLine(store: Store, node: Node) {
    val p = LocalPalette.current
    val status = node.status
    val says = when (status) {
        "starting" -> "Starting…"
        "running" -> node.step?.let { markdownInline(it).text } ?: "Working"
        "waiting" -> "Waiting for you"
        "failed" -> "Failed: " + node.error.orEmpty()
        "interrupted" -> "Interrupted"
        else -> return
    }
    Row(
        Modifier.fillMaxWidth().heightIn(min = 40.dp).padding(start = 16.dp, end = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            says, Modifier.weight(1f), color = if (status == "failed") p.bad else p.ink3,
            style = MaterialTheme.typography.bodySmall, maxLines = if (status == "failed") 6 else 1,
            overflow = TextOverflow.Ellipsis,
        )
        if (canStop(status)) LinkButton({ store.send(Commands.interrupt(node.id)) }) { Labelled(R.drawable.ic_square, "Stop") }
        if (canResume(status)) LinkButton({ store.send(Commands.resume(node.id)) }) { Labelled(R.drawable.ic_play, "Resume") }
    }
}

/** Under the last thing of a turn: what it changed, and the way to its review. */
@Composable
private fun TurnFootRow(foot: TurnFoot, review: () -> Unit) {
    val p = LocalPalette.current
    val small = MaterialTheme.typography.bodySmall
    Row(
        Modifier.fillMaxWidth().padding(start = 16.dp, end = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Text(if (foot.files == 1) "1 file changed" else "${foot.files} files changed", color = p.ink2, style = small)
        if (foot.added > 0) Text("+${foot.added}", color = p.plus, style = small)
        if (foot.removed > 0) Text("\u2212${foot.removed}", color = p.bad, style = small)
        Text(took(foot.took), Modifier.weight(1f), color = p.ink2, style = small)
        LinkButton(review) { Text("Review") }
    }
}

@Composable
private fun ColumnScope.Chat(
    store: Store, node: Node, detail: Detail, jobs: List<Job>, review: () -> Unit, view: (String) -> Unit,
) {
    val list = rememberLazyListState()
    val items = detail.items.map { it.second }
    val entries = entries(items, jobs)
    // Not counted again for each word that streams in.
    val foots = remember(detail.json, items.size) { turnFoots(detail.json.optJSONArray("turns").objects(), items) }
    val newest = detail.items.lastOrNull()?.let { it.first to it.second.getJSONObject("body").optString("text").length }
    // Whether it has been taken to its end, which comes before looking further back.
    var settled by remember { mutableStateOf(false) }
    // Follow the stream, unless the reader has scrolled back.
    LaunchedEffect(newest, foots.size, store.arrivals) {
        if (entries.isEmpty()) return@LaunchedEffect
        val info = list.layoutInfo
        val last = info.visibleItemsInfo.lastOrNull()?.index ?: 0
        if (!settled || last >= info.totalItemsCount - 3) list.scrollToItem(entries.size - 1, Int.MAX_VALUE / 2)
        settled = true
    }
    // Reaching the top asks for what came before. What was in view stays there.
    val atTop by remember(list) { derivedStateOf { list.firstVisibleItemIndex == 0 } }
    val more = detail.json.optBoolean("more_before")
    LaunchedEffect(atTop, more, settled, detail.items.firstOrNull()?.first, store.connected) {
        // Everything loaded so far may be a subagent's.
        if (more && atTop && (settled || entries.isEmpty())) store.page(node.id)
    }
    LazyColumn(Modifier.weight(1f).fillMaxWidth(), state = list, contentPadding = PaddingValues(vertical = 6.dp)) {
        if (entries.isEmpty()) item(key = "empty") {
            Dim(if (!detail.loaded || more) "Loading…" else "No messages yet.", Modifier.padding(16.dp))
        }
        items(entries, key = { it.key }) { entry ->
            Column {
                Entry(entry, jobs, view)
                entry.items.forEach { item -> foots[item.getString("id")]?.let { TurnFootRow(it, review) } }
            }
        }
    }
    if (jobs.isNotEmpty()) JobsBar(store, node, jobs, view)
    ActivityLine(store, node)
    // Pinned above the composer.
    val asks = store.asks.filter { it.agent == node.id }
    if (asks.isNotEmpty()) {
        Column(Modifier.heightIn(max = 360.dp).verticalScroll(rememberScrollState())) {
            asks.forEach { AskCard(store, it, header = false) }
        }
    }
    val slash = Slash(node.harness, node.cwd)
    MessageBox(store, node.id, slash) { store.prompt(node.id, it) }
}

/** One item, or a run folded behind a line saying what it did. */
@Composable
fun Entry(entry: Entry, jobs: List<Job>, view: (String) -> Unit) {
    @Composable
    fun show(item: JSONObject) = Item(item, jobs.firstOrNull { it.item == item.getString("id") }, view)
    if (entry.items.size == 1) return show(entry.items[0])
    val failed = failures(entry.items, jobs)
    Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp)) {
        Fold(summary(entry.items), bad = if (failed > 0) "$failed failed" else null) {
            entry.items.forEach { show(it) }
        }
    }
}

/** A message. A tap on it shows what can be done with it, and another hides that. */
@Composable
private fun Tapped(modifier: Modifier, content: @Composable ColumnScope.(Boolean) -> Unit) {
    var picked by rememberSaveable { mutableStateOf(false) }
    Column(Modifier.clickable(indication = null, interactionSource = null) { picked = !picked }.then(modifier)) {
        content(picked)
    }
}

/** [job] is what this line started, and [view] opens it. */
@Composable
fun Item(item: JSONObject, job: Job?, view: (String) -> Unit) {
    val p = LocalPalette.current
    val body = item.getJSONObject("body")
    val pad = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 6.dp)
    // Calls and thoughts are quieter lines, closer together.
    val quiet = Modifier.fillMaxWidth().padding(horizontal = 16.dp)
    when (body.getString("type")) {
        "message" -> if (body.optString("role") == "user") {
            val text = body.getString("text")
            Tapped(pad) { picked ->
                // What you said has a bar in the project's colour.
                Markdown(
                    text,
                    Modifier.fillMaxWidth()
                        .drawBehind { drawRect(p.accent, size = Size(3.dp.toPx(), size.height)) }.padding(start = 12.dp),
                    MaterialTheme.typography.bodyLarge.copy(fontWeight = FontWeight.Medium),
                )
                // Without the links to its images.
                val said = remember(text) { messageText(text) }
                if (picked && said.isNotBlank()) CopyMenu(said)
            }
        } else {
            Tapped(pad) { picked ->
                Markdown(body.getString("text"))
                if (picked) CopyMenu(body.getString("text"))
            }
        }
        "thought" -> Column(quiet) { Fold("Thought") { Output { Dim(body.getString("text")) } } }
        "tool" -> Column(quiet) {
            val failed = body.optString("status") == "failed"
            val running = body.optString("status") == "running"
            val mark = when {
                // Its call is over long before the job is.
                job != null && job.state != "done" -> "  · " + job.state
                failed -> "  × failed"
                running -> "  …"
                else -> ""
            }
            Fold(body.getString("title") + mark, lines = 1) {
                for (content in body.optJSONArray("content").objects()) {
                    when (content.getString("type")) {
                        "text" -> Output { Text(content.getString("text"), style = Code, color = p.ink2) }
                        "command" -> Output {
                            val exit = content.str("exit_code")?.let { "\nexit $it" } ?: ""
                            Text(
                                "$ " + content.getString("command") + "\n" + content.getString("output") + exit,
                                style = Code, color = p.ink2,
                            )
                        }
                        "diff" -> Diff(content)
                    }
                }
            }
            if (job != null) LinkButton({ view(job.id) }) { Text("View " + job.kind) }
        }
    }
}

/** The harness and folder whose `/` commands a message box offers. */
data class Slash(val harness: String, val cwd: String)

/** The commands that match what is typed, to go above the field. */
@Composable
fun SlashList(store: Store, slash: Slash, field: TextFieldValue, fill: (TextFieldValue) -> Unit) {
    val p = LocalPalette.current
    val caret = field.selection.end
    // Asked for before the first `/`, so that the list is there by then.
    val found = remember(slash, field.text, caret, store.slash, store.connected) {
        store.slashMatches(slash.harness, slash.cwd, field.text, caret)
    }
    // One typed in full has nothing left to fill in.
    if (found.isEmpty() || found.singleOrNull()?.let { "/" + it.name == field.text } == true) {
        remember(slash, field.text, store.slash) { store.slashHint(slash.harness, slash.cwd, field.text) }
            ?.let { Dim("Takes: $it", Modifier.padding(horizontal = 12.dp, vertical = 4.dp)) }
        return
    }
    LazyColumn(Modifier.fillMaxWidth().heightIn(max = 220.dp).background(p.raised)) {
        items(found, key = { it.name }) {
            Column(
                Modifier.fillMaxWidth().heightIn(min = 44.dp)
                    .clickable { fill(TextFieldValue(it.filled, TextRange(it.name.length + 2))) }
                    .padding(horizontal = 12.dp, vertical = 5.dp),
                verticalArrangement = Arrangement.Center,
            ) {
                Text("/" + it.name, maxLines = 1, overflow = TextOverflow.Ellipsis)
                if (it.description.isNotBlank()) {
                    Text(
                        it.description.lineSequence().first(), maxLines = 1, overflow = TextOverflow.Ellipsis,
                        color = p.ink2, style = MaterialTheme.typography.bodySmall,
                    )
                }
            }
        }
    }
}

/** What a call printed or a thought said, set apart. */
@Composable
private fun Output(content: @Composable () -> Unit) {
    SelectionContainer {
        Box(
            Modifier.fillMaxWidth().padding(bottom = 4.dp).background(LocalPalette.current.raised, Flat)
                .padding(horizontal = 10.dp, vertical = 6.dp),
        ) { content() }
    }
}

/**
 * The message to [agent], which completes `/` commands and takes images. It has
 * no box, only the line above. What is typed is kept until it is sent.
 */
@Composable
fun MessageBox(store: Store, agent: String, slash: Slash, modifier: Modifier = Modifier, send: (String) -> Unit) {
    val field = store.typed(agent)
    var focused by remember { mutableStateOf(false) }
    val p = LocalPalette.current
    val type = MaterialTheme.typography.bodyLarge
    Column(modifier) {
        SlashList(store, slash, field) { store.type(agent, it) }
        HorizontalDivider(color = if (focused) p.accent else p.edge)
        Thumbnails(store, agent, Modifier.fillMaxWidth().padding(horizontal = 16.dp))
        Row(Modifier.fillMaxWidth().padding(start = 4.dp, end = 8.dp), verticalAlignment = Alignment.Bottom) {
            AttachButton(store, agent, Modifier.padding(bottom = 2.dp))
            BasicTextField(
                field, { store.type(agent, it) },
                Modifier.weight(1f).heightIn(min = 52.dp).onFocusChanged { focused = it.isFocused },
                textStyle = type.copy(color = p.ink), cursorBrush = SolidColor(p.ink), maxLines = 6,
                keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Sentences),
                decorationBox = { text ->
                    Box(Modifier.padding(vertical = 15.dp), contentAlignment = Alignment.CenterStart) {
                        if (field.text.isEmpty()) Text("Message, or / for commands", color = p.ink3, style = type)
                        text()
                    }
                },
            )
            val ready = (field.text.isNotBlank() || !store.attached[agent].isNullOrEmpty()) &&
                (store.reading[agent] ?: 0) == 0
            Box(
                Modifier.padding(start = 8.dp, bottom = 6.dp).size(40.dp).clip(Flat)
                    .background(if (ready) p.accent else p.raised)
                    .clickable(enabled = ready) {
                        send(field.text.trim())
                        store.type(agent, TextFieldValue())
                    },
                contentAlignment = Alignment.Center,
            ) { Glyph(R.drawable.ic_arrow_up, if (ready) p.on else p.ink3, 20.dp, label = "Send") }
        }
    }
}
