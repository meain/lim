package dev.lim.app

// The wire shapes of lim-proto that the app reads and writes. No Android here.

import org.json.JSONArray
import org.json.JSONObject
import uniffi.lim_ffi.NoteUnit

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
    /** note, agent, file, artifact, widget or terminal. */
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

    /** For what is read on demand, parsed once. */
    private val json by lazy { JSONObject(raw) }

    /** The mark that makes the row stand out: a colour, an emoji or both. */
    val markColor get() = json.optJSONObject("mark")?.str("color")
    val markEmoji get() = json.optJSONObject("mark")?.str("emoji")
    /** Finished with: it stays in the tree, faded, with everything under it. */
    val done get() = json.optJSONObject("mark")?.optBoolean("done") == true
    /** Set on the computer; a new mark has to carry it on. */
    val snoozed get() = json.optJSONObject("mark")?.optJSONObject("snoozed")
    val createdAt get() = json.optLong("created_at")
    /** On the dashboard. */
    val pinned get() = json.optBoolean("pinned")
    /** Itself; what is under it goes with it. */
    val archived get() = json.optBoolean("archived")

    /** What a working agent is doing now. */
    val step get() = kind.str("step")
    val history get() = kind.optJSONArray("history").objects().map {
        Stint(it.getLong("from"), Phase.valueOf(it.getString("phase").replaceFirstChar(Char::uppercase)))
    }
    /** When an agent at rest last did something. */
    val restedAt get() = history.lastOrNull()?.from ?: createdAt

    /** Where an agent works, and what runs it. */
    val cwd get() = kind.optString("cwd")
    val harness get() = kind.optJSONObject("harness")?.optString("id").orEmpty()

    val status get() = kind.optJSONObject("status")?.optString("state")
    /** Why an agent failed. */
    val error get() = kind.optJSONObject("status")?.str("error")

    val model get() = kind.str("model")
    val models get() = choices(kind.optJSONObject("capabilities")?.optJSONArray("models"))

    val mode get() = kind.str("mode")
    val modes get() = choices(kind.optJSONObject("capabilities")?.optJSONArray("modes"))
    val effort get() = kind.str("effort")
    val efforts get() = choices(kind.optJSONObject("capabilities")?.optJSONArray("efforts"))
    val harnessLabel get() = kind.optJSONObject("harness")?.optString("label").orEmpty()

    /** How much of its context is used, in percent; null when the harness does not say. */
    val contextUsed: Long?
        get() {
            val usage = kind.optJSONObject("usage") ?: return null
            val used = usage.str("context_used")?.toLongOrNull() ?: return null
            val window = usage.str("context_window")?.toLongOrNull()?.takeIf { it > 0 } ?: return null
            return used * 100 / window
        }
    val cost get() = kind.optJSONObject("usage")?.str("cost_usd")?.toDoubleOrNull()

    val turnsEnded get() = kind.optLong("turns_ended")
    /** A turn has ended that was seen on no device. Without a count, all were. */
    val unread get() = type == "agent" && !kind.isNull("seen_turns") && turnsEnded > kind.optLong("seen_turns")

    // JSONObject has no equality, so compare what it was read from.
    override fun equals(other: Any?) = other is Node && other.raw == raw
    override fun hashCode() = raw.hashCode()
}

/** [tint] is the colour of the project it is in: a mark colour, or slate. */
data class Row(val depth: Int, val node: Node, val tint: String = "slate")

fun node(o: JSONObject): Node {
    val kind = o.getJSONObject("kind")
    return Node(o.getString("id"), o.str("parent"), o.getString("title"), kind.getString("type"), kind, o.toString())
}

fun rows(json: String): List<Row> =
    JSONArray(json).objects().map {
        Row(it.getInt("depth"), node(it.getJSONObject("node")), it.str("tint") ?: "slate")
    }

/** The rows to show: everything under a collapsed node is left out. */
fun visible(rows: List<Row>, collapsed: Set<String>): List<Row> {
    var hidden = Int.MAX_VALUE
    return rows.filter {
        if (it.depth > hidden) return@filter false
        hidden = if (it.node.id in collapsed) it.depth else Int.MAX_VALUE
        true
    }
}

/** The agents that are done and unread, those in [later] last, in that order. */
fun finished(rows: List<Row>, needed: Set<String>, later: List<String>): List<Node> = rows.map { it.node }
    .filter { it.unread && it.id !in needed && it.status !in setOf("running", "starting", "waiting") }
    .sortedBy { later.indexOf(it.id) }

/** The agents at work; a terminal that runs something is not one. */
fun working(rows: List<Row>) = rows.count { it.node.type == "agent" && it.node.status == "running" }

