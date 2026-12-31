package dev.lim.app

// What a row of the tree says of its node. No Android here.

/** What a row has to say for itself, the least urgent first. */
enum class State { Unread, Working, Failed, NeedsYou }

/** Null for what is at rest. */
fun stateOf(node: Node, needed: Boolean, unread: Boolean): State? = when {
    needed || node.status == "waiting" -> State.NeedsYou
    node.status == "failed" || node.status == "interrupted" -> State.Failed
    node.status == "starting" || node.status == "running" -> State.Working
    unread -> State.Unread
    else -> null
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

/** The rows marked done, and everything under them. */
fun done(rows: List<Row>): Set<String> {
    val out = mutableSetOf<String>()
    var under = Int.MAX_VALUE
    for (row in rows) {
        if (row.depth <= under) under = if (row.node.done) row.depth else Int.MAX_VALUE
        if (row.depth >= under) out.add(row.node.id)
    }
    return out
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
