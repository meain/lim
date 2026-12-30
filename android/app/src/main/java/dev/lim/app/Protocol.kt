package dev.lim.app

// The wire shapes of lim-proto that the app reads and writes. No Android here.

import org.json.JSONArray
import org.json.JSONObject

/** `null` for a missing or JSON null value, unlike [JSONObject.optString]. */
fun JSONObject.str(key: String): String? = if (isNull(key)) null else optString(key)

fun JSONArray?.objects(): List<JSONObject> =
    if (this == null) emptyList() else List(length()) { getJSONObject(it) }

fun JSONArray?.strings(): List<String> =
    if (this == null) emptyList() else List(length()) { getString(it) }

data class Node(
    val id: String,
    val parent: String?,
    val title: String,
    /** note, task, agent, file, artifact, widget or terminal. */
    val type: String,
    val kind: JSONObject,
    val raw: String,
) {
    /** Whether this is an HTML page, which is rendered. */
    val isPage: Boolean
        get() = when (type) {
            "artifact" -> kind.optString("mime") == "text/html"
            "file" -> kind.optString("path").lowercase().let { it.endsWith(".html") || it.endsWith(".htm") }
            else -> false
        }

    /** The mark that makes the row stand out: a colour, an emoji or both. */
    val markColor get() = JSONObject(raw).optJSONObject("mark")?.str("color")
    val markEmoji get() = JSONObject(raw).optJSONObject("mark")?.str("emoji")

    /** A task says so in its kind, any other node on itself. */
    val done get() = kind.optBoolean("done") || JSONObject(raw).optBoolean("done")
    val status get() = kind.optJSONObject("status")?.optString("state")

    // JSONObject has no equality, so compare what it was read from.
    override fun equals(other: Any?) = other is Node && other.raw == raw
    override fun hashCode() = raw.hashCode()
}

data class Row(val depth: Int, val node: Node)

fun node(o: JSONObject): Node {
    val kind = o.getJSONObject("kind")
    return Node(o.getString("id"), o.str("parent"), o.getString("title"), kind.getString("type"), kind, o.toString())
}

fun rows(json: String): List<Row> =
    JSONArray(json).objects().map { Row(it.getInt("depth"), node(it.getJSONObject("node"))) }

/** The rows to show: everything under a collapsed node is left out. */
fun visible(rows: List<Row>, collapsed: Set<String>): List<Row> {
    var hidden = Int.MAX_VALUE
    return rows.filter {
        if (it.depth > hidden) return@filter false
        hidden = if (it.node.id in collapsed) it.depth else Int.MAX_VALUE
        true
    }
}

/** The done nodes and everything under them, which are greyed. */
fun faded(rows: List<Row>): Set<String> {
    var under = Int.MAX_VALUE
    return rows.mapNotNullTo(HashSet()) {
        if (it.depth <= under) under = if (it.node.done) it.depth else Int.MAX_VALUE
        it.node.id.takeIf { _ -> under != Int.MAX_VALUE }
    }
}

data class Option(val id: String, val label: String, val kind: String = "")

data class Ask(
    val id: String,
    val agent: String,
    /** permission, question or review. */
    val type: String,
    val title: String,
    val detail: String?,
    val options: List<Option>,
    val freeText: Boolean,
)

fun asks(json: String): List<Ask> = JSONArray(json).objects().map { o ->
    val kind = o.getJSONObject("kind")
    val type = kind.getString("type")
    Ask(
        id = o.getString("id"),
        agent = o.getString("agent"),
        type = type,
        title = kind.str("title") ?: kind.str("question") ?: kind.str("summary") ?: "",
        detail = kind.str("detail"),
        options = kind.optJSONArray("options").objects()
            .map { Option(it.getString("id"), it.getString("label"), it.optString("kind")) },
        freeText = kind.optBoolean("free_text"),
    )
}

data class Harness(
    val id: String,
    val label: String,
    /** Why it cannot be started. */
    val unavailable: String?,
    val models: List<Option>,
    val modes: List<Option>,
)

data class StartOptions(
    /** The server's default first. */
    val harnesses: List<Harness> = emptyList(),
    val defaultCwd: String? = null,
    /** Configured ones, then recent ones. */
    val directories: List<String> = emptyList(),
)

private fun choices(a: JSONArray?) = a.objects().map { Option(it.getString("id"), it.getString("label")) }

