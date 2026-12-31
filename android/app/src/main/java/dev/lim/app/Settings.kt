package dev.lim.app

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.FilterChip
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp

/** What new agents get, on every device. */
@Composable
fun Settings(store: Store, close: () -> Unit) {
    val options = remember(store.rows, store.connected) { store.startOptions() }
    // Shown at once; the server's word follows.
    var defaults by remember(options) { mutableStateOf(options.defaults) }
    fun save(next: Defaults) {
        defaults = next
        store.send(Commands.setDefaults(next))
    }
    val harnesses = options.harnesses.filter { it.unavailable == null }
    val agents = harnesses.map { Option(it.id, it.label, "") }
    TopBar("New agents", close)
    Column(Modifier.verticalScroll(rememberScrollState()).padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        val usual = defaults.harness ?: options.harnesses.firstOrNull()?.id.orEmpty()
        Setting("Agent", agents, usual) { save(defaults.copy(harness = it)) }
        var cwd by remember(options) { mutableStateOf(options.defaults.cwd.orEmpty()) }
        OutlinedTextField(
            cwd, { cwd = it }, Modifier.fillMaxWidth(), singleLine = true,
            label = { Text("Folder on the computer") },
        )
        if (cwd.trim() != defaults.cwd.orEmpty()) {
            TextButton({ save(defaults.copy(cwd = cwd.trim().ifEmpty { null })) }) { Text("Save folder") }
        }
        for (harness in harnesses) {
            val own = defaults.of(harness.id)
            Text(harness.label, style = MaterialTheme.typography.titleSmall)
            fun put(next: AgentDefaults) = save(defaults.with(harness.id, next))
            Setting("Model", unset("Agent's own", harness.models), own.model.orEmpty()) {
                put(own.copy(model = it.ifEmpty { null }))
            }
            Setting("Mode", unset("Last chosen", harness.modes), own.mode.orEmpty()) {
                put(own.copy(mode = it.ifEmpty { null }))
            }
            Setting("Effort", unset("Agent's own", harness.efforts), own.effort.orEmpty()) {
                put(own.copy(effort = it.ifEmpty { null }))
            }
        }
        Text("Without me", style = MaterialTheme.typography.titleSmall)
        Setting(
            "Started by an agent",
            listOf(Option("", "Same as parent", ""), Option("yes", "My defaults", "")),
            if (defaults.spawnedUseDefaults) "yes" else "",
        ) { save(defaults.copy(spawnedUseDefaults = it.isNotEmpty())) }
        Setting(
            "Reviews written by",
            listOf(Option("", "The reviewed agent", "")) + agents,
            defaults.reviewHarness.orEmpty(),
        ) {
            // The other one's models mean nothing to it.
            if (it != defaults.reviewHarness.orEmpty()) {
                save(defaults.copy(reviewHarness = it.ifEmpty { null }, reviewModel = null))
            }
        }
        harnesses.firstOrNull { it.id == defaults.reviewHarness }?.let { reviewer ->
            Setting("Review model", unset("Automatic", reviewer.models), defaults.reviewModel.orEmpty()) {
                save(defaults.copy(reviewModel = it.ifEmpty { null }))
            }
        }
        Setting(
            "On the computer, ask for",
            listOf(Option("", "Folder and message", ""), Option("yes", "Every setting", "")),
            if (defaults.askAll) "yes" else "",
        ) { save(defaults.copy(askAll = it.isNotEmpty())) }
    }
}

/** [choices] after a way to leave it unset; nothing when there are none. */
private fun unset(label: String, choices: List<Option>) =
    if (choices.isEmpty()) choices else listOf(Option("", label, "")) + choices

/** One setting, folded to what is chosen. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun Setting(name: String, choices: List<Option>, picked: String, pick: (String) -> Unit) {
    if (choices.isEmpty()) return
    Fold(name + ": " + (choices.firstOrNull { it.id == picked }?.label ?: picked)) {
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            choices.forEach { FilterChip(it.id == picked, { pick(it.id) }, { Text(it.label) }) }
        }
    }
}
