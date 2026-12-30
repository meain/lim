package dev.lim.app

// An agent's subagents and background commands: a bar that expands to their
// tree, and a read-only view of one.

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.HorizontalDivider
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
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp

/** Lines of a command's output that are shown. */
private const val OUTPUT_LINES = 500

private fun mark(state: String) = when (state) {
    "running" -> "○"
    "done" -> "✓"
    "failed" -> "×"
    else -> "■"
}

private fun since(started: Long): String {
    val minutes = (System.currentTimeMillis() - started).coerceAtLeast(0) / 60_000
    return when {
        minutes < 60 -> "${minutes}m"
        minutes < 1440 -> "${minutes / 60}h"
        else -> "${minutes / 1440}d"
    }
}

/** Above the composer: what is running, and on a tap the whole tree. */
@Composable
fun JobsBar(store: Store, node: Node, jobs: List<Job>, view: (String) -> Unit) {
    val p = LocalPalette.current
    var open by rememberSaveable(node.id) { mutableStateOf(false) }
    var shut by remember(node.id) { mutableStateOf(emptySet<String>()) }
    var unfolded by remember(node.id) { mutableStateOf(emptySet<String?>()) }
    Column(Modifier.fillMaxWidth().background(p.chrome)) {
        HorizontalDivider(color = p.line)
        Text(
            (if (open) "▾ " else "▸ ") + jobSummary(jobs),
            Modifier.fillMaxWidth().clickable { open = !open }.padding(12.dp),
        )
        if (!open) return@Column
        Column(Modifier.fillMaxWidth().heightIn(max = 300.dp).verticalScroll(rememberScrollState())) {
            for (row in jobRows(jobs, shut, unfolded)) {
                val pad = Modifier.fillMaxWidth().padding(start = (12 + 16 * row.depth).dp, end = 4.dp)
                when (row) {
                    is JobRow.Finished -> Text(
                        (if (row.open) "▾ " else "▸ ") + "${row.count} finished",
                        Modifier.fillMaxWidth()
                            .clickable {
                                unfolded = if (row.open) unfolded - row.parent else unfolded + row.parent
                            }
                            .then(pad).padding(vertical = 10.dp),
                        color = p.ink3,
                    )
                    is JobRow.One -> {
                        val job = row.job
                        Row(Modifier.clickable { view(job.id) }.then(pad), verticalAlignment = Alignment.CenterVertically) {
                            Text(
                                when (row.open) { true -> "▾"; false -> "▸"; null -> "" },
                                Modifier.width(20.dp).clickable(enabled = row.open != null) {
                                    shut = if (row.open == true) shut + job.id else shut - job.id
                                },
                                color = p.ink3,
                            )
                            Text(mark(job.state), Modifier.width(18.dp), color = if (job.state == "failed") p.bad else p.ink3)
                            Column(Modifier.weight(1f).padding(vertical = 8.dp)) {
                                Text(
                                    (if (job.kind == "command") ">_ " else "") + job.title,
                                    maxLines = 1, overflow = TextOverflow.Ellipsis,
                                )
                                if (job.running) job.step?.let { Dim(it) }
                            }
                            Dim(if (job.running) since(job.startedAt) else job.state, Modifier.padding(start = 8.dp))
                            if (row.live) TextButton({ store.send(Commands.stopJob(node.id, job.id)) }) { Text("Stop") }
                        }
                    }
                }
            }
        }
    }
}

/** A subagent's transcript or a command's output, read only. */
@Composable
fun ColumnScope.JobView(store: Store, node: Node, detail: Detail, jobs: List<Job>, job: Job, view: (String?) -> Unit) {
    val p = LocalPalette.current
    BackHandler { view(job.parent) }
    val above = generateSequence(job.parent) { id -> jobs.firstOrNull { it.id == id }?.parent }
        .mapNotNull { id -> jobs.firstOrNull { it.id == id } }.toList().reversed()
    Row(Modifier.fillMaxWidth().padding(horizontal = 4.dp), verticalAlignment = Alignment.CenterVertically) {
        TextButton({ view(job.parent) }) { Text("‹ Back") }
        Column(Modifier.weight(1f)) {
            Text(job.title, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Dim((listOf(node.title) + above.map { it.title }).joinToString(" › ") + " · " + job.state + " · read only")
        }
        if (job.running) TextButton({ store.send(Commands.stopJob(node.id, job.id)) }) { Text("Stop") }
    }
    HorizontalDivider(color = p.line)
    if (job.kind == "subagent") {
        val items = remember(job.id, detail.revision) { store.jobItems(node.id, job.id) }
        LazyColumn(Modifier.weight(1f).fillMaxWidth()) {
            item(key = "older") {
                if (detail.json.optBoolean("more_before")) TextButton({ store.page(node.id) }) { Text("Older messages") }
                if (items.isEmpty()) Dim("No messages yet.", Modifier.padding(12.dp))
            }
            itemsIndexed(items, key = { _, it -> it.getString("id") }) { _, item ->
                val id = item.getString("id")
                Item(item, jobs.firstOrNull { it.item == id }) { view(it) }
            }
        }
    } else {
        val command = remember(job.id, job.item, detail.revision) {
            job.item?.let { store.itemOf(node.id, it) }?.getJSONObject("body")
                ?.optJSONArray("content").objects().firstOrNull { it.optString("type") == "command" }
        }
        val output = command?.optString("output").orEmpty()
        val lines = output.lines()
        val cut = (lines.size - OUTPUT_LINES).coerceAtLeast(0)
        // Reversed, so that it opens on the newest output and stays there.
        Column(Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState(), reverseScrolling = true).padding(12.dp)) {
            SelectionContainer {
                Text(
                    buildString {
                        appendLine("$ " + (command?.optString("command") ?: job.title))
                        if (cut > 0) appendLine("... $cut earlier lines")
                        append(if (output.isEmpty()) "No output yet." else lines.drop(cut).joinToString("\n"))
                        command?.str("exit_code")?.takeIf { it != "0" }?.let { append("\nexit $it") }
                    },
                    style = Code,
                )
            }
        }
    }
}
