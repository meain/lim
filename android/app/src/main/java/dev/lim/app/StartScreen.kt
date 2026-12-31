package dev.lim.app

// Starting an agent or a terminal.

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.FilterChip
import androidx.compose.material3.OutlinedButton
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
import kotlinx.coroutines.delay

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun StartAgent(store: Store, asked: Starting, close: () -> Unit) {
    // Read again when the tree or the connection changes.
    val options = remember(store.rows, store.connected) { store.startOptions() }
    var chosen by rememberSaveable { mutableStateOf("") }
    var model by rememberSaveable { mutableStateOf<String?>(null) }
    var mode by rememberSaveable { mutableStateOf<String?>(null) }
    var effort by rememberSaveable { mutableStateOf<String?>(null) }
    var cwd by rememberSaveable { mutableStateOf("") }
    var title by rememberSaveable { mutableStateOf("") }
    var prompt by rememberSaveable(stateSaver = TextFieldValue.Saver) { mutableStateOf(TextFieldValue(asked.text)) }
    var parent by rememberSaveable { mutableStateOf(asked.parent) }
    val harness = options.harnesses.firstOrNull { it.id == chosen } ?: options.harnesses.firstOrNull()
    // Null until picked: then the default shows, and empty is the agent's own.
    val own = options.defaults.of(harness?.id.orEmpty())
    val models = model ?: own.model.orEmpty()
    val modes = mode ?: own.mode ?: harness?.lastMode.orEmpty()
    val efforts = effort ?: own.effort.orEmpty()
    // Used when the field is left empty.
    val fallback = options.defaultCwd ?: options.directories.firstOrNull()
    TopBar("Start an agent", close)
    Column(Modifier.verticalScroll(rememberScrollState()).padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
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
        // An agent is a leaf.
        Under(store, parent, { it != "agent" && it != "terminal" }) { parent = it }
        OutlinedTextField(title, { title = it }, Modifier.fillMaxWidth(), label = { Text("Title (optional)") }, singleLine = true)
        // Asked for a folder at a time, not for each letter of its path.
        val typed = cwd.trim()
        val folder by produceState(typed, typed) { delay(500); value = typed }
        SlashList(store, Slash(harness?.id.orEmpty(), folder.ifEmpty { fallback.orEmpty() }), prompt) { prompt = it }
        OutlinedTextField(prompt, { prompt = it }, Modifier.fillMaxWidth(), label = { Text("Prompt") }, minLines = 4)
        Button(
            onClick = {
                // Left blank, the server names the agent.
                val name = title.trim()
                store.send(
                    Commands.startAgent(parent, name, harness?.id.orEmpty(), cwd.trim().ifEmpty { fallback.orEmpty() }, prompt.text.ifBlank { null }, models, modes, efforts),
                    store::open,
                )
                close()
            },
            enabled = store.connected && harness?.unavailable == null && (cwd.isNotBlank() || fallback != null),
            modifier = Modifier.fillMaxWidth(),
        ) { Text("Start") }
    }
}

/** Picks the node a new one goes under, among those whose type [holds] it. */
@Composable
fun Under(store: Store, parent: String?, holds: (String) -> Boolean, pick: (String?) -> Unit) {
    var picking by remember { mutableStateOf(false) }
    Box {
        OutlinedButton({ picking = true }) { Text("Under: " + (parent?.let { store.node(it)?.title } ?: "top level")) }
        DropdownMenu(picking, { picking = false }) {
            DropdownMenuItem({ Text("top level") }, { pick(null); picking = false })
            for ((depth, node) in store.rows.filter { holds(it.node.type) }) {
                DropdownMenuItem({ Text("  ".repeat(depth) + node.title) }, { pick(node.id); picking = false })
            }
        }
    }
}

@Composable
fun NewTerminal(store: Store, close: () -> Unit) {
    var command by rememberSaveable { mutableStateOf("") }
    var parent by rememberSaveable { mutableStateOf<String?>(null) }
    TopBar("New terminal", close)
    Column(Modifier.verticalScroll(rememberScrollState()).padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Under(store, parent, { it == "note" || it == "agent" }) { parent = it }
        OutlinedTextField(
            command, { command = it }, Modifier.fillMaxWidth(), singleLine = true, textStyle = Code,
            label = { Text("Command (optional)") },
            supportingText = { if (command.isBlank()) Text("Empty: a shell") },
        )
        Button(
            onClick = {
                store.send(Commands.newTerminal(parent, command.trim().ifEmpty { null }), store::open)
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
