package dev.lim.app

import org.json.JSONObject

/** One row of a transcript: an item, or calls and thoughts folded into one line. */
data class Entry(val key: String, val items: List<JSONObject>)

private fun JSONObject.body() = getJSONObject("body")

/**
 * A run of two or more calls and thoughts folds once a message follows it. A call
 * still running stays out, as does a turn's last run until something is said.
 */
fun entries(items: List<JSONObject>, jobs: List<Job>): List<Entry> {
    fun one(item: JSONObject) = Entry(item.getString("id"), listOf(item))
    fun live(item: JSONObject) = item.body().optString("status").let { it == "pending" || it == "running" } ||
        jobs.any { it.running && it.item == item.getString("id") }
    val out = mutableListOf<Entry>()
    val run = mutableListOf<JSONObject>()
    for (item in items) {
        if (item.body().getString("type") != "message") {
            run.add(item)
            continue
        }
        val (still, over) = run.partition(::live)
        out.addAll(still.map(::one))
        if (over.size > 1) out.add(Entry("fold:" + item.getString("id"), over)) else out.addAll(over.map(::one))
        out.add(one(item))
        run.clear()
    }
    out.addAll(run.map(::one))
    return out
}

/** What a run did, as "Thought, read 2 files, ran 1 command". */
fun summary(run: List<JSONObject>): String {
    val calls = run.map { it.body() }.filter { it.getString("type") == "tool" }.groupBy { it.optString("kind") }
    fun count(kind: String) = calls[kind].orEmpty().size
    // Reading one file twice is still one file.
    fun distinct(kind: String) = calls[kind].orEmpty().map { it.getString("title") }.distinct().size
    val known = listOf("search", "read", "edit", "execute", "fetch")
    val parts = mutableListOf<String>()
    if (run.any { it.body().getString("type") == "thought" }) parts.add("thought")
    fun add(n: Int, verb: String, noun: String, many: String = noun + "s") {
        if (n > 0) parts.add("$verb $n ${if (n == 1) noun else many}")
    }
    add(count("search"), "searched", "time")
    add(distinct("read"), "read", "file")
    add(distinct("edit"), "edited", "file")
    add(count("execute"), "ran", "command")
    add(count("fetch"), "fetched", "page")
    add(calls.filterKeys { it !in known }.values.sumOf { it.size }, "used", "tool")
    return parts.joinToString(", ").replaceFirstChar { it.uppercase() }
}

fun failures(run: List<JSONObject>, jobs: List<Job>) = run.count { item ->
    item.body().optString("status") == "failed" || jobs.any { it.state == "failed" && it.item == item.getString("id") }
}