/** What came of an agent's last turn. */
data class Outcome(val asked: String?, val said: String?, val about: String)

fun outcome(detail: JSONObject, items: List<JSONObject>): Outcome {
    val turn = detail.optJSONArray("turns").objects().lastOrNull { !it.isNull("ended_at") }
    fun last(role: String) = items.lastOrNull {
        val body = it.optJSONObject("body")
        body?.optString("type") == "message" && body.optString("role") == role && it.isNull("job") &&
            body.optString("text").isNotBlank() && (turn == null || it.str("turn") == turn.optString("id"))
    }?.getJSONObject("body")?.optString("text")
    val asked = (turn?.str("prompt") ?: last("user"))?.let {
        // What a schedule tells its agent before the user's own words.
        if ("`finish_run`" in it) it.substringAfter("\n\n---\n\n") else it
    }
    val files = turn?.optJSONArray("files")?.length() ?: 0
    val changed = when (files) {
        0 -> "no files changed"
        1 -> "1 file changed"
        else -> "$files files changed"
    }
    val about = if (turn == null) "Did not start" else lasted(turn.optLong("ended_at") - turn.optLong("started_at")) + " · " + changed
    return Outcome(asked?.takeIf { it.isNotBlank() }, last("agent"), about)
}

fun lasted(ms: Long): String {
    val seconds = ms / 1000
    return when {
        seconds < 60 -> "$seconds s"
        seconds < 3600 -> "${seconds / 60} min"
        else -> "${seconds / 3600} h ${seconds / 60 % 60} min"
    }
}

/** What a turn changed and how long it took. */
data class TurnFoot(val files: Int, val added: Int, val removed: Int, val took: Long)

/**
 * The footers of a transcript, by the item each goes under: the last one of its
 * turn. Only turns that have ended and changed something have one.
 */
fun turnFoots(turns: List<JSONObject>, items: List<JSONObject>): Map<String, TurnFoot> {
    val last = mutableMapOf<String, String>()
    for (item in items) item.str("turn")?.let { last[it] = item.getString("id") }
    return turns.mapNotNull { turn ->
        val under = last[turn.getString("id")] ?: return@mapNotNull null
        val files = turn.optJSONArray("files").objects()
        if (turn.isNull("ended_at") || files.isEmpty()) return@mapNotNull null
        val lines = files.flatMap { it.optJSONArray("hunks").objects() }.flatMap { it.optJSONArray("lines").objects() }
        fun count(kind: String) = lines.count { it.getString("kind") == kind }
        under to TurnFoot(files.size, count("add"), count("remove"), turn.getLong("ended_at") - turn.getLong("started_at"))
    }.toMap()
}

/** As the desktop writes how long a turn took. */
fun took(ms: Long): String {
    val s = ms.coerceAtLeast(0) / 1000
    return when {
        s < 60 -> "${s}s"
        s < 3600 && s % 60 == 0L -> "${s / 60}m"
        s < 3600 -> "${s / 60}m ${s % 60}s"
        else -> "${s / 3600}h ${s / 60 % 60}m"
    }
}

/** Whether an agent in this state is at something that can be stopped. */
fun canStop(status: String?) = status == "starting" || status == "running" || status == "waiting"

fun canResume(status: String?) = status == "failed" || status == "interrupted"

data class Option(val id: String, val label: String, val kind: String = "")

/** What a choice is called, or its id when it is not one of them. */
fun labelOf(choices: List<Option>, id: String) = choices.firstOrNull { it.id == id }?.label ?: id

fun dollars(cost: Double) = "$" + "%.2f".format(java.util.Locale.US, cost)

data class Ask(
    val id: String,
    val agent: String,
    /** permission or question. */
    val type: String,
    val title: String,
    val detail: String?,
    val options: List<Option>,
    val freeText: Boolean,
    val at: Long = 0,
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
        at = o.optLong("at"),
    )
}

data class Harness(
    val id: String,
    val label: String,
    /** Why it cannot be started. */
    val unavailable: String?,
    val models: List<Option>,
    val modes: List<Option>,
    /** The mode last chosen for one of its agents. */
    val lastMode: String? = null,
    val efforts: List<Option> = emptyList(),
)

/** What one harness's new agents get; null is unset. */
data class AgentDefaults(val model: String? = null, val mode: String? = null, val effort: String? = null)

