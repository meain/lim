package dev.lim.app

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class TreeTest {
    private fun row(id: String, depth: Int, kind: String = """{"type":"note"}""", mark: String = "") = Row(
        depth,
        node(JSONObject("""{"id":"$id","parent":null,"title":"$id","created_at":5,"kind":$kind$mark}""")),
    )

    private fun agent(state: String) = """{"type":"agent","status":{"state":"$state"}}"""

    @Test
    fun aRunningTerminalIsNotAnAgentAtWork() {
        val terminal = """{"type":"terminal","status":{"state":"running"}}"""
        assertEquals(0, working(listOf(row("t", 0, terminal), row("a", 0, agent("idle")))))
        assertEquals(1, working(listOf(row("t", 0, terminal), row("a", 0, agent("running")))))
        assertNull(stateOf(row("t", 0, terminal).node, needed = false, unread = false))
    }

    @Test
    fun aFoldedRowTellsTheMostUrgentOfWhatIsInIt() {
        val rows = listOf(
            row("a", 0), row("b", 1, agent("running")), row("c", 2, agent("failed")), row("d", 1),
            row("e", 0, agent("waiting")),
        )
        fun state(node: Node) = stateOf(node, needed = false, unread = node.id == "d")
        assertEquals(3 to State.Failed, folded(rows, "a", ::state))
        assertEquals(0 to null, folded(rows, "d", ::state))
        assertEquals(State.NeedsYou, state(rows[4].node))
        assertEquals(State.NeedsYou, stateOf(rows[1].node, needed = true, unread = false))
        assertEquals(State.Unread, state(rows[3].node))
        assertNull(stateOf(rows[0].node, needed = false, unread = false))
    }

    @Test
    fun doneCoversWhatIsUnder() {
        val mark = ""","mark":{"done":true}"""
        val rows = listOf(row("a", 0), row("b", 1, mark = mark), row("c", 2), row("d", 1), row("e", 0, mark = mark), row("f", 1))
        assertEquals(setOf("b", "c", "e", "f"), done(rows))
    }

    @Test
    fun theLastHourShowsWhatMatteredInEachSlot() {
        fun at(minute: Long, phase: Phase) = Stint(minute * 60_000, phase)
        val now = 100 * 60_000L
        val history = listOf(
            at(0, Phase.Working), at(42, Phase.Idle), at(61, Phase.Failed), at(81, Phase.Working),
            at(88, Phase.Waiting), at(89, Phase.Working),
        )
        val w = Phase.Working
        val i = Phase.Idle
        assertEquals(listOf(w, i, i, i, Phase.Failed, i, i, i, w, Phase.Waiting, w, w), lastHour(history, now))
        assertNull(lastHour(listOf(at(0, w), at(10, i)), now))
        assertNull(lastHour(emptyList(), now))
    }

    @Test
    fun whatARowNeedsIsReadFromItsNode() {
        val node = row(
            "a", 0,
            """{"type":"agent","status":{"state":"running"},"step":"Reading",
               "history":[{"from":7,"phase":"working"},{"from":9,"phase":"waiting"}]}""",
        ).node
        assertEquals("Reading", node.step)
        assertEquals(listOf(Stint(7, Phase.Working), Stint(9, Phase.Waiting)), node.history)
        assertEquals(9, node.restedAt)
        assertEquals(5, row("b", 0).node.restedAt)
        assertEquals("teal", rows("""[{"depth":0,"tint":"teal","node":{"id":"a","parent":null,"title":"a","kind":{"type":"note"}}}]""")[0].tint)
    }

    @Test
    fun agesAreShort() {
        assertEquals(listOf("0m", "59m", "1h", "2d"), listOf(0L, 59, 60, 2880).map { age(0, it * 60_000) })
    }

    @Test
    fun theNextThatNeedsYou() {
        fun ask(agent: String) = Ask("q$agent", agent, "question", "?", null, emptyList(), true)
        val asks = listOf(ask("a"), ask("a"), ask("b"))
        assertEquals("a", nextNeeding(asks, null))
        assertEquals("b", nextNeeding(asks, "a"))
        assertEquals("a", nextNeeding(asks, "b"))
        assertNull(nextNeeding(emptyList(), "a"))
    }

    private fun named(id: String, depth: Int, parent: String?, kind: String = """{"type":"note"}""", more: String = "") =
        Row(depth, node(JSONObject("""{"id":"$id","parent":${parent?.let { "\"$it\"" }},"title":"$id","kind":$kind$more}""")))

    private val tree = listOf(
        named("Alpha", 0, null),
        named("old", 1, "Alpha", more = ""","archived":true"""),
        named("inside old", 2, "old", agent("running")),
        named("page", 1, "Alpha", """{"type":"file","path":"a.html"}"""),
        named("build agent", 1, "Alpha", agent("idle")),
        named("Beta", 0, null),
    )

    private fun ids(rows: List<Row>) = rows.map { it.node.id }

    @Test
    fun archivedTakesWhatIsUnderIt() {
        assertEquals(setOf("old", "inside old"), archivedIds(tree))
        assertEquals(listOf("Alpha", "page", "build agent", "Beta"), ids(live(tree)))
        assertEquals(true, runsSomething(tree, "Alpha"))
        assertEquals(false, runsSomething(tree, "Beta"))
    }

    @Test
    fun movingPassesTheSiblingThatShows() {
        // "old" is in the way but out of sight.
        assertNull(moveIndex(tree, "page", up = true, showArchived = false))
        assertEquals(0, moveIndex(tree, "page", up = true, showArchived = true))
        assertEquals(1, moveIndex(tree, "build agent", up = true, showArchived = false))
        assertEquals(1, moveIndex(tree, "Alpha", up = false, showArchived = false))
        assertNull(moveIndex(tree, "Beta", up = false, showArchived = false))
        assertEquals(listOf("build agent", "Beta"), ids(moveTargets(tree, "page").drop(1)))
        assertEquals(listOf("Beta"), ids(moveTargets(tree, "Alpha")))
    }

    @Test
    fun aSearchKeepsWhatIsAboveAMatch() {
        assertEquals(listOf("Alpha", "build agent"), ids(search(tree, "AGENT bui")))
        assertEquals(listOf("Alpha", "old", "inside old"), ids(search(tree, "inside")))
        assertEquals(emptyList<String>(), ids(search(tree, "nothing")))
    }

    @Test
    fun whatIsNewHereIsMarkedUntilOpened() {
        val first = notice(null, tree, null)
        assertEquals(emptySet<String>(), first.fresh)
        val more = tree + named("note", 1, "Beta") + named("another", 1, "Beta", agent("idle"))
        val next = notice(first, more, null)
        assertEquals(setOf("note"), next.fresh)
        assertEquals(setOf("note"), notice(next, more, null).fresh)
        assertEquals(emptySet<String>(), notice(next, more, "note").fresh)
        assertEquals(emptySet<String>(), notice(next, tree, null).fresh)
    }

    @Test
    fun aWidgetSpeaksToTheAgentAboveOrBeside() {
        val widget = """{"type":"widget","blocks":[]}"""
        val rows = listOf(
            named("n", 0, null), named("w", 1, "n", widget), named("a", 1, "n", agent("idle")),
            named("own", 2, "a", widget),
        )
        assertEquals("a", widgetOwner(rows, "w")?.id)
        assertEquals("a", widgetOwner(rows, "own")?.id)
    }
}
