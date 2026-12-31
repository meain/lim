package dev.lim.app

// A review's diff as rows: sections, their files, the lines and what hangs
// under them. As lim-desktop's view_state/diff.rs builds it. No Android here.

import org.json.JSONObject

/** Context lines git leaves around a change. */
private const val CONTEXT = 3

/** Files under one heading: a walkthrough step, a folder or a turn. */
data class FileGroup(
    val title: String,
    val why: String,
    /** Other agents whose edits may be in this turn. */
    val shared: List<String>,
    val files: List<JSONObject>,
)

private fun folder(file: JSONObject) = file.getString("path").let { it.substring(0, it.lastIndexOf('/') + 1) }

/**
 * What the changes tab lists: by the steps of the written review, else by
 * folder. The files are the diff since the last accept, or failing that whatever
 * the review or the turns hold.
 */
fun changeGroups(changes: JSONObject?, steps: List<JSONObject>, turns: List<JSONObject>): List<FileGroup> {
    val left = if (changes != null) changes.optJSONArray("files").objects().toMutableList() else {
        steps.flatMap { it.optJSONArray("files").objects() }
            .ifEmpty { turns.flatMap { it.optJSONArray("files").objects() } }
            .distinctBy { it.getString("path") }.toMutableList()
    }
    val groups = mutableListOf<FileGroup>()
    for (step in steps) {
        val files = step.optJSONArray("files").objects().mapNotNull { wanted ->
            val i = left.indexOfFirst { it.getString("path") == wanted.getString("path") }
            if (i < 0) null else left.removeAt(i)
        }
        if (files.isNotEmpty()) groups.add(FileGroup(step.getString("title"), step.optString("reason"), emptyList(), files))
    }
    if (groups.isNotEmpty()) {
        if (left.isNotEmpty()) groups.add(FileGroup("Other changes", "Not in the written walkthrough.", emptyList(), left))
        return groups
    }
    return left.sortedWith(compareBy({ folder(it) }, { it.getString("path") })).groupBy(::folder)
        .map { (dir, files) -> FileGroup(dir, "", emptyList(), files) }
}

/** What the turns tab lists. */
fun turnGroups(turns: List<JSONObject>): List<FileGroup> = turns.mapIndexed { i, turn ->
    FileGroup(
        "Turn ${i + 1}: ${turn.optString("prompt")}", turn.str("summary").orEmpty(),
        turn.optJSONArray("shared_with").strings(), turn.optJSONArray("files").objects(),
    )
}

/**
 * The changed middle of two lines that replace one another, or null if they have
 * too little in common for it to say anything.
 */
fun changedWords(a: String, b: String): Pair<IntRange, IntRange>? {
    fun word(c: Char?) = c != null && (c.isLetterOrDigit() || c == '_')
    var head = a.commonPrefixWith(b).length
    // Not from the middle of a word.
    while (head > 0 && word(a[head - 1]) && (word(a.getOrNull(head)) || word(b.getOrNull(head)))) head--
    var tail = a.substring(head).commonSuffixWith(b.substring(head)).length
    while (tail > 0 && word(a[a.length - tail]) &&
        (word(a.getOrNull(a.length - tail - 1)) || word(b.getOrNull(b.length - tail - 1)))
    ) tail--
    val common = a.substring(0, head).trim().length + a.substring(a.length - tail).trim().length
    return if (common > 1) (head until a.length - tail) to (head until b.length - tail) else null
}

/** What differs in each removed line and the added line that replaced it, by index. */
fun markWords(lines: List<CodeLine>): Map<Int, IntRange> {
    val out = mutableMapOf<Int, IntRange>()
    var at = 0
    fun run(from: Int, kind: String): Int {
        var i = from
        while (i < lines.size && lines[i].kind == kind) i++
        return i - from
    }
    while (at < lines.size) {
        val removed = run(at, "remove")
        if (removed == 0) {
            at++
            continue
        }
        val added = run(at + removed, "add")
        for (i in 0 until minOf(removed, added)) {
            val old = at + i
            val new = at + removed + i
            val (a, b) = changedWords(lines[old].text, lines[new].text) ?: continue
            if (!a.isEmpty()) out[old] = a
            if (!b.isEmpty()) out[new] = b
        }
        at += removed + added
    }
    return out
}

data class ReviewFile(
    /** Names it among the files: the path, and on the turns tab its turn too. */
    val key: String,
    val path: String,
    val change: String,
    val hash: String,
    val added: Int,
    val removed: Int,
    val comments: Int,
    val viewed: Boolean,
    val open: Boolean,
    val section: Int,
)

sealed interface ReviewRow {
    val key: String

