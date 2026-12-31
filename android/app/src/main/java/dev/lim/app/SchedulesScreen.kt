package dev.lim.app

// The schedules, and what each of their runs came to.

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

private fun moment(at: Long) = SimpleDateFormat("EEE d MMM, HH:mm", Locale.getDefault()).format(Date(at))

@Composable
private fun color(run: ScheduleRun): Color {
    val p = LocalPalette.current
    if (run.endedAt == null) return p.here
    return when (run.outcome) {
        "found" -> p.need
        "failed" -> p.bad
        "same_as_before", "nothing", "skipped" -> p.ink3
        else -> p.ink2
    }
}

@Composable
private fun Mark(run: ScheduleRun) = Text(
    outcomeMark(run), Modifier.width(18.dp), color = color(run), fontWeight = FontWeight.SemiBold,
    textAlign = TextAlign.Center,
)

private fun about(s: Schedule): String {
    val next = s.nextRun?.takeIf { s.enabled }?.let { "Next " + moment(it) } ?: "Off"
    return whenWords(s.cron) + "  ·  " + next
}

@Composable
fun ColumnScope.Schedules(store: Store) {
    val p = LocalPalette.current
    TopBar("Schedules", { store.page = null }, trailing = { fg ->
        LinkButton({ store.starting = Starting(null, "", ScheduleForm(null)) }) {
            Glyph(R.drawable.ic_plus, fg, 16.dp)
            Text("New", Modifier.padding(start = 4.dp), color = fg)
        }
    })
    Column(Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState())) {
        if (store.schedules.isEmpty()) {
            Dim("A schedule starts an agent at set times and keeps what each run came to.", Modifier.padding(16.dp))
        }
        for (s in store.schedules) {
            Row(
                Modifier.fillMaxWidth().clickable { store.page = Page.One(s.id) }.heightIn(min = 56.dp)
                    .padding(horizontal = 16.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Glyph(R.drawable.ic_clock, p.ink3, 16.dp)
                Column(Modifier.weight(1f)) {
                    Text(s.title, maxLines = 1, overflow = TextOverflow.Ellipsis, color = if (s.enabled) p.ink else p.ink3)
                    Text(about(s), maxLines = 1, overflow = TextOverflow.Ellipsis, color = p.ink3, style = MaterialTheme.typography.bodySmall)
                }
                // Going now, or else what came of the last one.
                if (s.going) StatusDot("running", needed = false)
                else if (s.lastFailed) Text("×", color = p.bad, fontWeight = FontWeight.Bold)
            }
            HorizontalDivider(color = p.line)
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun ColumnScope.OneSchedule(store: Store, id: String) {
    val p = LocalPalette.current
    val back = { store.page = Page.Schedules }
    val s = store.schedules.firstOrNull { it.id == id }
    TopBar(s?.title ?: "Schedule", back)
    if (s == null) return
    var removing by remember { mutableStateOf(false) }
    fun save(next: Schedule) = store.send(Commands.saveSchedule(next.json()))
    fun open(run: ScheduleRun) {
        val agent = run.agent
        if (agent == null) store.failure = "That run was skipped"
        else if (store.node(agent) == null) store.failure = "That run was deleted"
        else store.open(agent)
    }
    Column(Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState())) {
        Column(Modifier.padding(horizontal = 16.dp, vertical = 10.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(about(s), color = p.ink2)
            s.agent.prompt?.let { Text(it, maxLines = 4, overflow = TextOverflow.Ellipsis) }
            Text(s.agent.cwd, style = Code, color = p.ink3, maxLines = 1, overflow = TextOverflow.Ellipsis)
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                if (!s.going) FlatButton({ store.send(Commands.runSchedule(s.id)) }, enabled = store.connected) { Text("Run now") }
                SecondaryButton({ store.starting = Starting(s.parent, s.agent.prompt.orEmpty(), ScheduleForm(s.id)) }) { Text("Edit") }
                SecondaryButton({ removing = true }) { Text("Delete", color = p.bad) }
            }
            Toggle("On", s.enabled) { save(s.copy(enabled = it)) }
            Toggle("Catch up missed runs", s.catchUp) { save(s.copy(catchUp = it)) }
        }
        HorizontalDivider(color = p.line)
        if (s.runs.isEmpty()) Dim("It has not run yet.", Modifier.padding(16.dp))
        for (run in s.runs.asReversed()) {
            Row(
                Modifier.fillMaxWidth().clickable(enabled = run.agent != null) { open(run) }.heightIn(min = 48.dp)
                    .padding(horizontal = 16.dp, vertical = 6.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Mark(run)
                Column(Modifier.weight(1f)) {
                    val hand = if (run.byHand) ", by hand" else ""
                    Text(moment(run.at) + "  ·  " + outcomeWord(run) + hand, color = if (run.outcome == "failed") p.bad else p.ink2, style = MaterialTheme.typography.bodySmall)
                    run.summary?.takeIf { it.isNotEmpty() }?.let { Text(it) }
                }
                if (run.agent != null) Box(Modifier.align(Alignment.CenterVertically)) { Glyph(R.drawable.ic_chevron_right, p.ink3, 16.dp, label = "Open the run") }
            }
            HorizontalDivider(color = p.line)
        }
    }
    if (removing) {
        Confirm("Delete the schedule “${s.title}”?", "The agents it has started stay.", "Delete", { removing = false }, bad = true) {
            store.send(Commands.removeSchedule(s.id))
            back()
        }
    }
}

@Composable
private fun Toggle(label: String, on: Boolean, set: (Boolean) -> Unit) {
    Row(
        Modifier.fillMaxWidth().clickable { set(!on) }, verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(label, Modifier.weight(1f))
        Switch(on, set)
    }
}