/** What new agents get when whoever starts one does not say. */
data class Defaults(
    val harness: String? = null,
    val cwd: String? = null,
    /** The computer asks for every setting when starting one. */
    val askAll: Boolean = false,
    val agents: Map<String, AgentDefaults> = emptyMap(),
    val spawnedUseDefaults: Boolean = false,
    val reviewHarness: String? = null,
    val reviewModel: String? = null,
) {
    fun of(harness: String) = agents[harness] ?: AgentDefaults()
    fun with(harness: String, own: AgentDefaults) = copy(agents = agents + (harness to own))

    fun json(): JSONObject = JSONObject()
        .put("harness", harness ?: JSONObject.NULL).put("cwd", cwd ?: JSONObject.NULL)
        .put("ask_all", askAll)
        .put("agents", JSONObject().also { all ->
            for ((id, own) in agents) all.put(
                id,
                JSONObject().put("model", own.model ?: JSONObject.NULL)
                    .put("mode", own.mode ?: JSONObject.NULL).put("effort", own.effort ?: JSONObject.NULL),
            )
        })
        .put("spawned_use_defaults", spawnedUseDefaults)
        .put("review_harness", reviewHarness ?: JSONObject.NULL)
        .put("review_model", reviewModel ?: JSONObject.NULL)
}

data class StartOptions(
    /** The server's default first. */
    val harnesses: List<Harness> = emptyList(),
    val defaultCwd: String? = null,
    /** Configured ones, then recent ones. */
    val directories: List<String> = emptyList(),
    val defaults: Defaults = Defaults(),
)

private fun defaults(o: JSONObject?): Defaults {
    if (o == null) return Defaults()
    val agents = o.optJSONObject("agents")
    return Defaults(
        o.str("harness"), o.str("cwd"), o.optBoolean("ask_all"),
        agents?.keys()?.asSequence()?.associateWith {
            val own = agents.getJSONObject(it)
            AgentDefaults(own.str("model"), own.str("mode"), own.str("effort"))
        }.orEmpty(),
        o.optBoolean("spawned_use_defaults"), o.str("review_harness"), o.str("review_model"),
    )
}

private fun choices(a: JSONArray?) = a.objects().map { Option(it.getString("id"), it.getString("label")) }

