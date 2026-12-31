package dev.lim.app

// Agents started on a timer. No Android here.

import org.json.JSONArray
import org.json.JSONObject

/** One time a schedule was due, or was started by hand. */
data class ScheduleRun(
    /** Null when it was skipped. */
    val agent: String?,
    val at: Long,
    val byHand: Boolean,
    /** As on the wire; null until the agent says. */
    val outcome: String?,
    val summary: String?,
    /** Null while it is going. */
    val endedAt: Long?,
)

/** What a schedule starts; a null choice is the server's default. */
data class ScheduleAgent(
    val harness: String,
    val cwd: String,
    val prompt: String?,
    val model: String?,
    val mode: String?,
    val effort: String?,
) {
    fun json(): JSONObject = JSONObject().put("harness", harness).put("cwd", cwd)
        .put("prompt", prompt ?: JSONObject.NULL).put("model", model ?: JSONObject.NULL)
        .put("mode", mode ?: JSONObject.NULL).put("effort", effort ?: JSONObject.NULL)
}

data class Schedule(
    val id: String,
    val parent: String?,
    val title: String,
    val cron: String,
    val agent: ScheduleAgent,
    val enabled: Boolean,
    val catchUp: Boolean,
    val nextRun: Long?,
    /** Oldest first. */
    val runs: List<ScheduleRun>,
) {
    val going get() = runs.any { it.endedAt == null }

    /** The run before the last counts while the last one is going or was skipped. */
    val lastFailed get() =
        runs.lastOrNull { it.endedAt != null && it.outcome != "skipped" }?.outcome == "failed"

    /** What `save_schedule` takes: when it ran is the server's to say. */
    fun json(): JSONObject = JSONObject().put("id", id).put("parent", parent ?: JSONObject.NULL)
        .put("title", title).put("cron", cron).put("agent", agent.json())
        .put("enabled", enabled).put("catch_up", catchUp)
        .put("last_run", JSONObject.NULL).put("next_run", JSONObject.NULL)
}

private fun JSONObject.long(key: String) = if (isNull(key)) null else getLong(key)

fun schedules(json: String): List<Schedule> = JSONArray(json).objects().map { o ->
    val agent = o.getJSONObject("agent")
    Schedule(
        o.getString("id"), o.str("parent"), o.getString("title"), o.getString("cron"),
        ScheduleAgent(
            agent.getString("harness"), agent.getString("cwd"), agent.str("prompt"),
            agent.str("model"), agent.str("mode"), agent.str("effort"),
        ),
        o.optBoolean("enabled"), o.optBoolean("catch_up", true), o.long("next_run"),
        o.optJSONArray("runs").objects().map {
            ScheduleRun(
                it.str("agent"), it.getLong("at"), it.optBoolean("by_hand"),
                it.str("outcome"), it.str("summary"), it.long("ended_at"),
            )
        },
    )
}

fun outcomeWord(run: ScheduleRun): String = if (run.endedAt == null) "running" else when (run.outcome) {
    "found" -> "found something"
    "same_as_before" -> "same as before"
    "nothing" -> "nothing new"
    "failed" -> "failed"
    "skipped" -> "skipped"
    else -> "did not say"
}

/** What stands for a run. */
fun outcomeMark(run: ScheduleRun): String = if (run.endedAt == null) "…" else when (run.outcome) {
    "found" -> "!"
    "same_as_before" -> "="
    "nothing" -> "·"
    "failed" -> "×"
    "skipped" -> "–"
    else -> "?"
}

/** The times people use most. */
val CommonTimes = listOf("0 9 * * *", "0 9 * * 1-5", "0 * * * *", "0 9 * * 1")

/** "Weekdays at 08:30" for the common expressions; others as they are. */
fun whenWords(cron: String): String {
    val fields = cron.trim().split(Regex("\\s+"))
    if (fields.size != 5 || fields[2] != "*" || fields[3] != "*") return cron
    val (minute, hour) = fields
    val day = fields[4]
    fun number(text: String, max: Int) = text.toIntOrNull()?.takeIf { it in 0..max }
    val m = number(minute, 59) ?: return cron
    if (hour == "*" && day == "*") return if (m == 0) "Every hour" else "Every hour at :%02d".format(m)
    val h = number(hour, 23) ?: return cron
    val days = when (day) {
        "*" -> "Every day"
        "1-5" -> "Weekdays"
        "0", "7" -> "Sundays"
        "1" -> "Mondays"
        "2" -> "Tuesdays"
        "3" -> "Wednesdays"
        "4" -> "Thursdays"
        "5" -> "Fridays"
        "6" -> "Saturdays"
        else -> return cron
    }
    return "%s at %02d:%02d".format(days, h, m)
}

/** Whether it has the five fields the server wants; the server checks the rest. */
fun isCron(cron: String) = cron.trim().split(Regex("\\s+")).size == 5
