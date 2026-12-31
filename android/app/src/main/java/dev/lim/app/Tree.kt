package dev.lim.app

// What a row of the tree says of its node. No Android here.

/** What a row has to say for itself, the least urgent first. */
enum class State { Unread, Working, Failed, NeedsYou }

/** Null for what is at rest. A terminal that runs something is at rest. */
fun stateOf(node: Node, needed: Boolean, unread: Boolean): State? {
    val status = if (node.type == "agent") node.status else null
    return when {
        needed || status == "waiting" -> State.NeedsYou
        status == "failed" || status == "interrupted" -> State.Failed
        status == "starting" || status == "running" -> State.Working
        unread -> State.Unread
        else -> null
    }
}

private fun urgent(a: State?, b: State?) = listOfNotNull(a, b).maxOrNull()

/** How many rows folding [id] puts out of sight, and the most urgent state among them. */
fun folded(rows: List<Row>, id: String, state: (Node) -> State?): Pair<Int, State?> {
    val at = rows.indexOfFirst { it.node.id == id }
    if (at < 0) return 0 to null
    var count = 0
    var most: State? = null
    for (row in rows.drop(at + 1)) {
        if (row.depth <= rows[at].depth) break
        count++
        most = urgent(most, state(row.node))
    }
    return count to most
}

/** The rows marked [on], and everything under them. */
private fun under(rows: List<Row>, on: (Node) -> Boolean): Set<String> {
    val out = mutableSetOf<String>()
    var from = Int.MAX_VALUE
    for (row in rows) {
        if (row.depth <= from) from = if (on(row.node)) row.depth else Int.MAX_VALUE
        if (row.depth >= from) out.add(row.node.id)
    }
    return out
}

/** The rows marked done, and everything under them. */
fun done(rows: List<Row>): Set<String> = under(rows) { it.done }

/** What is archived, itself or through something above. */
fun archivedIds(rows: List<Row>): Set<String> = under(rows) { it.archived }

/** The rows without what is archived. */
fun live(rows: List<Row>): List<Row> = archivedIds(rows).let { gone -> rows.filter { it.node.id !in gone } }

/** [id] and all under it. */
fun subtree(rows: List<Row>, id: String): Set<String> = under(rows) { it.id == id }

/** Agents and notes have things inside; the rest are leaves. */
fun holdsNodes(node: Node) = node.type == "note" || node.type == "agent"

/** Whether archiving or deleting [id] would stop something. */
fun runsSomething(rows: List<Row>, id: String): Boolean {
    val inside = subtree(rows, id)
    return rows.any { (_, node) ->
        node.id in inside && node.type == "agent" &&
            (node.status in setOf("starting", "running", "waiting") || jobs(node.kind).any { it.running })
    }
}

/**
 * The place among all its siblings to move [id] to, so that it passes the
 * nearest one that shows; null when there is none that way. Siblings are in the
 * order of [rows].
 */
fun moveIndex(rows: List<Row>, id: String, up: Boolean, showArchived: Boolean): Int? {
    val node = rows.firstOrNull { it.node.id == id }?.node ?: return null
    val siblings = rows.map { it.node }.filter { it.parent == node.parent }
    val at = siblings.indexOfFirst { it.id == id }
    val others = if (up) (at - 1 downTo 0) else (at + 1 until siblings.size)
    return others.firstOrNull { showArchived || !siblings[it].archived }
}

/** Where [id] can be moved: not into itself, and only into what holds nodes. */
fun moveTargets(rows: List<Row>, id: String): List<Row> {
    val inside = subtree(rows, id)
    return live(rows).filter { it.node.id !in inside && holdsNodes(it.node) }
}

/** Whether every word of [query] is in [title], whatever the case. */
fun matches(title: String, query: String): Boolean {
    val words = query.lowercase().split(' ').filter { it.isNotEmpty() }
    return words.isNotEmpty() && words.all { it in title.lowercase() }
}

/** The rows whose title matches, with those above them to say where they are. */
fun search(rows: List<Row>, query: String): List<Row> {
    val keep = BooleanArray(rows.size)
    // The depth of the nearest row still wanted as a parent.
    var wanted = 0
    for (i in rows.indices.reversed()) {
        val hit = matches(rows[i].node.title, query)
        keep[i] = hit || rows[i].depth < wanted
        if (keep[i]) wanted = rows[i].depth
    }
    return rows.filterIndexed { i, _ -> keep[i] }
}

/** The nodes this device has [known] of, and those new to it and not yet opened. */
data class Seen(val known: Set<String>, val fresh: Set<String>)

/**
 * Takes in the tree as it is now. What is not an agent is new when it was not
 * there the last time; an agent tells by its turns. On the first look nothing is.
 */
fun notice(before: Seen?, rows: List<Row>, open: String?): Seen {
    val known = rows.mapTo(HashSet()) { it.node.id }
    if (before == null) return Seen(known, emptySet())
    val new = rows.map { it.node }.filter { it.type != "agent" && it.id !in before.known }.map { it.id }
    return Seen(known, (before.fresh + new).filterTo(HashSet()) { it in known && it != open })
}

/**
 * Who a widget's buttons speak to: the nearest agent above it, else the first
 * agent beside it under its note.
 */
fun widgetOwner(rows: List<Row>, id: String): Node? {
    val byId = rows.associate { it.node.id to it.node }
    val widget = byId[id] ?: return null
    generateSequence(widget) { it.parent?.let(byId::get) }.firstOrNull { it.type == "agent" }?.let { return it }
    return rows.map { it.node }.firstOrNull { it.parent == widget.parent && it.type == "agent" }
}

/** What an agent was doing, in the order in which one hides another. */
enum class Phase { Idle, Working, Failed, Waiting }

data class Stint(val from: Long, val phase: Phase)

private const val HISTORY = 60 * 60 * 1000L
/** Each is five minutes. */
private const val SLOTS = 12

/** The last hour in slots, oldest first; null if nothing happened in it. */
fun lastHour(history: List<Stint>, now: Long): List<Phase>? {
    val slot = HISTORY / SLOTS
    val start = now - HISTORY
    val slots = MutableList(SLOTS) { Phase.Idle }
    history.forEachIndexed { i, stint ->
        // It failed once, not for as long as nobody looks.
        val to = if (stint.phase == Phase.Failed) stint.from else history.getOrNull(i + 1)?.from ?: now
        if (to >= start) {
            fun at(t: Long) = ((t - start) / slot).toInt().coerceIn(0, SLOTS - 1)
            for (s in at(maxOf(stint.from, start))..at(to)) slots[s] = maxOf(slots[s], stint.phase)
        }
    }
    return slots.takeIf { it.any { phase -> phase != Phase.Idle } }
}

/** How long ago, as the tree and what needs you show it. */
fun age(since: Long, now: Long): String {
    val minutes = (now - since).coerceAtLeast(0) / 60_000
    return when {
        minutes < 60 -> "${minutes}m"
        minutes < 1440 -> "${minutes / 60}h"
        else -> "${minutes / 1440}d"
    }
}

/** The agent to go to next: the one after [current] among those that ask. */
fun nextNeeding(asks: List<Ask>, current: String?): String? {
    val agents = asks.map { it.agent }.distinct()
    return agents.getOrNull((agents.indexOf(current) + 1) % maxOf(agents.size, 1))
}
