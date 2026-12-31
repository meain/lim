package dev.lim.app

// Reviewing an agent's changes: what behaves differently, the diff, and each
// turn's own.

import android.widget.Toast
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONObject
import uniffi.lim_ffi.CodeClass
import uniffi.lim_ffi.highlightCode
import uniffi.lim_ffi.markdownInline

private const val BEHAVIOUR = 1
private const val CHANGES = 2
private const val TURNS = 3

/** Lines picked for a comment, in one file. [from] is where picking began. */
data class Picked(val file: String, val path: String, val from: CodeLine, val lines: List<CodeLine>)

private typealias Colours = Map<CodeLine, List<Span<CodeClass>>>

/** Where a review was left, kept while the chat is looked at. */
class ReviewUi {
    /** 0 until one is chosen. */
    var tab by mutableStateOf(0)
    val folded = mutableStateMapOf<String, Boolean>()
    var unfolded by mutableStateOf(emptySet<String>())
    var picked by mutableStateOf<Picked?>(null)
    var comment by mutableStateOf("")
    /** The file to bring into view. */
    var goTo by mutableStateOf<String?>(null)
    val behaviour = ScrollState(0)
    val changes = LazyListState()
    val turns = LazyListState()
    /** Whole files that were read, and the snapshot they are of. */
    val texts = mutableStateMapOf<String, List<String>>()
    var textsOf: String? = null
    val colours = mutableStateMapOf<String, Colours>()
    val coloured = mutableMapOf<String, List<CodeLine>>()
    /** The snapshot the reader has seen, which alone may be accepted. */
    var seen by mutableStateOf<String?>(null)
}

private fun colour(path: String, lines: List<CodeLine>): Colours {
    val lang = codeLanguage(path) ?: return emptyMap()
    val out = mutableMapOf<CodeLine, List<Span<CodeClass>>>()
    // In pieces, as long code is left plain.
    for (chunk in lines.chunked(200)) {
        val spans = colourDiff(chunk) { code ->
            highlightCode(lang, code).map { Span(it.start.toInt(), it.end.toInt(), it.`class`) }
        }
        chunk.forEachIndexed { i, line -> if (spans[i].isNotEmpty()) out[line] = spans[i] }
    }
    return out
}

/** One line of a diff, wrapped, with its number. */
@Composable
private fun CodeRow(
    line: CodeLine, words: IntRange?, spans: List<Span<CodeClass>>?, picked: Boolean,
    modifier: Modifier = Modifier,
) {
    val p = LocalPalette.current
    val (sign, tint, word) = when (line.kind) {
        "add" -> Triple("+", p.add, p.addWord)
        "remove" -> Triple("-", p.del, p.delWord)
        else -> Triple(" ", Color.Transparent, Color.Transparent)
    }
    val text = remember(line, words, spans, p.dark) {
        buildAnnotatedString {
            append(line.text.replace("\t", "    "))
            fun at(i: Int) = untabbed(line.text, i).coerceAtMost(length)
            spans?.forEach { addStyle(SpanStyle(color = p.syntax.getValue(it.style)), at(it.start), at(it.end)) }
            if (words != null) addStyle(SpanStyle(background = word), at(words.first), at(words.last + 1))
        }
    }
    val small = Code.copy(fontSize = 12.sp, lineHeight = 18.sp)
    Row(
        modifier.fillMaxWidth().background(if (picked) p.here.copy(alpha = 0.18f) else tint)
            .drawBehind { if (picked) drawRect(p.here, size = Size(2.dp.toPx(), size.height)) }
            .padding(start = 4.dp, end = 8.dp, top = 1.dp, bottom = 1.dp),
    ) {
        Text(line.number.toString(), Modifier.width(34.dp), color = p.ink3, style = small.copy(fontSize = 11.sp))
        Text(sign, Modifier.width(12.dp), style = small)
        Text(text, Modifier.weight(1f), style = small)
    }
}

