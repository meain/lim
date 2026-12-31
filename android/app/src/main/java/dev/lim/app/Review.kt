package dev.lim.app

// Reviewing an agent's changes.

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Checkbox
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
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
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import org.json.JSONObject
import uniffi.lim_ffi.markdownInline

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
fun Diff(file: JSONObject) {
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
fun ColumnScope.Review(store: Store, node: Node, detail: Detail) {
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
            val said = turn.str("summary") ?: turn.getString("prompt")
            val title = remember(said) { markdownInline(said).text.substringBefore('\n').take(80) }
            Fold("Turn ${i + 1}: $title", start = false) {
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
                FlatButton({ if (waiting.isEmpty()) decide(true) else accepting = true }) { Text("Accept") }
                SecondaryButton({ decide(false) }) { Text("Send back") }
            }
        }
        if (accepting) AlertDialog(
            onDismissRequest = { accepting = false },
            text = { Text("Accept with ${waiting.size} unsent comments?") },
            confirmButton = { LinkButton({ decide(true, waiting); accepting = false }) { Text("Send them") } },
            dismissButton = { LinkButton({ decide(true, emptyList()); accepting = false }) { Text("Drop them") } },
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
            // Level with the box, which is taller than a line.
            Column(Modifier.weight(1f).padding(top = 10.dp)) {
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
    if (more > 0) LinkButton({ shown += LINES }) { Text("$more more lines") }
}

@Composable
private fun LineComposer(send: (String, Boolean) -> Unit) {
    var text by rememberSaveable { mutableStateOf("") }
    Column(Modifier.fillMaxWidth()) {
        OutlinedTextField(text, { text = it }, Modifier.fillMaxWidth(), placeholder = { Text("Comment on this line") }, maxLines = 6)
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            SecondaryButton({ send(text.trim(), false) }, enabled = text.isNotBlank()) { Text("Add to review") }
            FlatButton({ send(text.trim(), true) }, enabled = text.isNotBlank()) { Text("Ask now") }
        }
    }
}
