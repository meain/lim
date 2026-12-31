package dev.lim.app

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Test

class ChatTest {
    private fun item(id: String, turn: String) = JSONObject("""{"id":"$id","turn":"$turn"}""")

    private fun turn(id: String, ended: Long?, vararg kinds: String) = JSONObject(
        """{"id":"$id","started_at":1000,"ended_at":$ended,"files":[""" +
            (if (kinds.isEmpty()) "" else """{"path":"a","hunks":[{"lines":[""" +
                kinds.joinToString(",") { """{"kind":"$it","text":""}""" } + "]}]}") + "]}",
    )

    @Test
    fun aTurnThatChangedSomethingHasAFooterUnderItsLastItem() {
        val items = listOf(item("1", "a"), item("2", "a"), item("3", "b"), item("4", "c"))
        val turns = listOf(
            turn("a", 246_000, "add", "add", "remove", "context"),
            // Changed nothing, and still running.
            turn("b", 2000),
            turn("c", null, "add"),
        )
        assertEquals(mapOf("2" to TurnFoot(1, 2, 1, 245_000)), turnFoots(turns, items))
    }

    @Test
    fun timeIsWrittenAsTheDesktopDoes() {
        assertEquals("5s", took(5_400))
        assertEquals("4m", took(240_000))
        assertEquals("4m 5s", took(245_000))
        assertEquals("1h 1m", took(3_660_000))
    }

    @Test
    fun whatCanBeStoppedAndResumed() {
        assertEquals(listOf("starting", "running", "waiting"), States.filter(::canStop))
        assertEquals(listOf("failed", "interrupted"), States.filter(::canResume))
    }

    private val States = listOf("starting", "idle", "running", "waiting", "failed", "interrupted")
}
