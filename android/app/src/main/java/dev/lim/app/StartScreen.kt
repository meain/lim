package dev.lim.app

// Starting an agent or a terminal.

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.ui.Alignment
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.FilterChip
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.dp
import java.util.UUID
import kotlinx.coroutines.delay

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun StartAgent(store: Store, asked: Starting, close: () -> Unit) {
    // Read again when the tree or the connection changes.
    val options = remember(store.rows, store.connected) { store.startOptions() }
    val form = asked.schedule
    // The schedule being changed, if it is one.
    val old = remember(form) { store.schedules.firstOrNull { it.id == form?.edit } }
    var cron by rememberSaveable { mutableStateOf(old?.cron ?: CommonTimes.first()) }
    var chosen by rememberSaveable { mutableStateOf(old?.agent?.harness.orEmpty()) }
    var model by rememberSaveable { mutableStateOf<String?>(null) }
    var mode by rememberSaveable { mutableStateOf<String?>(null) }
    var effort by rememberSaveable { mutableStateOf<String?>(null) }
    var cwd by rememberSaveable { mutableStateOf(old?.agent?.cwd.orEmpty()) }
    var title by rememberSaveable { mutableStateOf(old?.title.orEmpty()) }
    var prompt by rememberSaveable(stateSaver = TextFieldValue.Saver) { mutableStateOf(TextFieldValue(asked.text)) }
    var parent by rememberSaveable { mutableStateOf(asked.parent) }
    val harness = options.harnesses.firstOrNull { it.id == chosen } ?: options.harnesses.firstOrNull()
    // Null until picked: then the default shows, and empty is the agent's own.
    val own = options.defaults.of(harness?.id.orEmpty())
    val kept = old?.agent?.takeIf { it.harness == harness?.id }
    val models = model ?: if (kept != null) kept.model.orEmpty() else own.model.orEmpty()
    val modes = mode ?: if (kept != null) kept.mode.orEmpty() else own.mode ?: harness?.lastMode.orEmpty()
    val efforts = effort ?: if (kept != null) kept.effort.orEmpty() else own.effort.orEmpty()
    // Used when the field is left empty: inside an agent, its folder.
    val above = parent?.let(store::node)?.takeIf { it.type == "agent" }?.cwd?.ifEmpty { null }
    val fallback = above ?: options.defaultCwd ?: options.directories.firstOrNull()
    TopBar(if (form == null) "Start an agent" else if (old == null) "New schedule" else "Edit schedule", close)
    Column(Modifier.verticalScroll(rememberScrollState()).padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        if (form != null) {
            OutlinedTextField(title, { title = it }, Modifier.fillMaxWidth(), label = { Text("Name") }, singleLine = true)
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                CommonTimes.forEach { FilterChip(it == cron, { cron = it }, { Text(whenWords(it)) }) }
            }
            OutlinedTextField(
                cron, { cron = it }, Modifier.fillMaxWidth(), singleLine = true, textStyle = Code,
                label = { Text("When (five cron fields)") },
                supportingText = { Text(if (isCron(cron)) whenWords(cron) + ", on the computer's clock" else "Five fields are expected") },
            )
        }
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            options.harnesses.forEach {
                FilterChip(it.id == harness?.id, { chosen = it.id; model = null; mode = null; effort = null }, { Text(it.label) })
            }
        }
        harness?.unavailable?.let { Text(it, color = LocalPalette.current.bad) }
        for ((name, choices, picked, pick) in listOf(
            Choosing("Model", harness?.models.orEmpty(), models) { model = it },
            Choosing("Mode", harness?.modes.orEmpty(), modes) { mode = it },
            Choosing("Effort", harness?.efforts.orEmpty(), efforts) { effort = it },
        )) {
            if (choices.isNotEmpty()) {
                Fold(name + ": " + (choices.firstOrNull { it.id == picked }?.label ?: "agent's own")) {
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        choices.forEach { FilterChip(it.id == picked, { pick(if (it.id == picked) "" else it.id) }, { Text(it.label) }) }
                    }
                }
            }
        }
        OutlinedTextField(
            cwd, { cwd = it }, Modifier.fillMaxWidth(), singleLine = true,
            label = { Text("Working directory on the computer") },
            supportingText = { fallback?.let { if (cwd.isBlank()) Text("Empty: $it") } },
        )
        options.directories.take(5).forEach {
            Text(it, Modifier.fillMaxWidth().clickable { cwd = it }, style = Code, color = LocalPalette.current.ink2)
        }
        Under(store, parent) { parent = it }
        if (form == null) {
            OutlinedTextField(title, { title = it }, Modifier.fillMaxWidth(), label = { Text("Title (optional)") }, singleLine = true)
        }
        // Asked for a folder at a time, not for each letter of its path.
        val typed = cwd.trim()
        val folder by produceState(typed, typed) { delay(500); value = typed }
        SlashList(store, Slash(harness?.id.orEmpty(), folder.ifEmpty { fallback.orEmpty() }), prompt) { prompt = it }
        OutlinedTextField(prompt, { prompt = it }, Modifier.fillMaxWidth(), label = { Text("Prompt") }, minLines = 4)
        if (form == null) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                AttachButton(store, NewAgent)
                Thumbnails(store, NewAgent, Modifier.weight(1f))
                if (store.attached[NewAgent].isNullOrEmpty() && (store.reading[NewAgent] ?: 0) == 0) Dim("Attach an image")
            }
        }
        val ready = store.connected && harness?.unavailable == null && (cwd.isNotBlank() || fallback != null) &&
            (store.reading[NewAgent] ?: 0) == 0
        val folderUsed = cwd.trim().ifEmpty { fallback.orEmpty() }
        if (form == null) {
            FlatButton(
                onClick = {
                    // Left blank, the server names the agent.
                    val name = title.trim()
                    val first = store.upload(NewAgent, prompt.text).ifBlank { null }
                    store.send(
                        Commands.startAgent(parent, name, harness?.id.orEmpty(), folderUsed, first, models, modes, efforts),
                        created = store::open,
                    )
                    close()
                },
                enabled = ready,
                modifier = Modifier.fillMaxWidth(),
            ) { Text("Start") }
        } else {
            FlatButton(
                onClick = {
                    // What was not touched stays as it is, the default included.
                    fun choice(touched: String?, shown: String, before: String?) =
                        if (touched == null && kept != null) before else shown
                    val id = old?.id ?: UUID.randomUUID().toString()
                    val agent = ScheduleAgent(
                        harness?.id.orEmpty(), folderUsed, prompt.text.trim().ifEmpty { null },
                        choice(model, models, kept?.model), choice(mode, modes, kept?.mode),
                        choice(effort, efforts, kept?.effort),
                    )
                    val schedule = Schedule(
                        id, parent, title.trim(), cron.trim(), agent,
                        old?.enabled ?: true, old?.catchUp ?: true, null, emptyList(),
                    )
                    // Kept open until the server takes it, so that nothing typed is lost.
                    store.send(Commands.saveSchedule(schedule.json()), then = {
                        store.page = Page.One(id)
                        close()
                    })
                },
                enabled = ready && title.isNotBlank() && isCron(cron),
                modifier = Modifier.fillMaxWidth(),
            ) { Text("Save") }
        }
    }
}