    data class Section(val index: Int, val group: FileGroup) : ReviewRow {
        override val key get() = "s$index"
    }
    data class Head(val file: ReviewFile) : ReviewRow {
        override val key get() = "f${file.key}"
    }
    /** [index] counts the lines shown of the file. */
    data class Code(val file: ReviewFile, val index: Int, val line: CodeLine, val words: IntRange?) : ReviewRow {
        override val key get() = "l${file.key}:${line.old}:${line.new}"
    }
    /** Unchanged lines left out: the file's [n]th gap, and how many if known. */
    data class Gap(val file: ReviewFile, val n: Int, val hidden: Int?, val opening: Boolean) : ReviewRow {
        override val key get() = "g${file.key}:$n"
    }
    data class NoText(val file: ReviewFile) : ReviewRow {
        override val key get() = "n${file.key}"
    }
    /** The end of a file that is not marked as viewed yet. */
    data class End(val file: ReviewFile) : ReviewRow {
        override val key get() = "e${file.key}"
    }
    data class Thread(val comment: JSONObject) : ReviewRow {
        override val key get() = "c" + comment.getString("id")
    }
    /** A comment whose lines are not in the diff. */
    data class Lost(val comment: JSONObject) : ReviewRow {
        override val key get() = "o" + comment.getString("id")
    }
}

class ReviewRows(
    val rows: List<ReviewRow>,
    val files: List<ReviewFile>,
    /** The lines shown of each open file. */
    val lines: Map<String, List<CodeLine>>,
    /** Files whose text is needed to show what was asked for. */
    val wanted: Set<String>,
) {
    /** The file after [key] that is still to be read, from the top again at the end. */
    fun nextUnviewed(key: String): ReviewFile? {
        val i = files.indexOfFirst { it.key == key }
        return (files.drop(i + 1) + files.take(maxOf(i, 0))).firstOrNull { !it.viewed }
    }
}

/** Unresolved comments on lines of code. */
fun lineComments(comments: List<JSONObject>) = comments.filter {
    it.getJSONObject("anchor").getString("type") == "line" && !it.optBoolean("resolved")
}

fun gapKey(file: String, n: Int) = "$file#$n"

/**
 * [viewed] is path to hash; null on the turns tab, which marks nothing and has no
 * whole files to show. [folded] overrides what the mark says.
 */
fun reviewRows(
    groups: List<FileGroup>,
    comments: List<JSONObject>,
    viewed: Map<String, String>?,
    folded: Map<String, Boolean>,
    unfolded: Set<String>,
    texts: Map<String, List<String>>,
): ReviewRows {
    val rows = mutableListOf<ReviewRow>()
    val files = mutableListOf<ReviewFile>()
    val shown = mutableMapOf<String, List<CodeLine>>()
    val wanted = mutableSetOf<String>()
    val open = lineComments(comments)
    val placed = mutableSetOf<String>()
    // May still be found once their file is loaded.
    val pending = mutableSetOf<String>()
    val turns = viewed == null
    groups.forEachIndexed { section, group ->
        if (group.title.isNotEmpty()) rows.add(ReviewRow.Section(section, group))
        for (diff in group.files) {
            val path = diff.getString("path")
            val key = if (turns) "$section:$path" else path
            val hash = diff.optString("hash")
            val marked = hash.isNotEmpty() && viewed?.get(path) == hash
            val isOpen = !(folded[key] ?: marked)
            val mine = open.filter { it.getJSONObject("anchor").getString("path") == path }
            val hunks = codeLines(diff)
            val file = ReviewFile(
                key, path, diff.optString("change", "modified"), hash,
                hunks.sumOf { h -> h.count { it.kind == "add" } },
                hunks.sumOf { h -> h.count { it.kind == "remove" } },
                mine.size, marked, isOpen, section,
            )
            files.add(file)
            rows.add(ReviewRow.Head(file))
            val text = if (turns) null else texts[path]
            val body = body(file, hunks, mine, text, unfolded, !turns, wanted, pending)
            val lines = body.filterIsInstance<Item.Line>().map { it.line }
            val words = markWords(lines)
            val threads = mutableMapOf<Int, MutableList<JSONObject>>()
            for (comment in mine) {
                val id = comment.getString("id")
                if (id in placed) continue
                val at = placeOf(comment.getJSONObject("anchor"), lines) ?: continue
                placed.add(id)
                threads.getOrPut(at) { mutableListOf() }.add(comment)
            }
            if (!isOpen) continue
            shown[key] = lines
            if (hunks.isEmpty()) rows.add(ReviewRow.NoText(file))
            var index = 0
            for (item in body) {
                when (item) {
                    is Item.Gap -> rows.add(ReviewRow.Gap(file, item.n, item.hidden, item.opening))
                    is Item.Line -> {
                        rows.add(ReviewRow.Code(file, index, item.line, words[index]))
                        threads[index]?.forEach { rows.add(ReviewRow.Thread(it)) }
                        index++
                    }
                }
            }
            if (!turns && !marked && hash.isNotEmpty()) rows.add(ReviewRow.End(file))
        }
    }
    if (!turns) {
        val lost = open.filter { it.getString("id").let { id -> id !in placed && id !in pending } }
        rows.addAll(0, lost.map { ReviewRow.Lost(it) })
    }
    return ReviewRows(rows, files, shown, wanted)
}

private sealed interface Item {
    data class Line(val line: CodeLine) : Item
    data class Gap(val n: Int, val hidden: Int?, val opening: Boolean) : Item
}