fun startOptions(json: String): StartOptions {
    val o = JSONObject(json)
    return StartOptions(
        o.optJSONArray("harnesses").objects().map {
            Harness(
                it.getString("id"), it.getString("label"), it.str("unavailable"),
                choices(it.optJSONArray("models")), choices(it.optJSONArray("modes")),
            )
        },
        o.str("default_cwd"),
        (o.optJSONArray("directories").strings() + o.optJSONArray("recent").strings()).distinct(),
    )
}

/** One line of a diff with its number on each side. */
data class CodeLine(val old: Int?, val new: Int?, val kind: String, val text: String) {
    /** Which side a comment here counts in, and its number there. */
    val side get() = if (kind == "remove") "old" else "new"
    val number get() = (if (kind == "remove") old else new)!!
}

/** The lines of each hunk of a `FileDiff`, numbered. */
fun codeLines(file: JSONObject): List<List<CodeLine>> = file.optJSONArray("hunks").objects().map { hunk ->
    var old = hunk.getInt("old_start")
    var new = hunk.getInt("new_start")
    hunk.getJSONArray("lines").objects().map {
        val kind = it.getString("kind")
        CodeLine(
            if (kind == "add") null else old++,
            if (kind == "remove") null else new++,
            kind,
            it.getString("text"),
        )
    }
}

/**
 * The index of the line a `line` anchor goes under, its last one; null when the
 * diff no longer has those lines.
 */
fun placeOf(anchor: JSONObject, lines: List<CodeLine>): Int? {
    val line = anchor.getInt("line")
    val side = anchor.str("side")
    val quote = anchor.getString("quote").split("\n")
    for (i in lines.indices) {
        val first = lines[i]
        // Comments from before there were sides match either number.
        val here = if (side == null) first.new == line || first.old == line
        else (if (side == "old") first.old else first.new) == line
        if (!here) continue
        // A range from one side skips the other side's lines.
        val rest = (i until lines.size).filter { side == null || lines[it].kind == "context" || lines[it].side == side || it == i }
        if (rest.size >= quote.size && quote.indices.all { lines[rest[it]].text == quote[it] }) return rest[quote.size - 1]
    }
    return null
}

/** Line comments the agent has not been given. */
fun unsent(comments: List<JSONObject>): List<String> = comments
    .filter { it.getJSONObject("anchor").getString("type") == "line" && !it.optBoolean("sent") && !it.optBoolean("resolved") }
    .map { it.getString("id") }

/** A subagent or a background command of an agent. */
data class Job(
    val id: String,
    /** The subagent that started it; null for the agent itself. */
    val parent: String?,
    /** subagent or command. */
    val kind: String,
    val title: String,
    /** running, done, failed or stopped. */
    val state: String,
    /** What a subagent is doing now. */
    val step: String?,
    val startedAt: Long,
    /** The transcript item that shows it. */
    val item: String?,
) {
    val running get() = state == "running"
}

fun jobs(agent: JSONObject): List<Job> = agent.optJSONArray("jobs").objects().map {
    Job(
        it.getString("id"), it.str("parent"), it.getString("kind"), it.getString("title"),
        it.getString("state"), it.str("step"), it.optLong("started_at"), it.str("item"),
    )
}

/** What the closed bar says. */
fun jobSummary(jobs: List<Job>): String {
    val running = jobs.filter { it.running }
    fun count(kind: String) = running.count { it.kind == kind }
        .takeIf { it > 0 }?.let { "$it $kind" + if (it > 1) "s" else "" }
    val parts = listOfNotNull(count("subagent"), count("command"))
    return if (parts.isEmpty()) "${jobs.size} finished" else parts.joinToString(" · ") + " running"
}

sealed interface JobRow {
    val depth: Int

    /** [open] is null when nothing is under it; [live] when it or something under it runs. */
    data class One(override val depth: Int, val job: Job, val open: Boolean?, val live: Boolean) : JobRow

    /** The fold over the finished ones of one level. */
    data class Finished(override val depth: Int, val parent: String?, val count: Int, val open: Boolean) : JobRow
}