/** Picks the node a new one goes under. */
@Composable
fun Under(store: Store, parent: String?, pick: (String?) -> Unit) {
    var picking by remember { mutableStateOf(false) }
    Box {
        SecondaryButton({ picking = true }) { Text("Under: " + (parent?.let { store.node(it)?.title } ?: "top level")) }
        Menu(picking, { picking = false }) {
            DropdownMenuItem({ Text("top level") }, { pick(null); picking = false })
            for ((depth, node) in store.rows.filter { holdsNodes(it.node) }) {
                DropdownMenuItem({ Text("  ".repeat(depth) + node.title) }, { pick(node.id); picking = false })
            }
        }
    }
}

@Composable
fun NewTerminal(store: Store, under: String?, close: () -> Unit) {
    var command by rememberSaveable { mutableStateOf("") }
    var parent by rememberSaveable { mutableStateOf(under) }
    TopBar("New terminal", close)
    Column(Modifier.verticalScroll(rememberScrollState()).padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Under(store, parent) { parent = it }
        OutlinedTextField(
            command, { command = it }, Modifier.fillMaxWidth(), singleLine = true, textStyle = Code,
            label = { Text("Command (optional)") },
            supportingText = { if (command.isBlank()) Text("Empty: a shell") },
        )
        FlatButton(
            onClick = {
                store.send(Commands.newTerminal(parent, command.trim().ifEmpty { null }), created = store::open)
                close()
            },
            enabled = store.connected,
            modifier = Modifier.fillMaxWidth(),
        ) { Text("Create") }
    }
}

private data class Choosing(
    val name: String,
    val choices: List<Option>,
    val picked: String,
    val pick: (String) -> Unit,
)