/** A file's lines with the gaps between its hunks. */
private fun body(
    file: ReviewFile,
    hunks: List<List<CodeLine>>,
    comments: List<JSONObject>,
    text: List<String>?,
    unfolded: Set<String>,
    whole: Boolean,
    wanted: MutableSet<String>,
    pending: MutableSet<String>,
): List<Item> {
    val out = mutableListOf<Item>()
    if (hunks.isEmpty()) return out
    // Only a file that was there before has lines the diff leaves out.
    val gaps = whole && (file.change == "modified" || file.change == "renamed")
    // The next new and old line numbers not yet shown.
    var newAt = 1
    var oldAt = 1
    fun gap(n: Int, from: Int, until: Int?, old: Int) {
        val commented = comments.filter {
            val anchor = it.getJSONObject("anchor")
            val line = anchor.getInt("line")
            anchor.str("side") != "old" && line >= from && (until == null || line < until)
        }
        val asked = commented.isNotEmpty() || gapKey(file.key, n) in unfolded
        if (asked && text == null) {
            // A folded file is not read for what nobody sees.
            if (file.open) wanted.add(file.path)
            commented.forEach { pending.add(it.getString("id")) }
        }
        if (asked && text != null) {
            val end = minOf(until ?: (text.size + 1), text.size + 1)
            for (new in from until end) out.add(Item.Line(CodeLine(old + (new - from), new, "context", text[new - 1])))
        } else {
            out.add(Item.Gap(n, until?.minus(from), asked))
        }
    }
    val raw = hunks
    raw.forEachIndexed { n, hunk ->
        val start = hunk.firstNotNullOfOrNull { it.new }
        if (gaps && start != null && start > newAt) gap(n, newAt, start, oldAt)
        for (line in hunk) {
            out.add(Item.Line(line))
            line.old?.let { oldAt = it + 1 }
            line.new?.let { newAt = it + 1 }
        }
    }
    if (!gaps) return out
    // Whether there is more below is only certain with the text in hand.
    val trailing = hunks.last().reversed().takeWhile { it.kind == "context" }.size
    val more = if (text != null) text.size >= newAt else trailing >= CONTEXT
    if (more) gap(hunks.size, newAt, text?.let { it.size + 1 }, oldAt)
    return out
}

/** The language a file is coloured as; null for none. */
fun codeLanguage(path: String): String? {
    val name = path.substringAfterLast('/')
    if (name == "Makefile") return "make"
    if (name == "Dockerfile") return "Dockerfile"
    if ('.' !in name) return null
    return when (name.substringAfterLast('.')) {
        "rs" -> "rust"
        "go" -> "go"
        "py" -> "python"
        "rb" -> "ruby"
        "js", "jsx", "mjs", "cjs" -> "javascript"
        "ts" -> "typescript"
        "tsx" -> "tsx"
        "c", "h" -> "c"
        "cc", "cpp", "hpp" -> "cpp"
        "cs" -> "csharp"
        "java" -> "java"
        "kt", "kts" -> "kotlin"
        "swift" -> "swift"
        "sh", "bash", "zsh" -> "bash"
        "css", "scss" -> "css"
        "html" -> "html"
        "json", "jsonc" -> "json"
        "md" -> "markdown"
        "sql" -> "sql"
        "toml" -> "toml"
        "yaml", "yml" -> "yaml"
        "nix" -> "nix"
        else -> null
    }
}

/** A coloured part of one line. */
data class Span<T>(val start: Int, val end: Int, val style: T)

/** Cuts marks in [lines] joined by newlines into each line's own. */
fun <T> perLine(lines: List<String>, marks: List<Span<T>>): List<List<Span<T>>> {
    var at = 0
    var first = 0
    return lines.map { line ->
        val start = at
        val end = start + line.length
        at = end + 1
        while (first < marks.size && marks[first].end <= start) first++
        marks.asSequence().drop(first).takeWhile { it.start < end }
            .map { Span(maxOf(it.start, start) - start, minOf(it.end, end) - start, it.style) }
            .filter { it.end > it.start }.toList()
    }
}

/**
 * The colours of a run of diff lines, the old and the new side each read as the
 * code it was. [colour] takes a piece of code.
 */
fun <T> colourDiff(lines: List<CodeLine>, colour: (String) -> List<Span<T>>): List<List<Span<T>>> {
    val out = MutableList(lines.size) { emptyList<Span<T>>() }
    for (side in listOf("remove", "add")) {
        if (lines.none { it.kind == side }) continue
        val at = lines.indices.filter { lines[it].kind == side || lines[it].kind == "context" }
        val texts = at.map { lines[it].text }
        at.zip(perLine(texts, colour(texts.joinToString("\n")))).forEach { (i, spans) -> out[i] = spans }
    }
    // Nothing added or removed, as in an unfolded stretch.
    if (lines.all { it.kind == "context" }) {
        val texts = lines.map { it.text }
        return perLine(texts, colour(texts.joinToString("\n")))
    }
    return out
}

/** Where [at] of [text] lands once its tabs are four spaces. */
fun untabbed(text: String, at: Int) = at + 3 * text.substring(0, at.coerceAtMost(text.length)).count { it == '\t' }