/** The tree, level by level: the running ones, then a fold of the rest. */
fun jobRows(jobs: List<Job>, shut: Set<String>, unfolded: Set<String?>): List<JobRow> {
    val ids = jobs.mapTo(HashSet()) { it.id }
    // One whose parent was dropped moves up to the top.
    val under = jobs.groupBy { job -> job.parent?.takeIf { it in ids } }
    fun live(job: Job): Boolean = job.running || under[job.id].orEmpty().any(::live)
    val out = mutableListOf<JobRow>()
    fun level(parent: String?, depth: Int) {
        val (running, finished) = under[parent].orEmpty().partition(::live)
        fun push(job: Job) {
            val open = if (job.id in under) job.id !in shut else null
            out += JobRow.One(depth, job, open, live(job))
            if (open == true) level(job.id, depth + 1)
        }
        running.forEach(::push)
        if (finished.isEmpty()) return
        val open = parent in unfolded
        out += JobRow.Finished(depth, parent, finished.size, open)
        if (open) finished.forEach(::push)
    }
    level(null, 0)
    return out
}

/** Builders for `Command`. */
object Commands {
    private fun command(type: String, vararg fields: Pair<String, Any?>): String {
        val o = JSONObject().put("type", type)
        for ((key, value) in fields) o.put(key, value ?: JSONObject.NULL)
        return o.toString()
    }

    fun prompt(node: String, text: String) = command("prompt", "node" to node, "text" to text)
    fun interrupt(node: String) = command("interrupt", "node" to node)
    fun resume(node: String) = command("resume", "node" to node)
    fun stopJob(node: String, job: String) = command("stop_job", "node" to node, "job" to job)
    fun choose(ask: String, option: String) =
        command("answer", "ask" to ask, "answer" to JSONObject().put("type", "option").put("id", option))
    fun reply(ask: String, text: String) =
        command("answer", "ask" to ask, "answer" to JSONObject().put("type", "text").put("text", text))
    fun openReview(node: String) = command("open_review", "node" to node)
    /** [end] is the snapshot the reader saw; [comments] the unsent ones to send. */
    fun decide(node: String, accept: Boolean, note: String?, end: String? = null, comments: List<String>? = null) = command(
        "decide_review", "node" to node,
        "verdict" to if (accept) "accepted" else "sent_back", "note" to note,
        "end" to end, "comments" to comments?.let { JSONArray(it) },
    )
    fun setViewed(node: String, path: String, hash: String?) =
        command("set_viewed", "node" to node, "path" to path, "hash" to hash)
    /** A comment on a line of the changes; [ask] sends it to the agent at once. */
    fun lineComment(node: String, path: String, line: CodeLine, text: String, ask: Boolean) = command(
        "add_comment", "node" to node,
        "anchor" to JSONObject().put("type", "line").put("path", path).put("line", line.number)
            .put("side", line.side).put("quote", line.text),
        "text" to text, "to" to if (ask) node else null,
    )
    fun restartTerminal(node: String) = command("restart_terminal", "node" to node)
    fun taskDone(node: String, done: Boolean) = command("set_task_done", "node" to node, "done" to done)

    fun comment(node: String, revision: Long, block: Block, text: String, to: String?) = command(
        "add_comment", "node" to node,
        "anchor" to JSONObject().put("type", "text").put("revision", revision)
            .put("start", block.start).put("end", block.end).put("quote", block.source),
        "text" to text, "to" to to,
    )
    fun replyComment(node: String, comment: String, text: String) =
        command("reply_comment", "node" to node, "comment" to comment, "text" to text)
    fun resolveComment(node: String, comment: String) =
        command("resolve_comment", "node" to node, "comment" to comment)

    /** The server titles it, and picks the directory. A null [run] is a shell. */
    fun newTerminal(parent: String?, run: String?) = command(
        "add_node", "parent" to parent, "index" to null, "title" to "",
        "node" to JSONObject().put("type", "terminal").put("cwd", "").put("command", run ?: JSONObject.NULL),
    )

    /** An empty [harness] or [cwd] means the server's default. */
    fun startAgent(
        parent: String?, title: String, harness: String, cwd: String, prompt: String?,
        model: String? = null, mode: String? = null,
    ) = command(
        "add_node", "parent" to parent, "index" to null, "title" to title,
        "node" to JSONObject().put("type", "agent").put("harness", harness).put("cwd", cwd)
            .put("prompt", prompt ?: JSONObject.NULL)
            .put("model", model ?: JSONObject.NULL).put("mode", mode ?: JSONObject.NULL),
    )
}
