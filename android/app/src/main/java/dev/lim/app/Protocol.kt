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
    /** note, task, agent, file, artifact or widget. */
    val type: String,
    val kind: JSONObject,
    val raw: String,
) {
    val done get() = kind.optBoolean("done")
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
    fun choose(ask: String, option: String) =
        command("answer", "ask" to ask, "answer" to JSONObject().put("type", "option").put("id", option))
    fun reply(ask: String, text: String) =
        command("answer", "ask" to ask, "answer" to JSONObject().put("type", "text").put("text", text))
    fun openReview(node: String) = command("open_review", "node" to node)
    fun decide(node: String, accept: Boolean, note: String?) = command(
        "decide_review", "node" to node,
        "verdict" to if (accept) "accepted" else "sent_back", "note" to note,
    )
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