fun startOptions(json: String): StartOptions {
    val o = JSONObject(json)
    return StartOptions(
        o.optJSONArray("harnesses").objects().map {
            Harness(
                it.getString("id"), it.getString("label"), it.str("unavailable"),
                choices(it.optJSONArray("models")), choices(it.optJSONArray("modes")),
                it.str("last_mode"), choices(it.optJSONArray("efforts")),
            )
        },
        o.str("default_cwd"),
        (o.optJSONArray("directories").strings() + o.optJSONArray("recent").strings()).distinct(),
        defaults(o.optJSONObject("defaults")),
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
    fun starts(first: CodeLine) =
        // Comments from before there were sides match either number.
        if (side == null) first.new == line || first.old == line
        else (if (side == "old") first.old else first.new) == line
    // A range is usually the lines as they stand, both sides of them.
    for (i in 0..lines.size - quote.size) {
        if (starts(lines[i]) && quote.indices.all { lines[i + it].text == quote[it] }) return i + quote.size - 1
    }
    for (i in lines.indices) {
        if (!starts(lines[i])) continue
        // A range from one side skips the other side's lines.
        val rest = (i until lines.size).filter { side == null || lines[it].kind == "context" || lines[it].side == side || it == i }
        if (rest.size >= quote.size && quote.indices.all { lines[rest[it]].text == quote[it] }) return rest[quote.size - 1]
    }
    return null
}

/** Line comments the agent has not been given. */
fun unsent(comments: List<JSONObject>): List<String> = comments
    .filter {
        it.getJSONObject("anchor").getString("type") == "line" && !it.optBoolean("sent") && !it.optBoolean("resolved") &&
            // An agent's own are not sent back to it.
            it.optJSONObject("author")?.optString("type") != "agent"
    }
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
    /** Uploads an image, which a later message links to by [name]. [data] is base64. */
    fun attach(name: String, data: String) = command("attach", "name" to name, "data" to data)
    fun interrupt(node: String) = command("interrupt", "node" to node)
    fun resume(node: String) = command("resume", "node" to node)
    fun stopJob(node: String, job: String) = command("stop_job", "node" to node, "job" to job)
    fun choose(ask: String, option: String) =
        command("answer", "ask" to ask, "answer" to JSONObject().put("type", "option").put("id", option))
    fun reply(ask: String, text: String) =
        command("answer", "ask" to ask, "answer" to JSONObject().put("type", "text").put("text", text))
    fun setArchived(node: String, archived: Boolean) = command("set_archived", "node" to node, "archived" to archived)
    fun rename(node: String, title: String) = command("rename_node", "node" to node, "title" to title)
    fun setModel(node: String, model: String) = command("set_model", "node" to node, "model" to model)
    fun setMode(node: String, mode: String) = command("set_mode", "node" to node, "mode" to mode)
    fun markSeen(node: String, turns: Long) = command("mark_seen", "node" to node, "turns" to turns)
    fun move(node: String, parent: String?, index: Int?) =
        command("move_node", "node" to node, "parent" to parent, "index" to index)
    fun remove(node: String) = command("remove_node", "node" to node)
    fun setPinned(node: String, pinned: Boolean) = command("set_pinned", "node" to node, "pinned" to pinned)
    /** A mark with nothing in it takes it off. */
    fun setMark(node: Node, color: String?, emoji: String?, done: Boolean) = command(
        "set_mark", "node" to node.id,
        "mark" to JSONObject().put("color", color ?: JSONObject.NULL).put("emoji", emoji ?: JSONObject.NULL)
            .put("done", done).putOpt("snoozed", node.snoozed),
    )
    fun newNote(parent: String?, title: String) = command(
        "add_node", "parent" to parent, "index" to null, "title" to title,
        "node" to JSONObject().put("type", "note").put("markdown", ""),
    )
    fun saveSchedule(schedule: JSONObject) = command("save_schedule", "schedule" to schedule)
    fun removeSchedule(schedule: String) = command("remove_schedule", "schedule" to schedule)
    fun runSchedule(schedule: String) = command("run_schedule", "schedule" to schedule)
    fun quickNote(text: String) = command("quick_note", "text" to text)
    fun openReview(node: String) = command("open_review", "node" to node)
    /** [end] is the snapshot the reader saw; [comments] the unsent ones to send. */
    fun decide(node: String, accept: Boolean, note: String?, end: String? = null, comments: List<String>? = null) = command(
        "decide_review", "node" to node,
        "verdict" to if (accept) "accepted" else "sent_back", "note" to note,
        "end" to end, "comments" to comments?.let { JSONArray(it) },
    )
    fun setViewed(node: String, path: String, hash: String?) =
        command("set_viewed", "node" to node, "path" to path, "hash" to hash)
    /** A comment on lines of the changes; [ask] sends it to the agent at once. */
    fun lineComment(node: String, path: String, lines: List<CodeLine>, text: String, ask: Boolean): String {
        val first = lines.first()
        val anchor = JSONObject().put("type", "line").put("path", path).put("line", first.number)
            .put("side", first.side).put("quote", lines.joinToString("\n") { it.text })
        if (lines.size > 1) anchor.put("end", lines.last().number)
        return command("add_comment", "node" to node, "anchor" to anchor, "text" to text, "to" to if (ask) node else null)
    }
    fun restartTerminal(node: String) = command("restart_terminal", "node" to node)

    fun comment(node: String, revision: Long, block: NoteUnit, text: String, to: String?) = command(
        "add_comment", "node" to node,
        "anchor" to JSONObject().put("type", "text").put("revision", revision)
            .put("start", block.start.toLong()).put("end", block.end.toLong()).put("quote", block.source),
        "text" to text, "to" to to,
    )
    /** Merged with what changed since [revision]. */
    fun editNote(node: String, revision: Long, markdown: String) =
        command("edit_note", "node" to node, "base_revision" to revision, "markdown" to markdown)
    fun replyComment(node: String, comment: String, text: String) =
        command("reply_comment", "node" to node, "comment" to comment, "text" to text)
    fun resolveComment(node: String, comment: String) =
        command("resolve_comment", "node" to node, "comment" to comment)

    /** The server titles it, and picks the directory. A null [run] is a shell. */
    fun newTerminal(parent: String?, run: String?) = command(
        "add_node", "parent" to parent, "index" to null, "title" to "",
        "node" to JSONObject().put("type", "terminal").put("cwd", "").put("command", run ?: JSONObject.NULL),
    )

    fun setDefaults(defaults: Defaults) = command("set_defaults", "defaults" to defaults.json())

    /**
     * An empty [harness] or [cwd] means the server's default. A null [model],
     * [mode] or [effort] does too; an empty one asks for the agent's own.
     */
    fun startAgent(
        parent: String?, title: String, harness: String, cwd: String, prompt: String?,
        model: String? = null, mode: String? = null, effort: String? = null,
    ) = command(
        "add_node", "parent" to parent, "index" to null, "title" to title,
        "node" to JSONObject().put("type", "agent").put("harness", harness).put("cwd", cwd)
            .put("prompt", prompt ?: JSONObject.NULL)
            .put("model", model ?: JSONObject.NULL).put("mode", mode ?: JSONObject.NULL)
            .put("effort", effort ?: JSONObject.NULL),
    )
}
