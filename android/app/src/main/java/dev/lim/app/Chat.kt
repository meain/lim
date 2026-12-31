package dev.lim.app

// An agent: its transcript and the message to it.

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
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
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

@Composable
fun ColumnScope.Agent(store: Store, node: Node, detail: Detail) {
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

/** The message to an agent: a [Composer] that completes `/` commands. */
@Composable
fun MessageBox(store: Store, slash: Slash, modifier: Modifier = Modifier, send: (String) -> Unit) {
    var field by rememberSaveable(stateSaver = TextFieldValue.Saver) { mutableStateOf(TextFieldValue()) }
    Column(modifier) {
        SlashList(store, slash, field) { field = it }
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.Bottom) {
            OutlinedTextField(
                field, { field = it }, Modifier.weight(1f),
                placeholder = { Text("Message, or / for commands") }, maxLines = 6,
                textStyle = MaterialTheme.typography.bodyLarge,
            )
            TextButton(
                onClick = { send(field.text.trim()); field = TextFieldValue() },
                enabled = field.text.isNotBlank(),
            ) { Text("Send") }
        }
    }
}