/** Lines that are only read, as in a tool call. */
@Composable
private fun Lines(path: String, lines: List<CodeLine>) {
    val colours by produceState<Colours>(emptyMap(), path, lines) {
        value = withContext(Dispatchers.Default) { colour(path, lines) }
    }
    val words = remember(lines) { markWords(lines) }
    Column { lines.forEachIndexed { i, line -> CodeRow(line, words[i], colours[line], false) } }
}

/** A file's diff behind its name, for a transcript. */
@Composable
fun Diff(file: JSONObject) {
    val path = file.getString("path")
    Fold(path + " · " + file.optString("change")) {
        val hunks = remember(file.toString()) { codeLines(file) }
        if (hunks.isEmpty()) Dim("Binary file")
        for (hunk in hunks) {
            hunk.firstOrNull()?.let { Dim("@@ -${it.old ?: 0} +${it.new ?: 0}") }
            Lines(path, hunk.take(400))
            if (hunk.size > 400) Dim("${hunk.size - 400} more lines")
        }
    }
}

private fun count(n: Int, one: String) = if (n == 1) "1 $one" else "$n ${one}s"

private fun marked(o: JSONObject, tint: Color): AnnotatedString = buildAnnotatedString {
    append(o.getString("prefix"))
    withStyle(SpanStyle(background = tint)) { append(o.getString("mark")) }
    append(o.getString("suffix"))
}

