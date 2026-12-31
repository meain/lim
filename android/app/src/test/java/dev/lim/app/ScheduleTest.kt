package dev.lim.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class ScheduleTest {
    @Test
    fun commonTimesArePutInWords() {
        for ((cron, words) in listOf(
            "30 8 * * 1-5" to "Weekdays at 08:30",
            "0 9 * * *" to "Every day at 09:00",
            "0 9 * * 1" to "Mondays at 09:00",
            "0 * * * *" to "Every hour",
            "15 * * * *" to "Every hour at :15",
            "*/5 * * * *" to "*/5 * * * *",
            "0 9 1 * *" to "0 9 1 * *",
            "0 9 * * 1,3" to "0 9 * * 1,3",
            "0 */2 * * *" to "0 */2 * * *",
            "99 9 * * *" to "99 9 * * *",
            "0 24 * * *" to "0 24 * * *",
        )) assertEquals(words, whenWords(cron))
        assertEquals(true, isCron(" 0 9 * * * "))
        assertEquals(false, isCron("0 9 * *"))
    }

    @Test
    fun aScheduleIsReadAndSentBackWithoutItsRuns() {
        val s = schedules(
            """[{"id":"s","parent":null,"title":"Triage","cron":"0 9 * * *","enabled":true,"last_run":5,
                "next_run":9,"agent":{"harness":"claude","cwd":"/w","prompt":"look","model":null,"mode":"m","effort":null},
                "runs":[{"agent":"a","at":1,"outcome":"failed","ended_at":2},
                        {"agent":null,"at":3,"outcome":"skipped","ended_at":3},
                        {"agent":"b","at":5,"by_hand":true}]}]""",
        ).single()
        assertEquals(true, s.catchUp)
        assertEquals(true, s.going)
        assertEquals(true, s.lastFailed)
        assertEquals(listOf("failed", "skipped", "running"), s.runs.map(::outcomeWord))
        assertNull(s.agent.model)
        val sent = s.copy(enabled = false).json()
        assertEquals(false, sent.getBoolean("enabled"))
        assertEquals("m", sent.getJSONObject("agent").getString("mode"))
        assertEquals(true, sent.isNull("next_run"))
        assertEquals(false, sent.has("runs"))
    }
}