@Composable
fun ColumnScope.Review(store: Store, node: Node, detail: Detail) {
    val p = LocalPalette.current
    val ui = store.reviewUi(node.id)
    // Generates it if there is none for the current diff.
    LaunchedEffect(node.id, store.connected) {
        if (store.connected) store.send(Commands.openReview(node.id))
    }
    val json = detail.json
    val review = json.optJSONObject("review")
    val progress = review?.getJSONObject("progress")
    val state = progress?.optString("state")
    val doc = progress?.optJSONObject("doc")
    val changes = json.optJSONObject("changes")
    val end = changes?.str("end")
    val turns = remember(json) { json.optJSONArray("turns").objects() }
    val comments = remember(json) { json.optJSONArray("comments").objects() }
    val steps = remember(json) { doc?.optJSONArray("steps").objects() }
    val changed = remember(json) {
        changes?.optJSONArray("files").objects().isNotEmpty() ||
            turns.any { it.optJSONArray("files").objects().isNotEmpty() }
    }
    // The diff is what there is to read until the review is written.
    val tab = if (ui.tab != 0) ui.tab else if (state == "ready") BEHAVIOUR else CHANGES

    if (end != ui.textsOf) {
        ui.texts.clear()
        ui.textsOf = end
    }
    LaunchedEffect(end == null) { if (ui.seen == null) ui.seen = end }
    val viewed = remember(json) {
        json.optJSONArray("viewed").objects().associate { it.getString("path") to it.getString("hash") }
    }
    val groups = remember(json, tab) {
        if (tab == TURNS) turnGroups(turns) else changeGroups(changes, steps, turns)
    }
    // Built again only when something in it changes: a diff can be long.
    val folded = ui.folded.toMap()
    val texts = ui.texts.toMap()
    val model = remember(groups, comments, viewed, folded, ui.unfolded, texts) {
        reviewRows(groups, comments, viewed.takeIf { tab != TURNS }, folded, ui.unfolded, texts)
    }
    LaunchedEffect(model.wanted, detail.revision, store.connected) {
        for (path in model.wanted) {
            val lines = store.fileLines(node.id, path)
            if (lines != null) ui.texts[path] = lines else store.readFile(node.id, path)
        }
    }
    LaunchedEffect(model.lines) {
        for ((key, lines) in model.lines) {
            if (ui.coloured[key] == lines) continue
            val path = model.files.first { it.key == key }.path
            ui.colours[key] = withContext(Dispatchers.Default) { colour(path, lines) }
            ui.coloured[key] = lines
        }
    }
    val list = if (tab == TURNS) ui.turns else ui.changes
    LaunchedEffect(ui.goTo, model.rows.size) {
        val to = ui.goTo ?: return@LaunchedEffect
        val index = model.rows.indexOfFirst { it is ReviewRow.Head && it.file.key == to }
        // The heading over the comments that lost their lines is an item too.
        val before = if (model.rows.any { it is ReviewRow.Lost }) 1 else 0
        if (index >= 0) list.scrollToItem(index + before)
        ui.goTo = null
    }

    var jumping by remember { mutableStateOf(false) }
    Row(
        Modifier.fillMaxWidth().padding(start = 10.dp, end = 4.dp).heightIn(min = 44.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        for ((i, name) in listOf(BEHAVIOUR to "Behaviour", CHANGES to "Changes", TURNS to "Turns")) {
            val here = tab == i
            Box(
                Modifier.clickable { ui.tab = i; ui.picked = null }.heightIn(min = 44.dp).padding(horizontal = 6.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    name,
                    Modifier.drawBehind {
                        if (here) drawRect(p.accent, Offset(0f, size.height + 3.dp.toPx()), Size(size.width, 2.dp.toPx()))
                    },
                    color = if (here) p.ink else p.ink3,
                    fontWeight = if (here) FontWeight.SemiBold else FontWeight.Normal,
                )
            }
        }
        Box(Modifier.weight(1f))
        if (tab == CHANGES && model.files.isNotEmpty()) {
            Dim("${model.files.count { it.viewed }}/${model.files.size} viewed")
        }
        if (tab != BEHAVIOUR) {
            GlyphButton(R.drawable.ic_list_tree, "Files", p.ink2, enabled = model.files.isNotEmpty()) { jumping = true }
        }
    }
    HorizontalDivider(color = p.line)

    val said = when {
        state == "generating" && tab == BEHAVIOUR -> "Writing the review. The diff is under Changes and Turns meanwhile."
        state == "failed" && tab == BEHAVIOUR -> "Could not write the review: " + progress.getString("error")
        state == null && tab != TURNS && changed -> "No written review yet: this is the plain diff."
        else -> null
    }
    said?.let { Text(it, Modifier.padding(horizontal = 16.dp, vertical = 8.dp), color = p.ink2) }

    if (tab == BEHAVIOUR) {
        Column(
            Modifier.weight(1f).fillMaxWidth().verticalScroll(ui.behaviour).padding(horizontal = 16.dp, vertical = 8.dp),
        ) {
            if (doc != null) Behaviour(store, node, detail, doc, steps)
            else if (state != "generating") Dim("No written review.")
        }
    } else {
        Diffs(store, node, ui, model, list, tab == TURNS)
    }

    val waiting = unsent(comments)
    val tray = buildList {
        if (waiting.size == 1) add("1 comment waits for your verdict")
        if (waiting.size > 1) add("${waiting.size} comments wait for your verdict")
        val lost = model.rows.count { it is ReviewRow.Lost }
        if (lost == 1) add("1 comment is on a line that changed")
        if (lost > 1) add("$lost comments are on lines that changed")
        if (ui.seen != null && ui.seen != end) add("Changed since you looked")
    }
    val picked = ui.picked
    // Writing a comment takes the place of the verdict, so that the keyboard
    // never covers its buttons.
    if (picked != null) {
        LineComposer(ui, picked) { text, ask ->
            store.send(Commands.lineComment(node.id, picked.path, picked.lines, text, ask))
        }
        return
    }
    if (tray.isNotEmpty()) {
        Text(
            tray.joinToString("  ·  "), Modifier.fillMaxWidth().background(p.needBg).padding(horizontal = 16.dp, vertical = 6.dp),
            color = p.need, style = MaterialTheme.typography.bodySmall,
        )
    }
    Verdict(store, node, ui, review?.str("verdict"), end, changed, comments.filter { it.getString("id") in waiting })

    if (jumping) {
        Sheet("Files", { jumping = false }) {
            var section = -1
            for (file in model.files) {
                if (file.section != section) {
                    section = file.section
                    val title = groups[section].title
                    if (title.isNotEmpty()) {
                        Dim(title.substringBefore('\n').take(80), Modifier.padding(start = 16.dp, top = 8.dp))
                    }
                }
                Row(
                    Modifier.fillMaxWidth().clickable {
                        ui.folded[file.key] = false
                        ui.goTo = file.key
                        jumping = false
                    }.heightIn(min = 44.dp).padding(horizontal = 16.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Box(Modifier.width(16.dp)) { if (file.viewed) Glyph(R.drawable.ic_check, p.ink3, 16.dp) }
                    Column(Modifier.weight(1f)) {
                        Text(file.path.substringAfterLast('/'), color = if (file.viewed) p.ink3 else p.ink)
                        if ('/' in file.path) Dim(file.path.substringBeforeLast('/'))
                    }
                    if (file.comments > 0) Text("●${file.comments}", color = p.need, style = MaterialTheme.typography.bodySmall)
                    Counts(file)
                }
            }
        }
    }
}

@Composable
private fun Counts(file: ReviewFile) {
    val p = LocalPalette.current
    val small = MaterialTheme.typography.bodySmall
    Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
        if (file.added > 0) Text("+${file.added}", color = p.plus, style = small)
        if (file.removed > 0) Text("\u2212${file.removed}", color = p.bad, style = small)
    }
}

@Composable
private fun Behaviour(store: Store, node: Node, detail: Detail, doc: JSONObject, steps: List<JSONObject>) {
    val p = LocalPalette.current
    val ui = store.reviewUi(node.id)
    Text(
        doc.getString("lead"), Modifier.padding(bottom = 16.dp),
        fontSize = 17.sp, lineHeight = 24.sp, fontWeight = FontWeight.SemiBold,
    )
    // Examples name no file: the change's first with a language stands in.
    val path = steps.flatMap { it.optJSONArray("files").objects() }.map { it.getString("path") }
        .firstOrNull { codeLanguage(it) != null }.orEmpty()
    doc.getJSONArray("examples").objects().forEachIndexed { i, example ->
        HorizontalDivider(color = p.line)
        Column(Modifier.fillMaxWidth().padding(vertical = 8.dp)) {
            val command = example.getJSONObject("evidence").str("command")
            var shown by remember(i) { mutableStateOf(false) }
            Text(example.getString("input"))
            if (command == null) Dim("inferred, not run")
            else Row(
                Modifier.clickable(onClickLabel = "Show the command") { shown = !shown }.heightIn(min = 32.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Twisty(shown, p.here)
                Text("tested by running it", color = p.here, style = MaterialTheme.typography.bodySmall)
            }
            if (shown && command != null) Proof(store, node, detail, command)
            for ((label, key, tint) in listOf(Triple("Before", "before", p.del), Triple("After", "after", p.add))) {
                Row {
                    Text(label, Modifier.width(56.dp), color = p.ink3, style = MaterialTheme.typography.bodySmall)
                    Text(marked(example.getJSONObject(key), tint), Modifier.weight(1f))
                }
            }
            val code = example.getJSONArray("code").objects()
            if (code.isNotEmpty()) {
                Fold("Code: " + example.getString("input"), lines = 1) {
                    Lines(
                        path,
                        code.mapIndexed { n, line -> CodeLine(n + 1, n + 1, line.getString("kind"), line.getString("text")) },
                    )
                }
            }
        }
    }
    HorizontalDivider(color = p.line)
    for ((title, key) in listOf("Unchanged" to "unchanged", "Not sure about" to "unsure")) {
        val points = doc.getJSONArray(key).strings()
        if (points.isNotEmpty()) {
            Text(title, Modifier.padding(top = 20.dp, bottom = 6.dp), fontWeight = FontWeight.SemiBold)
            points.forEach { Text(it, color = p.ink2) }
        }
    }
    if (steps.isNotEmpty()) {
        LinkButton({ ui.tab = CHANGES }, Modifier.padding(top = 12.dp)) {
            Text("Walk through the changes in ${count(steps.size, "step")} ›")
        }
    }
}

/** The recorded command that shows an example. */
@Composable
private fun Proof(store: Store, node: Node, detail: Detail, item: String) {
    val p = LocalPalette.current
    val content = remember(item, detail.revision) {
        store.itemOf(node.id, item)?.getJSONObject("body")?.optJSONArray("content").objects()
            .firstOrNull { it.optString("type") == "command" }
    }
    if (content == null) {
        Dim("The command is further back in the chat.")
        if (detail.json.optBoolean("more_before")) {
            LinkButton({ store.page(node.id) }) { Text("Load earlier messages") }
        }
        return
    }
    val output = content.optString("output").lines()
    SelectionContainer {
        Text(
            buildString {
                append("$ ").append(content.optString("command"))
                if (output.size > 60) append("\n... ${output.size - 60} earlier lines")
                append("\n").append(output.takeLast(60).joinToString("\n"))
                content.str("exit_code")?.let { append("\nexit ").append(it) }
            },
            Modifier.fillMaxWidth().background(p.raised, Flat).padding(10.dp), color = p.ink2, style = Code,
        )
    }
}

/** The files under their headings in one list, each file's name staying on top. */
@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun ColumnScope.Diffs(
    store: Store, node: Node, ui: ReviewUi, model: ReviewRows, list: LazyListState, turns: Boolean,
) {
    val p = LocalPalette.current
    fun mark(file: ReviewFile, viewed: Boolean) {
        store.send(Commands.setViewed(node.id, file.path, if (viewed) file.hash else null))
        ui.picked = null
        if (viewed) {
            // Folded at once; then on to the next that is not read.
            ui.folded[file.key] = true
            ui.goTo = model.nextUnviewed(file.key)?.key ?: file.key
        } else {
            ui.folded.remove(file.key)
        }
    }
    fun tap(row: ReviewRow.Code, extend: Boolean) {
        val now = ui.picked?.takeIf { it.file == row.file.key }
        val lines = model.lines.getValue(row.file.key)
        ui.picked = if (extend && now != null && now.from in lines) {
            val from = lines.indexOf(now.from)
            now.copy(lines = lines.subList(minOf(from, row.index), maxOf(from, row.index) + 1).toList())
        } else if (now?.lines == listOf(row.line)) {
            null
        } else {
            Picked(row.file.key, row.file.path, row.line, listOf(row.line))
        }
    }
    LazyColumn(Modifier.weight(1f).fillMaxWidth(), state = list) {
        if (model.rows.isEmpty()) item(key = "none") { Dim("No changes to review yet.", Modifier.padding(16.dp)) }
        if (model.rows.any { it is ReviewRow.Lost }) item(key = "lost") {
            Text("Comments on lines that have changed", Modifier.padding(16.dp, 8.dp), fontWeight = FontWeight.SemiBold)
        }
        for (row in model.rows) {
            if (row is ReviewRow.Head) stickyHeader(key = row.key) { Head(row.file, ui, turns) { mark(row.file, it) } }
            else item(key = row.key, contentType = row.javaClass) {
                when (row) {
                    is ReviewRow.Lost -> Column(Modifier.padding(horizontal = 8.dp)) {
                        val anchor = row.comment.getJSONObject("anchor")
                        Text(
                            anchor.getString("path") + ":" + anchor.getInt("line") + "\n" + anchor.getString("quote"),
                            color = p.ink3, style = Code,
                        )
                        Comment(store, node.id, row.comment)
                    }
                    is ReviewRow.Section -> Column(Modifier.padding(start = 16.dp, end = 16.dp, top = 16.dp, bottom = 4.dp)) {
                        val title = remember(row.group.title) { markdownInline(row.group.title).text.substringBefore('\n') }
                        Text(title, style = MaterialTheme.typography.titleSmall, maxLines = 2, overflow = TextOverflow.Ellipsis)
                        if (row.group.why.isNotBlank()) Markup(row.group.why, style = MaterialTheme.typography.bodyLarge.copy(color = p.ink2))
                        if (row.group.shared.isNotEmpty()) {
                            val others = row.group.shared.mapNotNull { store.node(it)?.title }.joinToString(", ")
                            Text(
                                "${others.ifEmpty { "Other agents" }} worked in the same directory, so some of this may be theirs.",
                                color = p.ink2,
                            )
                        }
                    }
                    is ReviewRow.Code -> CodeRow(
                        row.line, row.words, ui.colours[row.file.key]?.get(row.line),
                        ui.picked?.let { it.file == row.file.key && row.line in it.lines } == true,
                        Modifier.combinedClickable(
                            onLongClickLabel = "Select to here", onLongClick = { tap(row, true) },
                        ) { tap(row, false) },
                    )
                    is ReviewRow.Gap -> Text(
                        "⋯ " + when {
                            row.opening -> "reading…"
                            row.hidden != null -> count(row.hidden, "unchanged line")
                            else -> "unchanged lines below"
                        },
                        Modifier.fillMaxWidth().background(p.raised).clickable {
                            ui.picked = null
                            ui.unfolded += gapKey(row.file.key, row.n)
                        }.heightIn(min = 36.dp).padding(horizontal = 16.dp, vertical = 9.dp),
                        color = p.ink3, style = MaterialTheme.typography.bodySmall,
                    )
                    is ReviewRow.NoText -> Dim(
                        row.file.change.replaceFirstChar(Char::uppercase) + ", no text to show",
                        Modifier.padding(16.dp, 8.dp),
                    )
                    is ReviewRow.End -> Box(Modifier.fillMaxWidth().padding(8.dp), contentAlignment = Alignment.CenterEnd) {
                        val next = model.nextUnviewed(row.file.key)
                        SecondaryButton({ mark(row.file, true) }) {
                            Labelled(
                                R.drawable.ic_check,
                                if (next == null || next.key == row.file.key) "Viewed" else "Viewed, next file",
                            )
                        }
                    }
                    is ReviewRow.Thread -> Box(Modifier.padding(end = 8.dp, top = 4.dp, bottom = 4.dp)) {
                        Comment(store, node.id, row.comment)
                    }
                    is ReviewRow.Head -> {}
                }
            }
        }
    }
}

@Composable
private fun Head(file: ReviewFile, ui: ReviewUi, turns: Boolean, mark: (Boolean) -> Unit) {
    val p = LocalPalette.current
    Row(
        Modifier.fillMaxWidth().background(p.raised).border(0.5.dp, p.line)
            .clickable { ui.folded[file.key] = file.open; ui.picked = null }
            .heightIn(min = 44.dp).padding(start = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Twisty(file.open, p.ink3)
        val change = when (file.change) {
            "added" -> "  (new)"
            "deleted" -> "  (deleted)"
            "renamed" -> "  (renamed)"
            else -> ""
        }
        // The name is what matters, so a long folder is cut at its start.
        Column(Modifier.weight(1f).padding(vertical = 4.dp)) {
            Text(file.path.substringAfterLast('/') + change, style = Code, maxLines = 2)
            if ('/' in file.path) {
                Text(
                    file.path.substringBeforeLast('/'), color = p.ink3, style = MaterialTheme.typography.bodySmall,
                    maxLines = 1, overflow = TextOverflow.StartEllipsis,
                )
            }
        }
        if (file.comments > 0) Text("●${file.comments}", color = p.need, style = MaterialTheme.typography.bodySmall)
        Counts(file)
        if (!turns && file.hash.isNotEmpty()) {
            val tint = if (file.viewed) p.here else p.ink3
            Row(
                Modifier.clickable(onClickLabel = if (file.viewed) "Not viewed" else "Viewed") { mark(!file.viewed) }
                    .heightIn(min = 44.dp).padding(horizontal = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(3.dp),
            ) {
                Glyph(if (file.viewed) R.drawable.ic_circle_check else R.drawable.ic_check, tint, 16.dp)
                Text("viewed", color = tint, style = MaterialTheme.typography.bodySmall)
            }
        } else {
            Box(Modifier.width(8.dp))
        }
    }
}

@Composable
private fun LineComposer(ui: ReviewUi, picked: Picked, send: (String, Boolean) -> Unit) {
    val p = LocalPalette.current
    val clipboard = LocalClipboardManager.current
    BackHandler { ui.picked = null }
    fun go(ask: Boolean) {
        send(ui.comment.trim(), ask)
        ui.comment = ""
        ui.picked = null
    }
    HorizontalDivider(color = p.edge)
    Column(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 4.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            val lines = picked.lines
            val at = if (lines.size == 1) "Line ${lines[0].number}" else "Lines ${lines.first().number}–${lines.last().number}"
            Dim(
                "$at of ${picked.path.substringAfterLast('/')}" + if (lines.size == 1) " · hold another for a range" else "",
                Modifier.weight(1f),
            )
            GlyphButton(R.drawable.ic_copy, "Copy the lines", p.ink2, size = 16.dp) {
                clipboard.setText(AnnotatedString(lines.joinToString("\n") { it.text }))
            }
            GlyphButton(R.drawable.ic_x, "Cancel", p.ink2, size = 16.dp) { ui.picked = null }
        }
        OutlinedTextField(
            ui.comment, { ui.comment = it }, Modifier.fillMaxWidth(),
            placeholder = { Text("Comment") }, maxLines = 4,
        )
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            FlatButton({ go(false) }, enabled = ui.comment.isNotBlank()) { Text("Add to review") }
            SecondaryButton({ go(true) }, enabled = ui.comment.isNotBlank()) { Text("Ask now") }
        }
    }
}

/** Accept or send back, choosing which of the waiting comments go along. */
@Composable
private fun Verdict(
    store: Store, node: Node, ui: ReviewUi, verdict: String?, end: String?, changed: Boolean,
    waiting: List<JSONObject>,
) {
    val p = LocalPalette.current
    val context = LocalContext.current
    if (verdict != null) {
        Dim(if (verdict == "accepted") "Accepted" else "Sent back to the agent", Modifier.padding(16.dp, 10.dp))
        return
    }
    if (!changed) return
    // True to accept, false to send back, while the sheet is up.
    var asking by remember { mutableStateOf<Boolean?>(null) }
    var note by remember { mutableStateOf("") }
    var left by remember { mutableStateOf(emptySet<String>()) }
    fun decide(accept: Boolean, send: List<String>?) = store.send(
        Commands.decide(node.id, accept, note.trim().takeIf { !accept && it.isNotEmpty() }, end, send),
    )
    fun press(accept: Boolean) {
        if (ui.seen != null && ui.seen != end) {
            ui.seen = end
            Toast.makeText(context, "The changes moved while you were looking: check, then press again", Toast.LENGTH_LONG).show()
        } else if (accept && waiting.isEmpty()) {
            decide(true, null)
        } else {
            left = emptySet()
            asking = accept
        }
    }
    HorizontalDivider(color = p.line)
    Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 6.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        FlatButton({ press(true) }, enabled = store.connected) { Text("Accept") }
        SecondaryButton({ press(false) }, enabled = store.connected) { Text("Send back") }
    }
    val accept = asking ?: return
    Sheet(if (accept) "Accept" else "Send back", { asking = null }) {
        val chosen = waiting.map { it.getString("id") }.filter { it !in left }
        Column(Modifier.padding(horizontal = 16.dp, vertical = 8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            if (!accept) {
                OutlinedTextField(
                    note, { note = it }, Modifier.fillMaxWidth(),
                    placeholder = { Text("Say what to change") }, maxLines = 5,
                )
            }
            FlatButton({
                decide(accept, chosen)
                asking = null
                note = ""
            }) {
                val verb = if (accept) "Accept" else "Send back"
                Text(
                    when {
                        waiting.isEmpty() -> verb
                        chosen.isEmpty() -> "$verb, without the comments"
                        else -> "$verb with ${count(chosen.size, "comment")}"
                    },
                )
            }
        }
        for (comment in waiting) {
            val id = comment.getString("id")
            val anchor = comment.getJSONObject("anchor")
            Row(
                Modifier.fillMaxWidth().clickable { left = if (id in left) left - id else left + id }
                    .heightIn(min = 44.dp).padding(horizontal = 16.dp, vertical = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Box(Modifier.width(18.dp).heightIn(min = 18.dp).border(1.dp, p.edge, Flat), contentAlignment = Alignment.Center) {
                    if (id !in left) Glyph(R.drawable.ic_check, p.accent, 14.dp)
                }
                Column(Modifier.weight(1f)) {
                    Dim(anchor.getString("path").substringAfterLast('/') + ":" + anchor.getInt("line"))
                    Text(comment.getString("text"), maxLines = 3, overflow = TextOverflow.Ellipsis)
                }
            }
        }
    }
}
